use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use crate::{ArchiveOperation, JobPaths, ManifestMode, Operation};

pub const MAX_PARALLEL_WORKERS: usize = 16;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OperationQueue {
    #[default]
    Parallel,
    Serial,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct JobOptions {
    pub queue: OperationQueue,
    pub hold: bool,
    /// Wait for overlapping active jobs, including jobs in the other queue.
    pub wait_for_overlap: bool,
}

// Limit preflight work on large selections. An unknown scope overlaps any
// nonempty scope, so unusual operations can still run once those jobs finish.
const MAX_ROOTS: usize = 128;

#[derive(Default)]
struct Roots {
    paths: Vec<PathBuf>,
    unknown: bool,
}

impl Roots {
    fn add(&mut self, path: &Path) {
        if self.paths.len() == MAX_ROOTS || !path.is_absolute() {
            self.unknown = true;
        }
        if !self.unknown {
            self.paths.push(path.to_owned());
        }
    }

    fn add_all<'a>(&mut self, paths: impl IntoIterator<Item = &'a Path>) {
        for path in paths {
            self.add(path);
            if self.unknown {
                break;
            }
        }
    }

    fn resolve(&self) -> Self {
        let mut result = Self::default();
        for path in &self.paths {
            result.add(path);
            // Canonicalize the deepest existing prefix, retaining missing
            // suffixes so jobs that will create the same entry still collide.
            let mut prefix = path.as_path();
            loop {
                match prefix.canonicalize() {
                    Ok(real) => {
                        if let Ok(suffix) = path.strip_prefix(prefix) {
                            if suffix.components().any(|part| part == Component::ParentDir) {
                                result.unknown = true;
                            } else if !suffix.as_os_str().is_empty() || real != *path {
                                result.add(&real.join(suffix));
                            }
                        }
                        break;
                    }
                    Err(error) if error.kind() == ErrorKind::NotFound => {
                        if prefix
                            .symlink_metadata()
                            .is_ok_and(|meta| meta.is_symlink())
                        {
                            result.unknown = true;
                            break;
                        }
                    }
                    Err(_) => {
                        result.unknown = true;
                        break;
                    }
                }
                let Some(parent) = prefix.parent() else {
                    result.unknown = true;
                    break;
                };
                prefix = parent;
            }
            if result.unknown {
                break;
            }
        }
        result.unknown |= self.unknown;
        result
    }

    fn present(&self) -> bool {
        self.unknown || !self.paths.is_empty()
    }

    fn overlaps(&self, other: &Self) -> bool {
        self.present()
            && other.present()
            && (self.unknown
                || other.unknown
                || self.paths.iter().any(|a| {
                    other
                        .paths
                        .iter()
                        .any(|b| path_prefix(a, b) || path_prefix(b, a))
                }))
    }
}

fn path_prefix(path: &Path, prefix: &Path) -> bool {
    if path.starts_with(prefix) {
        return true;
    }
    // Removable filesystems can be case-insensitive even on Linux. Treat
    // case-only aliases conservatively across platforms.
    let mut components = path.components();
    prefix.components().all(|part| {
        components.next().is_some_and(|next| {
            part == next
                || part.as_os_str().to_string_lossy().to_lowercase()
                    == next.as_os_str().to_string_lossy().to_lowercase()
        })
    })
}

#[derive(Default)]
pub(crate) struct Access {
    mkdir: bool,
    reads: Roots,
    writes: Roots,
}

impl Access {
    pub(crate) fn new(operation: &Operation, paths: &JobPaths) -> Self {
        let mut access = Self::default();
        let items = || paths.items.iter().map(PathBuf::as_path);
        let writes = &mut access.writes;
        let reads = &mut access.reads;
        if let Some(destination) = &paths.destination {
            writes.add(destination);
        }
        match operation {
            Operation::Benchmark => {}
            Operation::CustomCommand { .. } => writes.unknown = true,
            Operation::Verify { expected: None, .. } => reads.unknown = true,
            Operation::Verify { .. }
            | Operation::VerifyManifests { .. }
            | Operation::Statistics(_)
            | Operation::Archive(ArchiveOperation::Test { .. }) => reads.add_all(items()),
            Operation::Transfer {
                moving, options, ..
            } => {
                reads.add_all(items());
                reads.unknown |= options.follow_links;
                if *moving {
                    writes.add_all(items());
                }
            }
            Operation::Comment { path, .. } => {
                writes.add(path.parent().unwrap_or(path));
            }
            Operation::Mkdir(_) => {
                // Nested creation may also write missing ancestors.
                access.mkdir = true;
            }
            Operation::Archive(ArchiveOperation::Extract { sources, .. }) => {
                reads.add_all(sources.iter().map(|source| source.file.as_path()));
            }
            Operation::Archive(ArchiveOperation::Delete(source)) => writes.add(&source.file),
            Operation::Archive(ArchiveOperation::Pack {
                output, options, ..
            }) => {
                reads.add_all(items());
                writes.add(if options.volume.is_empty() {
                    output
                } else {
                    output.parent().unwrap_or(output)
                });
            }
            Operation::Split { .. } | Operation::Combine { .. } | Operation::Link { .. } => {
                reads.add_all(items());
            }
            Operation::Hash { mode, .. } => {
                reads.add_all(items());
                if *mode != ManifestMode::Single {
                    for path in items().take(MAX_ROOTS + 1) {
                        writes.add(path.parent().unwrap_or(path));
                    }
                }
            }
            Operation::Create(_) | Operation::Export { .. } => {}
            Operation::MultiRename(pairs) => {
                writes.add_all(
                    pairs
                        .iter()
                        .map(|(source, _)| source.parent().unwrap_or(source)),
                );
            }
            Operation::Rename { .. }
            | Operation::Delete { .. }
            | Operation::Wipe { .. }
            | Operation::Properties { .. }
            | Operation::ReplaceContent { .. } => {
                writes.add_all(items());
            }
        }
        access
    }

    pub(crate) fn resolve(&self) -> Self {
        let mut writes = self.writes.resolve();
        if self.mkdir
            && let Some(path) = self.writes.paths.first()
        {
            let mut missing = Roots::default();
            missing.add_all(
                path.ancestors()
                    .skip(1)
                    .take_while(|parent| !parent.is_dir()),
            );
            let missing = missing.resolve();
            writes.add_all(missing.paths.iter().map(PathBuf::as_path));
            writes.unknown |= missing.unknown;
        }
        Self {
            reads: self.reads.resolve(),
            writes,
            mkdir: self.mkdir,
        }
    }

    pub(crate) fn needs_write_check(&self, other: &Self) -> bool {
        self.writes.present() && other.writes.present()
    }

    pub(crate) fn overlaps(&self, other: &Self, include_reads: bool) -> bool {
        self.writes.overlaps(&other.writes)
            || (include_reads
                && (self.reads.overlaps(&other.writes)
                    || self.writes.overlaps(&other.reads)
                    || self.reads.overlaps(&other.reads)))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn overlap_check_resolves_directory_aliases_and_missing_create_parents() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        let real = root.join("real");
        let alias = root.join("alias");
        std::fs::create_dir(&real).unwrap();
        std::os::unix::fs::symlink(&real, &alias).unwrap();
        let export = Operation::Export {
            output: real.join("missing"),
            contents: String::new(),
        };
        let mkdir = Operation::Mkdir(alias.join("missing").join("nested"));
        let resolve =
            |operation: Operation| Access::new(&operation, &operation.job_paths()).resolve();
        assert!(resolve(export).overlaps(&resolve(mkdir), true));
    }
}
