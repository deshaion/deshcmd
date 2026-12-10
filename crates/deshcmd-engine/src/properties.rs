//! Filesystem metadata and permission changes for the Properties dialog.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub struct LocalProperties {
    pub metadata: fs::Metadata,
    pub link_target: Option<PathBuf>,
    pub allocated: Option<u64>,
    pub links: Option<u64>,
    pub owner: Option<String>,
    pub group: Option<String>,
    pub permissions: Option<Permissions>,
}

/// Snapshot of the object and mode originally shown to the user.
#[derive(Clone, Copy, Debug)]
pub struct Permissions {
    pub mode: u32,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    device: u64,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    inode: u64,
}

pub fn read(path: &Path) -> io::Result<LocalProperties> {
    let metadata = path.symlink_metadata()?;
    let link_target = if metadata.is_symlink() {
        Some(fs::read_link(path)?)
    } else {
        None
    };

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use std::os::unix::fs::MetadataExt;
        let permissions = (metadata.is_file() || metadata.is_dir()).then(|| Permissions {
            mode: metadata.mode() & 0o7777,
            device: metadata.dev(),
            inode: metadata.ino(),
        });
        Ok(LocalProperties {
            link_target,
            allocated: Some(metadata.blocks() * 512),
            links: Some(metadata.nlink()),
            owner: Some(account_label(metadata.uid(), true)),
            group: Some(account_label(metadata.gid(), false)),
            permissions,
            metadata,
        })
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    Ok(LocalProperties {
        metadata,
        link_target,
        allocated: None,
        links: None,
        owner: None,
        group: None,
        permissions: None,
    })
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn account_label(id: u32, user: bool) -> String {
    use std::ffi::CStr;
    use std::mem::MaybeUninit;
    use std::ptr;

    let mut buffer = vec![0; 16 * 1024];
    // Both lookup functions return a null result on failure. The names in a
    // successful result point into the buffer, which lives through formatting.
    let name = unsafe {
        if user {
            let mut entry = MaybeUninit::<libc::passwd>::uninit();
            let mut result = ptr::null_mut();
            let status = libc::getpwuid_r(
                id,
                entry.as_mut_ptr(),
                buffer.as_mut_ptr(),
                buffer.len(),
                &mut result,
            );
            (status == 0 && !result.is_null()).then(|| (*result).pw_name)
        } else {
            let mut entry = MaybeUninit::<libc::group>::uninit();
            let mut result = ptr::null_mut();
            let status = libc::getgrgid_r(
                id,
                entry.as_mut_ptr(),
                buffer.as_mut_ptr(),
                buffer.len(),
                &mut result,
            );
            (status == 0 && !result.is_null()).then(|| (*result).gr_name)
        }
        .filter(|name| !name.is_null())
        .map(|name| CStr::from_ptr(name).to_string_lossy())
    };
    name.map_or_else(|| id.to_string(), |name| format!("{name} ({id})"))
}

impl Permissions {
    /// Apply a mode to the same file or folder that was inspected, and return
    /// the mode actually stored by the filesystem.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub fn apply(self, path: &Path, mode: u32) -> io::Result<Self> {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};

        if mode > 0o7777 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid octal mode",
            ));
        }

        // Hold the object open across validation and chmod so a rename or
        // symlink substitution cannot redirect the write to a different item.
        #[cfg(target_os = "linux")]
        let open_flags = libc::O_PATH;
        #[cfg(target_os = "macos")]
        let open_flags = libc::O_EVTONLY | libc::O_NONBLOCK;
        let file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(open_flags | libc::O_NOFOLLOW)
            .open(path)?;
        let current = file.metadata()?;
        if !(current.is_file() || current.is_dir())
            || (current.dev(), current.ino()) != (self.device, self.inode)
            || current.mode() & 0o7777 != self.mode
        {
            return Err(io::Error::other(
                "The item or its permissions changed. Reopen Properties to load the current values.",
            ));
        }

        let permissions = fs::Permissions::from_mode(mode);
        #[cfg(target_os = "linux")]
        {
            use std::os::fd::AsRawFd;

            // O_PATH also works for a file with mode 0000. Use the descriptor's
            // procfs entry to chmod it on Linux kernels without fchmodat2.
            fs::set_permissions(format!("/proc/self/fd/{}", file.as_raw_fd()), permissions)?;
        }
        #[cfg(target_os = "macos")]
        file.set_permissions(permissions)?;

        Ok(Self {
            mode: file.metadata()?.mode() & 0o7777,
            ..self
        })
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    pub fn apply(self, _path: &Path, _mode: u32) -> io::Result<Self> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Editing POSIX permissions is unavailable on this platform",
        ))
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn applies_modes_and_leaves_folder_contents_untouched() {
        let folder = tempfile::tempdir().unwrap();
        let child = folder.path().join("child");
        fs::write(&child, "contents").unwrap();
        fs::set_permissions(&child, fs::Permissions::from_mode(0o000)).unwrap();

        let original = read(folder.path()).unwrap().permissions.unwrap();
        let applied = original.apply(folder.path(), 0o1700).unwrap();
        assert_eq!(applied.mode, 0o1700);

        let child_perms = read(&child).unwrap().permissions.unwrap();
        assert_eq!(child_perms.mode, 0);
        assert!(child_perms.apply(&child, 0o10000).is_err());
        assert_eq!(child_perms.apply(&child, 0o640).unwrap().mode, 0o640);
        assert_eq!(fs::read_to_string(&child).unwrap(), "contents");
    }

    #[test]
    fn rejects_stale_modes_replaced_files_and_symlinks() {
        let folder = tempfile::tempdir().unwrap();
        let item = folder.path().join("item");
        let original_item = folder.path().join("original");
        fs::write(&item, "").unwrap();
        fs::set_permissions(&item, fs::Permissions::from_mode(0o600)).unwrap();
        let original = read(&item).unwrap().permissions.unwrap();

        fs::set_permissions(&item, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(original.apply(&item, 0o700).is_err());
        fs::set_permissions(&item, fs::Permissions::from_mode(0o600)).unwrap();

        fs::rename(&item, &original_item).unwrap();
        fs::write(&item, "").unwrap();
        fs::set_permissions(&item, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(original.apply(&item, 0o700).is_err());
        assert_eq!(read(&item).unwrap().permissions.unwrap().mode, 0o600);

        fs::remove_file(&item).unwrap();
        symlink(&original_item, &item).unwrap();
        assert!(read(&item).unwrap().permissions.is_none());
        assert!(original.apply(&item, 0o700).is_err());
        assert_eq!(
            read(&original_item).unwrap().permissions.unwrap().mode,
            0o600
        );
    }
}
