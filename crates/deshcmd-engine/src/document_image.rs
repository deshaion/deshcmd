use crate::{Preview, listing::decode_preview_image, read_pool::Cancellation};
use std::{
    fs::File,
    io,
    path::{Component, Path, PathBuf},
};

/// Whether a document destination has the supported relative file path syntax.
pub fn is_local_document_link(destination: &str) -> bool {
    relative_path(destination).is_some()
}

/// Decode a local image below a Markdown document's directory. URL schemes,
/// parent traversal, and references that escape that directory are declined.
pub fn preview_document_image(
    document: &Path,
    destination: &str,
    pixels: u32,
    cancel: &Cancellation,
) -> Preview {
    let decode = || {
        cancel.check()?;
        let (Some(parent), Some(relative)) = (
            document.parent(),
            relative_path(destination.strip_prefix("wiki:").unwrap_or(destination)),
        ) else {
            return Ok(Preview::Unavailable);
        };
        let parent = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        };
        decode_relative(parent, &relative, pixels, cancel)
    };
    decode().unwrap_or(Preview::Unavailable)
}

fn decode_relative(
    parent: &Path,
    relative: &Path,
    pixels: u32,
    cancel: &Cancellation,
) -> io::Result<Preview> {
    let file = open_document_file(parent, relative)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > 32 * 1024 * 1024 {
        return Ok(Preview::Unavailable);
    }
    decode_preview_image(file, relative, pixels, false, cancel)
}

/// A request for access is returned before any vault-wide search or image read.
pub enum DocumentImages {
    Ask(PathBuf),
    Loaded(Vec<(usize, Preview)>),
}

fn image_path(destination: &str) -> Option<(bool, PathBuf)> {
    let wiki = destination.strip_prefix("wiki:");
    let path = decoded_path(wiki.unwrap_or(destination), true)?;
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    matches!(
        extension.as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "tif" | "tiff"
    )
    .then_some((wiki.is_some(), path))
}

fn within_root(directory: &Path, target: &Path) -> Option<PathBuf> {
    let mut relative = directory.to_owned();
    for part in target.components() {
        match part {
            Component::Normal(name) => relative.push(name),
            Component::ParentDir if relative.pop() => {}
            _ => return None,
        }
    }
    (!relative.as_os_str().is_empty()).then_some(relative)
}

/// Resolve missing image blocks for the focused document only. The nearest
/// configured root or vault wins, so a nested restriction cannot be bypassed.
pub fn resolve_document_images(
    document: &Path,
    requests: &[(usize, String)],
    decisions: &std::collections::BTreeMap<PathBuf, bool>,
    once: Option<&Path>,
    pixels: u32,
    cancel: &Cancellation,
) -> DocumentImages {
    use std::collections::HashMap;
    let empty = || DocumentImages::Loaded(Vec::new());
    let Some(parent) = document.parent() else {
        return empty();
    };
    if document
        .components()
        .any(|part| part == Component::ParentDir)
    {
        return empty();
    }
    let requests: Vec<_> = requests
        .iter()
        .filter_map(|(i, dest)| {
            let (wiki, path) = image_path(dest)?;
            (wiki || path.components().any(|part| part == Component::ParentDir))
                .then_some((*i, wiki, path))
        })
        .collect();
    if requests.is_empty() || !parent.is_absolute() || cancel.cancelled() {
        return empty();
    }
    let Some(root) = parent.ancestors().find(|dir| {
        decisions.contains_key(*dir)
            || dir
                .join(".obsidian")
                .symlink_metadata()
                .is_ok_and(|m| m.is_dir())
    }) else {
        return empty();
    };
    if root.parent().is_none() || decisions.get(root) == Some(&false) {
        return empty();
    }
    // Open from the approved directory, never through an alias of that directory.
    let Ok(canonical) = root.canonicalize() else {
        return empty();
    };
    if root
        .ancestors()
        .any(|dir| !dir.symlink_metadata().is_ok_and(|m| m.is_dir()))
    {
        return empty();
    }
    let Ok(directory) = parent.strip_prefix(root) else {
        return empty();
    };
    if parent
        .ancestors()
        .take_while(|dir| *dir != root)
        .any(|dir| !dir.symlink_metadata().is_ok_and(|m| m.is_dir()))
    {
        return empty();
    }
    let mut targets = Vec::new();
    let mut search = HashMap::new();
    for (index, wiki, path) in requests {
        if wiki && !path.components().any(|part| part == Component::ParentDir) {
            search.insert(path.clone(), None);
            targets.push((index, true, path));
        } else if let Some(relative) = within_root(directory, &path) {
            targets.push((index, false, relative));
        }
    }
    if targets.is_empty() {
        return empty();
    }
    if once != Some(root) && decisions.get(root) != Some(&true) {
        return DocumentImages::Ask(root.to_owned());
    }
    if !search.is_empty() {
        // One bounded walk for all missing wiki embeds. Ignore hidden metadata,
        // symlinks and ambiguous suffixes. An incomplete search cannot prove uniqueness.
        let walk = walkdir::WalkDir::new(&canonical)
            .follow_root_links(false)
            .into_iter()
            .filter_entry(|e| e.depth() == 0 || !e.file_name().to_string_lossy().starts_with('.'));
        for (visited, entry) in walk.enumerate() {
            if cancel.cancelled() {
                return empty();
            }
            let Ok(entry) = entry else {
                search.clear();
                break;
            };
            if visited >= 100_000 {
                search.clear();
                break;
            }
            if !entry.file_type().is_file() {
                continue;
            }
            let Ok(relative) = entry.path().strip_prefix(&canonical) else {
                continue;
            };
            for (suffix, found) in &mut search {
                if relative.ends_with(suffix) {
                    *found = Some(if found.is_some() {
                        PathBuf::new()
                    } else {
                        relative.to_owned()
                    });
                }
            }
        }
    }
    let images = targets
        .into_iter()
        .filter_map(|(index, wiki, path)| {
            if cancel.cancelled() {
                return None;
            }
            let relative = if wiki {
                search.get(&path)?.as_ref()?
            } else {
                &path
            };
            if relative.as_os_str().is_empty() {
                return None;
            }
            let image = decode_relative(&canonical, relative, pixels, cancel).ok()?;
            matches!(image, Preview::Image { .. }).then_some((index, image))
        })
        .collect();
    DocumentImages::Loaded(images)
}

