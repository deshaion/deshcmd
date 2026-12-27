use std::io;
use std::path::Path;
use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::operations::Control;
use crate::{Entry, process};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum CommandTargets {
    Files,
    Folders,
    #[default]
    Both,
}

impl CommandTargets {
    pub fn label(self) -> &'static str {
        match self {
            Self::Files => "Files",
            Self::Folders => "Folders",
            Self::Both => "Files and folders",
        }
    }

    fn matches(self, is_dir: bool) -> bool {
        match self {
            Self::Files => !is_dir,
            Self::Folders => is_dir,
            Self::Both => true,
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct CustomCommand {
    pub name: String,
    pub script: String,
    pub targets: CommandTargets,
}

impl CustomCommand {
    pub fn validate(&self) -> io::Result<()> {
        let message = if self.name.trim().is_empty() || self.name.contains(['\r', '\n', '\0']) {
            "Enter a command name on one line."
        } else if self.script.trim().is_empty() || self.script.contains('\0') {
            "Enter a shell command or script."
        } else {
            return Ok(());
        };
        Err(io::Error::new(io::ErrorKind::InvalidInput, message))
    }

    /// Whether a real filesystem entry can be passed to this command.
    pub fn matches(&self, entry: &Entry) -> bool {
        entry.archive.is_none() && self.targets.matches(entry.is_dir())
    }

    /// Runs one invocation from the item's parent. The path stays separate from the script.
    pub(crate) fn run(&self, path: &Path, control: &Control) -> io::Result<()> {
        let path = std::path::absolute(path)?;
        let metadata = path.metadata()?;
        if !(metadata.is_file() || metadata.is_dir()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Select a regular file or folder.",
            ));
        }
        if !self.targets.matches(metadata.is_dir()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "This command applies to {}.",
                    self.targets.label().to_lowercase()
                ),
            ));
        }
        #[cfg(not(windows))]
        let mut shell = shell(&self.script, &path);
        #[cfg(windows)]
        let mut shell = shell(&self.script, &path)?;
        shell.current_dir(path.parent().unwrap_or(&path));
        process::run(&mut shell, control, process::Output::Shell)
    }
}

#[cfg(not(windows))]
fn shell(script: &str, path: &Path) -> Command {
    let mut shell = Command::new("/bin/sh");
    shell.args(["-c", &format!("file=$1\n{script}"), "deshcmd"]);
    shell.arg(path);
    shell
}

#[cfg(windows)]
fn shell(script: &str, path: &Path) -> io::Result<Command> {
    // Resolve the system shell independently of the selected item's directory.
    let windows = std::env::var_os("SystemRoot")
        .map(std::path::PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or_else(|| io::Error::other("The Windows system directory is unavailable."))?;
    let mut shell = Command::new(windows.join(r"System32\WindowsPowerShell\v1.0\powershell.exe"));
    // Windows PowerShell reads -Command as code. Pass the path as environment data.
    let script = format!(
        "$ErrorActionPreference = 'Stop'\n\
             $global:LASTEXITCODE = 0\n\
             $file = $env:DESHCMD_SELECTED_PATH\n\
             {script}\n\
             if (-not $?) {{ if ($LASTEXITCODE) {{ exit $LASTEXITCODE }}; exit 1 }}"
    );
    shell.args([
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        &script,
    ]);
    shell.env("DESHCMD_SELECTED_PATH", path);
    Ok(shell)
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn powershell_receives_the_path_as_data_and_uses_the_items_parent() {
        let fixture = tempfile::tempdir().unwrap();
        let folder = fixture.path().canonicalize().unwrap();
        let path = folder.join("sample ' $() & [file].txt");
        std::fs::write(&path, []).unwrap();
        let mut command = CustomCommand {
            name: "Record path".into(),
            script: r#"[IO.File]::WriteAllText((Join-Path (Get-Location) 'result.txt'), $file)"#
                .into(),
            targets: CommandTargets::Files,
        };
        command.run(&path, &Control::default()).unwrap();
        assert_eq!(
            std::fs::read_to_string(folder.join("result.txt")).unwrap(),
            path.to_str().unwrap()
        );
        command.script = "cmd.exe /c exit 9".into();
        assert!(command.run(&path, &Control::default()).is_err());
    }
}
