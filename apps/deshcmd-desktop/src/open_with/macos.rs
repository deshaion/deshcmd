use std::ffi::OsStr;
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use block2::RcBlock;
use deshcmd_ui::{OpenWithApplication, OpenWithSystemChooser};
use objc2::rc::autoreleasepool;
use objc2_app_kit::{NSRunningApplication, NSWorkspace, NSWorkspaceOpenConfiguration};
use objc2_foundation::{NSArray, NSError, NSFileManager, NSURL};

use super::check_file;

pub(super) fn system_chooser() -> Option<OpenWithSystemChooser> {
    None
}

pub(super) fn applications(path: &Path) -> Result<Vec<OpenWithApplication>, String> {
    check_file(path)?;
    autoreleasepool(|_| {
        let file = NSURL::from_file_path(path).ok_or("Invalid file path.")?;
        let workspace = NSWorkspace::sharedWorkspace();
        let manager = NSFileManager::defaultManager();
        let default = workspace
            .URLForApplicationToOpenURL(&file)
            .and_then(|url| url.to_file_path());
        let mut apps: Vec<_> = workspace
            .URLsForApplicationsToOpenURL(&file)
            .to_vec()
            .into_iter()
            .filter_map(|url| {
                let path = url.to_file_path()?;
                let name = url
                    .path()
                    .map(|path| manager.displayNameAtPath(&path).to_string())
                    .unwrap_or_else(|| {
                        path.file_stem()
                            .unwrap_or(path.as_os_str())
                            .to_string_lossy()
                            .into_owned()
                    });
                Some((
                    default.as_ref() == Some(&path),
                    OpenWithApplication {
                        name,
                        id: path.into_os_string(),
                    },
                ))
            })
            .collect();
        apps.sort_by_key(|(default, _)| !default);
        Ok(apps.into_iter().map(|(_, app)| app).collect())
    })
}

pub(super) fn launch(path: &Path, id: &OsStr) -> Result<(), String> {
    check_file(path)?;
    let (send, receive) = mpsc::channel();
    autoreleasepool(|_| {
        let file = NSURL::from_file_path(path).ok_or("Invalid file path.")?;
        let app = NSURL::from_directory_path(Path::new(id)).ok_or("Invalid application path.")?;
        let completion = RcBlock::new(move |_: *mut NSRunningApplication, error: *mut NSError| {
            // AppKit keeps a non-null error alive for the duration of this callback.
            let result = unsafe { error.as_ref() }.map_or(Ok(()), |error| {
                Err(error.localizedDescription().to_string())
            });
            let _ = send.send(result);
        });
        NSWorkspace::sharedWorkspace()
            .openURLs_withApplicationAtURL_configuration_completionHandler(
                &NSArray::from_retained_slice(&[file]),
                &app,
                &NSWorkspaceOpenConfiguration::new(),
                Some(&completion),
            );
        Ok::<(), String>(())
    })?;
    receive
        .recv_timeout(Duration::from_secs(30))
        .map_err(|error| format!("No launch confirmation from macOS: {error}"))?
}
