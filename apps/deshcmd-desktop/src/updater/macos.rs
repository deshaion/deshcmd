use std::ffi::{CString, OsStr};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Seek, SeekFrom};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use tempfile::TempDir;

use super::bundle_archive::{self, BUNDLE, EXECUTABLE};
use super::{
    MANIFEST, Result, SIGNATURE, is_stage_name, platform_asset, public_key, sha256, staged_update,
    verify_hash, wait_for_parent,
};

const HELPER_BUNDLE: &str = "helper.app";

pub(super) fn bundle_for_executable(executable: &Path) -> Result<PathBuf> {
    let bundle = executable
        .ancestors()
        .nth(3)
        .filter(|bundle| {
            bundle.extension() == Some(OsStr::new("app")) && bundle.join(EXECUTABLE) == executable
        })
        .ok_or("DeshCmd updates require an installed .app bundle")?;
    Ok(bundle.to_path_buf())
}

pub(super) fn helper_executable(stage: &Path) -> PathBuf {
    stage.join(HELPER_BUNDLE).join(EXECUTABLE)
}

pub(super) fn copy_helper(bundle: &Path, stage: &Path) -> Result<()> {
    // Preserve the whole signed envelope when running the old app as the helper.
    run(
        &mut Command::new("/usr/bin/ditto")
            .arg(bundle)
            .arg(stage.join(HELPER_BUNDLE)),
        "Could not stage the DeshCmd update helper",
    )
}

pub(super) fn install(target: PathBuf, pid: u32, helper: &Path) -> Result<()> {
    let helper_bundle = bundle_for_executable(helper)?;
    let stage = helper_bundle
        .parent()
        .ok_or("Missing update staging folder")?;
    if helper_executable(stage) != helper
        || stage
            .file_name()
            .and_then(OsStr::to_str)
            .is_none_or(|name| !is_stage_name(name))
        || stage.parent() != target.parent()
        || fs::canonicalize(&target)? != target
        || bundle_for_executable(&target.join(EXECUTABLE))? != target
    {
        return Err("Invalid update staging folder or destination".into());
    }

    if let Err(error) = wait_for_parent(pid) {
        cleanup_stage(stage);
        return Err(error.into());
    }
    let result = replace_and_restart(&target, stage, helper);
    if let Err(error) = result {
        let message = format!("Could not install the DeshCmd update. {error}");
        let _ = restart(&target, stage, Some(&message));
        cleanup_stage(stage);
        return Err(message.into());
    }
    cleanup_stage(stage);
    Ok(())
}

fn cleanup_stage(stage: &Path) {
    let _ = fs::remove_dir_all(stage.join(HELPER_BUNDLE));
    for name in [MANIFEST, SIGNATURE].into_iter().chain(platform_asset()) {
        let _ = fs::remove_file(stage.join(name));
    }
    let _ = fs::remove_file(launch_acknowledgement(stage, std::process::id()));
    // If rollback failed, the old bundle still lives in the extraction directory.
    let _ = fs::remove_dir(stage);
}

fn replace_and_restart(target: &Path, stage: &Path, helper: &Path) -> Result<()> {
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(target.with_file_name(".deshcmd-update.lock"))?;
    lock.lock()?;
    if sha256(File::open(target.join(EXECUTABLE))?)?.as_ref()
        != sha256(File::open(helper)?)?.as_ref()
    {
        return Err("The installed DeshCmd app changed before replacement".into());
    }

    let update = staged_update(stage, &public_key()?)?;
    let mut archive = File::open(stage.join(&update.asset.name))?;
    if archive.metadata()?.len() != update.asset.size
        || hex::encode(sha256(&mut archive)?) != update.asset.sha256
    {
        return Err("DeshCmd update archive SHA-256 or size mismatch".into());
    }
    archive.seek(SeekFrom::Start(0))?;
    let extraction = TempDir::new_in(stage)?;
    bundle_archive::extract(archive, extraction.path())?;
    let replacement = extraction.path().join(BUNDLE);
    verify_hash(
        &replacement.join(EXECUTABLE),
        &update.asset.executable_sha256,
    )?;
    run(
        Command::new("/usr/bin/codesign")
            .args(["--verify", "--deep", "--strict"])
            .arg(&replacement),
        "The updated DeshCmd app has an invalid code signature",
    )?;

    swap(target, &replacement)?;
    if let Err(error) = restart(target, stage, None).and_then(|()| wait_for_launch(stage)) {
        if let Err(rollback) = swap(target, &replacement) {
            // Leave the original bundle in place for manual recovery.
            let original = extraction.keep().join(BUNDLE);
            return Err(format!(
                "{error} Restore the previous app from {}. {rollback}",
                original.display()
            )
            .into());
        }
        return Err(format!("{error} Restored the previous DeshCmd app.").into());
    }
    Ok(())
}

