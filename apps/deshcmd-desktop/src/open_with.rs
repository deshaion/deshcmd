#[cfg(target_os = "linux")]
#[path = "open_with/linux.rs"]
mod platform;
#[cfg(target_os = "macos")]
#[path = "open_with/macos.rs"]
mod platform;
#[cfg(windows)]
#[path = "open_with/windows.rs"]
mod platform;

use std::path::Path;

use deshcmd_ui::OpenWithDesktop;

pub(super) fn desktop() -> OpenWithDesktop {
    OpenWithDesktop {
        applications: platform::applications,
        launch: platform::launch,
        choose_another: platform::system_chooser(),
    }
}

fn check_file(path: &Path) -> Result<(), String> {
    match path.metadata() {
        Ok(metadata) if metadata.is_file() => Ok(()),
        Ok(_) => Err("Select a regular file.".into()),
        Err(error) => Err(format!("{}: {error}", deshcmd_engine::path_label(path))),
    }
}
