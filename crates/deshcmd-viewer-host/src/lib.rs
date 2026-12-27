//! Headless Quick View package discovery. Scanning never loads native code.
use serde::Deserialize;
use std::{
    collections::{HashMap, HashSet},
    env, fs,
    io::{self, Read},
    path::{Component, Path, PathBuf},
};

pub const TARGET: &str = env!("VIEWER_TARGET");
const MAX_MANIFEST: u64 = 64 * 1024;
const MAX_PACKAGE_BYTES: u64 = 128 * 1024 * 1024;

/// Capture once at launch. Reuse these paths for rescans regardless of pane navigation.
pub fn plugin_roots(executable: &Path, launch_dir: &Path) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(parent) = executable.parent().filter(|p| p.is_absolute()) {
        roots.push(parent.join("plugins"));
    }
    if launch_dir.is_absolute() {
        roots.push(launch_dir.join("plugins"));
    }
    #[cfg(target_os = "linux")]
    let user = env::home_dir().map(|p| p.join(".local/share/deshcmd/plugins"));
    #[cfg(target_os = "macos")]
    let user = env::home_dir().map(|p| p.join("Library/Application Support/DeshCmd/plugins"));
    #[cfg(windows)]
    let user = env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("DeshCmd/plugins"));
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    let user: Option<PathBuf> = None;
    roots.extend(user.filter(|p| p.is_absolute()));
    roots
}

#[derive(Clone, Debug, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Prefetch {
    #[default]
    Off,
    Nearby,
}

#[derive(Deserialize)]
struct Manifest {
    schema: u32,
    id: String,
    version: String,
    abi_major: u32,
    libraries: HashMap<String, PathBuf>,
    extensions: Vec<String>,
    views: Vec<String>,
    #[serde(default)]
    prefetch: Prefetch,
}

/// Metadata only. A discovered package has no implicit permission to execute.
#[derive(Clone, Debug)]
pub struct Package {
    pub id: String,
    pub version: String,
    pub directory: PathBuf,
    pub library: PathBuf,
    pub extensions: Vec<String>,
    pub views: Vec<String>,
    pub prefetch: Prefetch,
    pub fingerprint: String,
}

impl Package {
    /// Stable local preference key, including paths that cannot be encoded as UTF-8.
    pub fn location_key(&self) -> String {
        blake3::hash(self.directory.as_os_str().as_encoded_bytes())
            .to_hex()
            .to_string()
    }
}

#[derive(Default, Debug)]
pub struct Catalog {
    pub packages: Vec<Package>,
    pub errors: Vec<(PathBuf, String)>,
}

impl Catalog {
    /// Run on a worker. Keep valid packages available if another package fails.
    pub fn scan(roots: &[PathBuf]) -> Self {
        let mut catalog = Self::default();
        let mut seen = HashSet::new();
        for root in roots {
            let root = match root.canonicalize() {
                Ok(path) => path,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => {
                    catalog.errors.push((root.clone(), e.to_string()));
                    continue;
                }
            };
            if !seen.insert(root.clone()) {
                continue;
            }
            if let Err(e) = catalog.scan_root(&root) {
                catalog.errors.push((root, e.to_string()));
            }
        }
        catalog
            .packages
            .sort_by(|a, b| a.directory.cmp(&b.directory));
        catalog
    }

    fn scan_root(&mut self, root: &Path) -> io::Result<()> {
        for entry in fs::read_dir(root)? {
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) => {
                    self.errors.push((root.to_owned(), e.to_string()));
                    continue;
                }
            };
            let dir = entry.path();
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => match read_package(&dir) {
                    Ok(package) => self.packages.push(package),
                    Err(e) => self.errors.push((dir, e.to_string())),
                },
                Ok(_) => continue,
                Err(e) => self.errors.push((dir, e.to_string())),
            }
        }
        Ok(())
    }

    /// Build once per settings change. The caller supplies the trust decision.
    pub fn registry(&self, enabled: impl Fn(&Package) -> bool) -> Registry<'_> {
        let mut registry = Registry::default();
        for package in self.packages.iter().filter(|p| enabled(p)) {
            for extension in &package.extensions {
                registry
                    .by_extension
                    .entry(extension)
                    .or_default()
                    .push(package);
            }
        }
        registry
    }
}

#[derive(Default)]
pub struct Registry<'a> {
    by_extension: HashMap<&'a str, Vec<&'a Package>>,
}

