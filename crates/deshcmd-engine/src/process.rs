use std::fs::File;
use std::io::{self, Read, Seek};
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::operations::Control;

pub(crate) enum Output<'a> {
    Archive { file: &'a File, limit: Option<u64> },
    Shell,
}

pub(crate) fn run(command: &mut Command, control: &Control, output: Output<'_>) -> io::Result<()> {
    control.check()?;
    let (stdout, limit, tool) = match output {
        Output::Archive { file, limit } => (
            Stdio::from(file.try_clone()?),
            limit.map(|n| (file, n)),
            "Archive tool",
        ),
        Output::Shell => (Stdio::null(), None, "Command shell"),
    };
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let process_group = matches!(output, Output::Shell);
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    if process_group {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut errors = tempfile::tempfile()?;
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let mut child = command
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(errors.try_clone()?)
        .spawn()
        .map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    format!(
                        "{tool} {:?} was not found. Install it or configure its path.",
                        command.get_program()
                    ),
                )
            } else {
                error
            }
        })?;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let (pid, mut paused) = {
        let pid = child.id() as libc::pid_t;
        (if process_group { -pid } else { pid }, false)
    };
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let mut reaped = false;
    let result = loop {
        if control.is_cancelled() {
            break Err(io::Error::other("Cancelled"));
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            let pause = control.is_paused();
            if pause != paused {
                // The unreaped child owns this PID or process group.
                unsafe { libc::kill(pid, if pause { libc::SIGSTOP } else { libc::SIGCONT }) };
                paused = pause;
            }
        }
        if let Some((output, limit)) = limit {
            match output.metadata() {
                Ok(metadata) if metadata.len() > limit => {
                    break Err(io::Error::other("Archive output exceeded its size limit"));
                }
                Err(error) => break Err(error),
                _ => {}
            }
        }
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break Ok(()),
            Ok(Some(status)) => {
                #[cfg(any(target_os = "linux", target_os = "macos"))]
                {
                    reaped = true;
                }
                let mut details = Vec::new();
                let _ = errors
                    .rewind()
                    .and_then(|()| errors.take(8192).read_to_end(&mut details));
                let details = String::from_utf8_lossy(&details);
                break Err(io::Error::other(if details.trim().is_empty() {
                    format!("{tool} exited with {status}")
                } else {
                    match output {
                        Output::Archive { .. } => details.trim().to_owned(),
                        Output::Shell => format!("{tool} exited with {status}. {}", details.trim()),
                    }
                }));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(15)),
            Err(error) => break Err(error),
        }
    };
    if result.is_err() {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if process_group && !reaped {
            // Kill the group before waiting so commands spawned by the shell are included.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
        let _ = child.kill();
        let _ = child.wait();
    }
    result?;
    if let Some((output, limit)) = limit
        && output.metadata()?.len() > limit
    {
        return Err(io::Error::other("Archive output exceeded its size limit"));
    }
    control.check()
}