fn swap(target: &Path, replacement: &Path) -> io::Result<()> {
    let target = CString::new(target.as_os_str().as_bytes())?;
    let replacement = CString::new(replacement.as_os_str().as_bytes())?;
    // SAFETY: Both pointers refer to live, NUL-terminated paths.
    if unsafe { libc::renamex_np(target.as_ptr(), replacement.as_ptr(), libc::RENAME_SWAP) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn run(command: &mut Command, description: &str) -> Result<()> {
    let output = command.output()?;
    if !output.status.success() {
        return Err(format!(
            "{description}. {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )
        .into());
    }
    Ok(())
}

fn restart(target: &Path, stage: &Path, error: Option<&str>) -> Result<()> {
    let mut command = Command::new("/usr/bin/open");
    command
        .arg("-n")
        .arg(target)
        .arg("--args")
        .arg("--finish-update")
        .arg(stage.file_name().expect("validated stage"))
        .arg(std::process::id().to_string());
    if let Some(error) = error {
        command.arg(error);
    }
    run(&mut command, "macOS could not launch DeshCmd")
}

fn wait_for_launch(stage: &Path) -> Result<()> {
    let acknowledgement = launch_acknowledgement(stage, std::process::id());
    let deadline = Instant::now() + Duration::from_secs(15);
    while !acknowledgement.is_file() {
        if Instant::now() >= deadline {
            return Err("The updated DeshCmd app did not confirm startup. If macOS blocked the app, download and open the latest DMG manually.".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swaps_entire_bundles_and_can_restore_the_original() {
        let directory = TempDir::new().unwrap();
        let installed = directory.path().join("Renamed DeshCmd.app");
        let staged = directory.path().join(BUNDLE);
        for (bundle, version) in [(&installed, "old"), (&staged, "new")] {
            fs::create_dir_all(bundle.join("Contents/MacOS")).unwrap();
            fs::write(bundle.join(EXECUTABLE), version).unwrap();
            fs::write(bundle.join("Contents/Info.plist"), version).unwrap();
        }
        assert_eq!(
            bundle_for_executable(&installed.join(EXECUTABLE)).unwrap(),
            installed
        );
        swap(&installed, &staged).unwrap();
        assert_eq!(
            fs::read_to_string(installed.join("Contents/Info.plist")).unwrap(),
            "new"
        );
        assert_eq!(fs::read_to_string(staged.join(EXECUTABLE)).unwrap(), "old");
        swap(&installed, &staged).unwrap();
        assert_eq!(
            fs::read_to_string(installed.join(EXECUTABLE)).unwrap(),
            "old"
        );
        assert_eq!(
            fs::read_to_string(staged.join("Contents/Info.plist")).unwrap(),
            "new"
        );
    }
}

fn launch_acknowledgement(stage: &Path, pid: u32) -> PathBuf {
    stage.join(format!("launched-{pid}"))
}

pub(super) fn finish(
    current: &Path,
    name: &str,
    pid: u32,
    message: Option<String>,
) -> Result<Option<String>> {
    if message.is_none() {
        let bundle = bundle_for_executable(current)?;
        let stage = bundle.with_file_name(name);
        if fs::symlink_metadata(&stage).is_ok_and(|metadata| metadata.is_dir())
            && fs::canonicalize(&stage)? == stage
        {
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(launch_acknowledgement(&stage, pid))?;
        }
    }
    Ok(message)
}