impl<'a> Registry<'a> {
    /// A missing, ambiguous or stale choice falls back to the built-in viewer.
    pub fn resolve(&self, file: &Path, preferred_directory: Option<&Path>) -> Option<&'a Package> {
        let ext = file.extension()?.to_str()?.to_ascii_lowercase();
        let candidates = self.by_extension.get(ext.as_str())?;
        match (preferred_directory, candidates.as_slice()) {
            (Some(path), _) => candidates.iter().copied().find(|p| p.directory == path),
            (None, [only]) => Some(*only),
            _ => None,
        }
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn package_file(dir: &Path, relative: &Path) -> io::Result<PathBuf> {
    if relative
        .components()
        .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err(invalid("expected a package-relative file"));
    }
    let path = dir.join(relative).canonicalize()?;
    if !path.starts_with(dir) || !path.metadata()?.is_file() {
        return Err(invalid("expected a regular file inside the package"));
    }
    Ok(path)
}

fn fingerprint(dir: &Path, manifest: &[u8]) -> io::Result<String> {
    let mut remaining = MAX_PACKAGE_BYTES;
    let mut manifest_verified = false;
    let mut package = blake3::Hasher::new();
    for entry in walkdir::WalkDir::new(dir).min_depth(1).sort_by_file_name() {
        let entry = entry?;
        if entry.file_type().is_dir() {
            continue;
        }
        if !entry.file_type().is_file() {
            return Err(invalid("package contents must use regular files"));
        }
        let relative = entry.path().strip_prefix(dir).map_err(io::Error::other)?;
        let name = relative.as_os_str().as_encoded_bytes();
        let path = package_file(dir, relative)?;
        let mut contents = blake3::Hasher::new();
        let file = fs::File::open(path)?;
        if file.metadata()?.len() > remaining {
            return Err(invalid("package exceeds 128 MiB"));
        }
        let read = io::copy(&mut file.take(remaining + 1), &mut contents)?;
        if read > remaining {
            return Err(invalid("package exceeds 128 MiB"));
        }
        remaining -= read;
        let digest = contents.finalize();
        if relative == Path::new("plugin.json") {
            if digest != blake3::hash(manifest) {
                return Err(invalid("manifest changed during scan"));
            }
            manifest_verified = true;
        }
        package.update(&(name.len() as u64).to_le_bytes());
        package.update(name);
        package.update(digest.as_bytes());
    }
    if !manifest_verified {
        return Err(invalid("manifest disappeared during scan"));
    }
    Ok(package.finalize().to_hex().to_string())
}

fn read_package(dir: &Path) -> io::Result<Package> {
    let path = package_file(dir, Path::new("plugin.json"))?;
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX_MANIFEST + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_MANIFEST {
        return Err(invalid("manifest exceeds 64 KiB"));
    }
    let mut m: Manifest = serde_json::from_slice(&bytes)?;
    if m.schema != 1 || m.abi_major != 1 {
        return Err(invalid("unsupported manifest schema or viewer ABI"));
    }
    if dir.file_name().and_then(|s| s.to_str()) != Some(&m.id)
        || !m
            .id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
        || m.version.trim().is_empty()
        || m.version.chars().any(char::is_control)
    {
        return Err(invalid("invalid package ID, directory name or version"));
    }
    if !m.views.iter().any(|v| {
        matches!(
            v.as_str(),
            "document.v1" | "surface.v1" | "paged-surface.v1" | "audio.v1" | "video.v1"
        )
    }) {
        return Err(invalid("no supported view format"));
    }
    if m.extensions.is_empty()
        || m.extensions.iter().any(|ext| {
            ext.is_empty()
                || !ext
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_+".contains(&b))
        })
    {
        return Err(invalid("expected extensions without a leading dot"));
    }
    for extension in &mut m.extensions {
        extension.make_ascii_lowercase();
    }
    m.extensions.sort();
    m.extensions.dedup();
    let relative = m
        .libraries
        .get(TARGET)
        .ok_or_else(|| invalid("missing library for this target"))?;
    let library = package_file(dir, relative)?;
    if library.extension().and_then(|s| s.to_str()) != Some(env::consts::DLL_EXTENSION) {
        return Err(invalid("wrong native library extension"));
    }
    Ok(Package {
        id: m.id,
        version: m.version,
        directory: dir.to_owned(),
        library,
        extensions: m.extensions,
        views: m.views,
        prefetch: m.prefetch,
        fingerprint: fingerprint(dir, &bytes)?,
    })
}

#[cfg(test)]
mod tests;

mod dependencies;
pub mod native;
