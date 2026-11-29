use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};

use super::{LIMIT, Result};

pub(super) const BUNDLE: &str = "DeshCmd.app";
pub(super) const EXECUTABLE: &str = "Contents/MacOS/deshcmd";

pub(super) fn extract(archive: File, destination: &Path) -> Result<()> {
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(archive));
    let mut paths = HashSet::new();
    let mut remaining = LIMIT;
    for entry in archive.entries()? {
        let mut entry = entry?;
        let path: PathBuf = entry.path()?.components().collect();
        let kind = entry.header().entry_type();
        if path.components().next() != Some(Component::Normal(BUNDLE.as_ref()))
            || !path
                .components()
                .all(|part| matches!(part, Component::Normal(_)))
            || (!kind.is_dir() && (!kind.is_file() || path == Path::new(BUNDLE)))
            || !paths.insert(path.clone())
            || paths.len() > 4096
        {
            return Err("Invalid entry in the DeshCmd app archive".into());
        }
        remaining = remaining
            .checked_sub(entry.size())
            .ok_or("DeshCmd app archive exceeds its extracted size limit")?;
        let output = destination.join(path);
        if kind.is_dir() {
            fs::create_dir_all(output)?;
        } else {
            let parent = output
                .parent()
                .ok_or("Missing directory for bundle entry")?;
            fs::create_dir_all(parent)?;
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(output)?;
            io::copy(&mut entry, &mut file)?;
            file.set_permissions(fs::Permissions::from_mode(entry.header().mode()? & 0o755))?;
        }
    }
    let bundle = destination.join(BUNDLE);
    let executable = fs::metadata(bundle.join(EXECUTABLE))?;
    if !bundle.join("Contents/Info.plist").is_file()
        || !executable.is_file()
        || executable.len() == 0
        || executable.permissions().mode() & 0o100 == 0
    {
        return Err("DeshCmd app archive is missing its plist or executable".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Seek;

    use flate2::{Compression, write::GzEncoder};
    use tar::{Builder, EntryType, Header};

    use super::*;

    #[test]
    fn extracts_bundle_resources_and_preserves_the_executable_bit() {
        let directory = tempfile::tempdir().unwrap();
        let mut archive = tempfile::tempfile().unwrap();
        let mut tar = Builder::new(GzEncoder::new(&mut archive, Compression::fast()));
        let files = [
            (
                "DeshCmd.app/Contents/MacOS/deshcmd",
                b"binary".as_slice(),
                0o755,
            ),
            (
                "DeshCmd.app/Contents/Info.plist",
                b"plist".as_slice(),
                0o644,
            ),
            (
                "DeshCmd.app/Contents/Resources/LICENSE",
                b"license".as_slice(),
                0o644,
            ),
        ];
        for (path, data, mode) in files {
            let mut header = Header::new_ustar();
            header.set_entry_type(EntryType::Regular);
            header.set_mode(mode);
            header.set_size(data.len() as u64);
            tar.append_data(&mut header, path, data).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap();
        archive.rewind().unwrap();
        extract(archive, directory.path()).unwrap();
        for (path, data, mode) in files {
            let path = directory.path().join(path);
            assert_eq!(fs::read(&path).unwrap(), data);
            assert_eq!(
                fs::metadata(path).unwrap().permissions().mode() & 0o777,
                mode
            );
        }
    }

    #[test]
    fn rejects_standalone_binaries_and_bundle_links() {
        for (path, kind) in [
            ("deshcmd", EntryType::Regular),
            ("DeshCmd.app/Contents/Resources/link", EntryType::Symlink),
        ] {
            let directory = tempfile::tempdir().unwrap();
            let mut archive = tempfile::tempfile().unwrap();
            let mut tar = Builder::new(GzEncoder::new(&mut archive, Compression::fast()));
            let mut header = Header::new_ustar();
            header.set_entry_type(kind);
            header.set_size(0);
            header.set_mode(0o755);
            if kind.is_symlink() {
                header.set_link_name("/tmp").unwrap();
            }
            tar.append_data(&mut header, path, io::empty()).unwrap();
            tar.into_inner().unwrap().finish().unwrap();
            archive.rewind().unwrap();
            assert!(extract(archive, directory.path()).is_err());
            assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
        }
    }
}
