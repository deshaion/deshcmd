use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fs::OpenOptions;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use deshcmd_ui::{OpenWithApplication, OpenWithSystemChooser};
use gio::prelude::*;
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{Fd, OwnedObjectPath, OwnedValue, Value};

use super::check_file;

pub(super) fn system_chooser() -> Option<OpenWithSystemChooser> {
    Path::new("/.flatpak-info")
        .exists()
        .then_some(choose_on_host)
}

fn content_type(file: &gio::File) -> Result<Option<gio::glib::GString>, String> {
    let info = file
        .query_info(
            "standard::content-type",
            gio::FileQueryInfoFlags::NONE,
            gio::Cancellable::NONE,
        )
        .map_err(|error| error.to_string())?;
    Ok(info.content_type())
}

fn registered_apps(file: &gio::File) -> Result<Vec<gio::AppInfo>, String> {
    let Some(content_type) = content_type(file)? else {
        return Ok(Vec::new());
    };
    let default = gio::AppInfo::default_for_type(&content_type, false);
    Ok(default
        .into_iter()
        .chain(gio::AppInfo::all_for_type(&content_type))
        .collect())
}

pub(super) fn applications(path: &Path) -> Result<Vec<OpenWithApplication>, String> {
    if system_chooser().is_some() {
        return Ok(Vec::new());
    }
    check_file(path)?;
    let mut apps = Vec::new();
    for app in registered_apps(&gio::File::for_path(path))? {
        if let Some(id) = app.id() {
            let id = OsString::from(id.as_str());
            if !apps.iter().any(|app: &OpenWithApplication| app.id == id) {
                apps.push(OpenWithApplication {
                    name: app.display_name().to_string(),
                    id,
                });
            }
        }
    }
    Ok(apps)
}

pub(super) fn launch(path: &Path, id: &OsStr) -> Result<(), String> {
    check_file(path)?;
    let file = gio::File::for_path(path);
    let app = registered_apps(&file)?
        .into_iter()
        .find(|app| {
            app.id()
                .is_some_and(|candidate| OsStr::new(candidate.as_str()) == id)
        })
        .ok_or_else(|| "The selected application is no longer available.".to_owned())?;
    app.launch(&[file], gio::AppLaunchContext::NONE)
        .map_err(|error| format!("Could not open with {}: {error}", app.display_name()))
}

fn choose_on_host(path: &Path) -> Result<(), String> {
    check_file(path)?;
    // Open nonblocking so a FIFO substituted after the metadata check cannot hang the chooser.
    let mut options = OpenOptions::new();
    options.read(true).custom_flags(libc::O_NONBLOCK);
    let (file, writable) = match options.write(true).open(path) {
        Ok(file) => (file, true),
        Err(_) => (
            options
                .write(false)
                .open(path)
                .map_err(|error| error.to_string())?,
            false,
        ),
    };
    if !file
        .metadata()
        .map_err(|error| error.to_string())?
        .is_file()
    {
        return Err("Select a regular file.".into());
    }
    portal_open(&file, writable).map_err(|error| format!("System app chooser: {error}"))
}

fn portal_open(file: &std::fs::File, writable: bool) -> Result<(), Box<dyn std::error::Error>> {
    const PORTAL: &str = "org.freedesktop.portal.Desktop";
    let connection = Connection::session()?;
    let sender = connection
        .unique_name()
        .ok_or("D-Bus has no unique client name")?;
    let sender = sender.as_str().trim_start_matches(':').replace('.', "_");
    // Each invocation owns a new connection. Subscribe before the call so an immediate response
    // (including a portal without an app chooser backend) cannot be missed.
    let token = "deshcmd_open_with";
    let expected = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");
    let request = Proxy::new(
        &connection,
        PORTAL,
        expected.as_str(),
        "org.freedesktop.portal.Request",
    )?;
    let mut replies = request.receive_signal("Response")?;
    let portal = Proxy::new(
        &connection,
        PORTAL,
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.OpenURI",
    )?;
    let version: u32 = portal.get_property("version")?;
    if version < 3 {
        return Err("This portal does not support choosing an application.".into());
    }
    let options = HashMap::from([
        ("ask", Value::from(true)),
        ("writable", Value::from(writable)),
        ("handle_token", Value::from(token)),
    ]);
    let handle: OwnedObjectPath = portal.call("OpenFile", &("", Fd::from(file), options))?;
    if handle.as_str() != expected {
        return Err("The portal returned an unexpected request handle.".into());
    }
    let reply = replies
        .next()
        .ok_or("The portal closed the request without a response.")?;
    let (response, _): (u32, HashMap<String, OwnedValue>) = reply.body().deserialize()?;
    match response {
        0 | 1 => Ok(()), // Successful handoff or user cancellation.
        _ => Err("The portal could not open the file.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::process::Command;
    use std::time::{Duration, Instant};

    #[test]
    fn registered_app_receives_the_selected_file() {
        const CHILD_ROOT: &str = "DESHCMD_OPEN_WITH_TEST_ROOT";
        const DESKTOP_ID: &str = "org.deshcmd.OpenWithFixture.desktop";
        if let Some(root) = std::env::var_os(CHILD_ROOT) {
            let root = Path::new(&root);
            let input = root.join("test café & notes.txt");
            let output = root.join("opened.txt");
            let apps = applications(&input).unwrap();
            let first = apps.first().unwrap();
            assert_eq!(first.name, "Open With Fixture");
            assert_eq!(first.id, DESKTOP_ID);
            launch(&input, &first.id).unwrap();

            let deadline = Instant::now() + Duration::from_secs(3);
            while fs::read(&output).ok().as_deref() != Some(b"test file") {
                assert!(
                    Instant::now() < deadline,
                    "the selected app did not receive the file"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            return;
        }

        // GIO caches XDG directories for the life of the process. Isolate the registration from
        // the user's environment and from the rest of the test harness.
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let config = root.join("config");
        let data = root.join("data");
        fs::create_dir_all(data.join("applications")).unwrap();
        fs::create_dir(&config).unwrap();
        fs::write(root.join("test café & notes.txt"), "test file").unwrap();
        fs::write(
            data.join("applications").join(DESKTOP_ID),
            format!(
                "[Desktop Entry]\nType=Application\nName=Open With Fixture\nExec=/bin/cp %f \"{}\"\nMimeType=text/plain;\n",
                root.join("opened.txt").display()
            ),
        ).unwrap();
        fs::write(
            config.join("mimeapps.list"),
            format!("[Default Applications]\ntext/plain={DESKTOP_ID};\n[Added Associations]\ntext/plain={DESKTOP_ID};\n"),
        ).unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "open_with::platform::tests::registered_app_receives_the_selected_file",
                "--nocapture",
            ])
            .env(CHILD_ROOT, root)
            .env("XDG_CONFIG_HOME", config)
            .env("XDG_DATA_HOME", data)
            .env_remove("GIO_USE_PORTALS")
            .output()
            .unwrap();
        assert!(
            output.status.success() && root.join("opened.txt").exists(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
    }
}
