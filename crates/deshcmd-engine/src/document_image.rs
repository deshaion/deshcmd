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
        let (Some(parent), Some(relative)) = (document.parent(), relative_path(destination)) else {
            return Ok(Preview::Unavailable);
        };
        let parent = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        };
        let file = open_document_file(parent, &relative)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() || metadata.len() > 32 * 1024 * 1024 {
            return Ok(Preview::Unavailable);
        }
        decode_preview_image(file, &relative, pixels, false, cancel)
    };
    decode().unwrap_or(Preview::Unavailable)
}

pub(crate) fn relative_path(destination: &str) -> Option<PathBuf> {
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