pub(crate) fn relative_path(destination: &str) -> Option<PathBuf> {
    decoded_path(destination, false)
}

fn decoded_path(destination: &str, allow_parent: bool) -> Option<PathBuf> {
    if destination.contains(['?', '#']) || destination.len() > 4096 {
        return None;
    }
    let mut bytes = Vec::with_capacity(destination.len());
    let mut encoded = destination.bytes();
    while let Some(byte) = encoded.next() {
        let byte = if byte == b'%' {
            let high = (encoded.next()? as char).to_digit(16)?;
            let low = (encoded.next()? as char).to_digit(16)?;
            (high * 16 + low) as u8
        } else {
            byte
        };
        if byte.is_ascii_control() || matches!(byte, b':' | b'\\') {
            return None;
        }
        bytes.push(byte);
    }
    let decoded = String::from_utf8(bytes).ok()?;
    let mut relative = PathBuf::new();
    for component in Path::new(&decoded).components() {
        match component {
            Component::Normal(name) => {
                #[cfg(windows)]
                if name.to_str()?.ends_with(['.', ' ']) {
                    return None;
                }
                relative.push(name);
            }
            Component::CurDir => {}
            Component::ParentDir if allow_parent => relative.push(".."),
            _ => return None,
        }
    }
    (!relative.as_os_str().is_empty()).then_some(relative)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn open_document_file(parent: &Path, relative: &Path) -> io::Result<File> {
    use std::{
        ffi::CString,
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::ffi::OsStrExt,
        },
    };
    let mut directory = File::open(parent)?;
    let mut parts = relative.iter().peekable();
    while let Some(part) = parts.next() {
        let name = CString::new(part.as_bytes())?;
        let mut flags = libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NONBLOCK | libc::O_NOFOLLOW;
        if parts.peek().is_some() {
            flags |= libc::O_DIRECTORY;
        }
        // SAFETY: The directory and C string stay live during openat. Each
        // component is opened relative to its parent without following links.
        let fd = unsafe { libc::openat(directory.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: A successful openat returns a new descriptor owned by us.
        directory = unsafe { File::from_raw_fd(fd) };
    }
    Ok(directory)
}

#[cfg(windows)]
pub(crate) fn open_document_file(parent: &Path, relative: &Path) -> io::Result<File> {
    use std::{
        ffi::OsString,
        fs::OpenOptions,
        os::windows::{
            ffi::OsStringExt,
            fs::{MetadataExt, OpenOptionsExt},
            io::AsRawHandle,
        },
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_SHARE_READ, GetFinalPathNameByHandleW,
    };

    fn final_path(file: &File) -> io::Result<PathBuf> {
        let mut path = vec![0; 32_768];
        // SAFETY: The handle is live and path is writable for the given length.
        let len = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                path.as_mut_ptr(),
                path.len() as u32,
                0,
            )
        } as usize;
        if len == 0 || len >= path.len() {
            return Err(io::Error::other("Cannot resolve opened image path"));
        }
        Ok(PathBuf::from(OsString::from_wide(&path[..len])))
    }

    let root = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(parent)?;
    let mut path = final_path(&root)?;
    let mut directories = Vec::new();
    let mut parts = relative.iter().peekable();
    while let Some(part) = parts.next() {
        path.push(part);
        let file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&path)?;
        let metadata = file.metadata()?;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Image path contains a link",
            ));
        }
        if parts.peek().is_none() {
            // Verify the file handle while the path's directories are still open.
            return if final_path(&file)?.starts_with(final_path(&root)?) {
                Ok(file)
            } else {
                Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Image is outside the document directory",
                ))
            };
        }
        if !metadata.is_dir() {
            return Err(io::Error::new(io::ErrorKind::NotADirectory, "Image path"));
        }
        // Keep the directory open without write or delete sharing until its
        // descendant has been opened and checked.
        directories.push(file);
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        "Empty image path",
    ))
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub(crate) fn open_document_file(_: &Path, _: &Path) -> io::Result<File> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Local document images",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn vault_access_requires_approval_and_resolves_unique_wiki_images() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap().join("vault");
        let notes = root.join("notes");
        let pictures = root.join("pictures");
        for dir in [&notes, &pictures, &root.join(".obsidian")] {
            fs::create_dir_all(dir).unwrap();
        }
        let doc = notes.join("note.md");
        fs::write(&doc, "").unwrap();
        let image = image::RgbaImage::new(2, 2);
        image.save(pictures.join("a.png")).unwrap();
        image
            .save(root.parent().unwrap().join("outside.png"))
            .unwrap();
        let cancel = Cancellation::default();
        let requests = [
            (1, "wiki:a.png".into()),
            (2, "../pictures/a.png".into()),
            (3, "%2e%2e/../outside.png".into()),
            (4, "https://example.org/a.png".into()),
            (5, "wiki:pictures/a.png".into()),
            (6, "../escape/outside.png".into()),
        ];
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.parent().unwrap(), root.join("escape")).unwrap();
        let resolve = |decisions: &std::collections::BTreeMap<PathBuf, bool>, once| {
            resolve_document_images(&doc, &requests, decisions, once, 64, &cancel)
        };
        let empty = Default::default();
        assert!(matches!(resolve(&empty, None), DocumentImages::Ask(dir) if dir == root));
        let ids = |result| {
            let DocumentImages::Loaded(images) = result else {
                panic!("unexpected prompt")
            };
            images.into_iter().map(|(i, _)| i).collect::<Vec<_>>()
        };
        assert_eq!(ids(resolve(&empty, Some(&root))), [1, 2, 5]);
        assert!(ids(resolve(&[(root.clone(), false)].into(), None)).is_empty());
        let allow = [(root.clone(), true)].into();
        assert_eq!(ids(resolve(&allow, None)), [1, 2, 5]);
        image.save(root.join("a.png")).unwrap();
        assert_eq!(ids(resolve(&allow, None)), [2, 5]);
        fs::remove_dir(root.join(".obsidian")).unwrap();
        assert!(ids(resolve(&empty, None)).is_empty());
        assert_eq!(ids(resolve(&allow, None)), [2, 5]);
        cancel.cancel();
        assert!(ids(resolve(&allow, None)).is_empty());
    }

    #[test]
    fn loads_only_relative_raster_images_inside_the_document_directory() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("docs");
        fs::create_dir_all(dir.join("media")).unwrap();
        let doc = dir.join("guide.md");
        fs::write(&doc, "").unwrap();
        let image = image::RgbaImage::from_pixel(2, 1, image::Rgba([40, 90, 150, 255]));
        image.save(dir.join("media/example image.png")).unwrap();
        image.save(temp.path().join("outside.png")).unwrap();
        let cancel = Cancellation::default();
        let preview = |url| preview_document_image(&doc, url, 64, &cancel);
        assert!(matches!(
            preview("./media/example%20image.png"),
            Preview::Image { size: [2, 1], .. }
        ));
        for url in [
            "../outside.png",
            "%2e%2e/outside.png",
            "media/../../outside.png",
            "https://example.com/a.png",
            "//example.com/a.png",
            "C:/a.png",
            "media%5c..%5c..%5coutside.png",
            "media/missing.png",
            "guide.md",
        ] {
            assert!(matches!(preview(url), Preview::Unavailable), "{url}");
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            std::os::unix::fs::symlink(temp.path(), dir.join("outside")).unwrap();
            assert!(matches!(
                preview("outside/outside.png"),
                Preview::Unavailable
            ));
        }
        cancel.cancel();
        assert!(matches!(
            preview("media/example image.png"),
            Preview::Unavailable
        ));
    }
}
