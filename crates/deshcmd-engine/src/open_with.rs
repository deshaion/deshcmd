use std::io;
use std::path::Path;
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenWithCommand {
    pub name: String,
    pub extensions: Vec<String>,
    pub executable: String,
    pub arguments: Vec<String>,
}

impl OpenWithCommand {
    pub fn is_valid_extension(extension: &str) -> bool {
        let extension = normalized_extension(extension);
        !extension.is_empty()
            && !extension
                .chars()
                .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '.' | '/' | '\\' | ','))
    }

    pub fn for_extension(extension: Option<&str>) -> Self {
        Self {
            name: String::new(),
            extensions: extension.into_iter().map(str::to_owned).collect(),
            executable: String::new(),
            arguments: vec!["{file}".into()],
        }
    }

    pub fn validate(&self) -> io::Result<()> {
        let error = if self.name.trim().is_empty() {
            "Enter a name."
        } else if self.extensions.is_empty()
            || self
                .extensions
                .iter()
                .any(|ext| !Self::is_valid_extension(ext))
        {
            "Enter one or more file extensions, such as jpg, jpeg."
        } else if self.executable.trim().is_empty() || self.executable.contains('\0') {
            "Enter an executable name or path."
        } else if !self.arguments.iter().any(|arg| arg == "{file}") {
            "Add {file} as a separate argument."
        } else if self.arguments.iter().any(|arg| arg.contains('\0')) {
            "Arguments cannot contain null characters."
        } else {
            return Ok(());
        };
        Err(io::Error::new(io::ErrorKind::InvalidInput, error))
    }

    pub fn matches(&self, path: &Path) -> bool {
        path.extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| {
                let ext = ext.to_lowercase();
                self.extensions
                    .iter()
                    .any(|saved| normalized_extension(saved).to_lowercase() == ext)
            })
    }

    fn command_for(&self, path: &Path) -> io::Result<Command> {
        self.validate()?;
        let path = std::path::absolute(path)?;
        #[cfg(windows)]
        validate_windows_executable(&self.executable)?;
        let mut command = Command::new(&self.executable);
        for argument in &self.arguments {
            if argument == "{file}" {
                command.arg(&path);
            } else {
                command.arg(argument);
            }
        }
        Ok(command)
    }

    pub fn launch(&self, path: &Path) -> io::Result<()> {
        let mut command = self.command_for(path)?;
        if !path.metadata()?.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Select a regular file.",
            ));
        }
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;

            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let (started, result) = std::sync::mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("deshcmd-open-with-child".into())
            .spawn(move || match command.spawn() {
                Ok(mut child) => {
                    let _ = started.send(Ok(()));
                    let _ = child.wait();
                }
                Err(error) => {
                    let _ = started.send(Err(error));
                }
            })?;
        result.recv().map_err(io::Error::other)?
    }
}

fn normalized_extension(extension: &str) -> &str {
    let extension = extension.trim();
    extension.strip_prefix('.').unwrap_or(extension)
}

#[cfg(windows)]
fn validate_windows_executable(executable: &str) -> io::Result<()> {
    let extension = Path::new(executable.trim_end_matches([' ', '.']))
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default();
    if extension.eq_ignore_ascii_case("bat") || extension.eq_ignore_ascii_case("cmd") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Choose an executable program. Windows batch files require a shell.",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule() -> OpenWithCommand {
        OpenWithCommand {
            name: "Inspect metadata".into(),
            extensions: vec![".JPG".into(), " jpeg ".into()],
            executable: "exiftool".into(),
            arguments: vec!["-G".into(), "{file}".into()],
        }
    }

    #[test]
    fn matches_only_the_final_extension_case_insensitively() {
        let rule = rule();
        assert!(rule.matches(Path::new("my.file.jPg")));
        assert!(rule.matches(Path::new("a.JPEG")));
        assert!(!rule.matches(Path::new("my.jpg.png")));
        assert!(!rule.matches(Path::new(".jpg")));
        assert!(!rule.matches(Path::new("jpg")));
    }

    #[test]
    fn passes_the_filename_as_one_native_argument() {
        let file = Path::new("a space & café.jpg");
        let command = rule().command_for(file).unwrap();
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(
            args,
            [
                "-G".as_ref(),
                std::path::absolute(file).unwrap().as_os_str()
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn preserves_non_utf8_paths() {
        use std::os::unix::ffi::OsStrExt;
        let file = Path::new(std::ffi::OsStr::from_bytes(b"/tmp/raw\xff.jpg"));
        let command = rule().command_for(file).unwrap();
        assert_eq!(command.get_args().nth(1), Some(file.as_os_str()));
    }

    #[test]
    fn validates_rules_and_reports_a_missing_program() {
        let mut rule = rule();
        rule.arguments = vec!["--input={file}".into()];
        assert_eq!(
            rule.validate().unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        rule.arguments = vec!["{file}".into()];
        rule.extensions = vec![".".into()];
        assert!(rule.validate().is_err());
        rule.extensions = vec!["jpg".into()];
        let directory = tempfile::tempdir().unwrap();
        rule.executable = directory
            .path()
            .join("missing.exe")
            .to_str()
            .unwrap()
            .into();
        let file = directory.path().join("file.jpg");
        std::fs::write(&file, []).unwrap();
        assert_eq!(
            rule.launch(&file).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }
}
