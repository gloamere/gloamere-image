//! Running the rasteriser as a child process with a hard deadline.
//!
//! The whole point of a separate process is that the viewer can walk away from it:
//! if the helper hangs on a malformed file, the parent must kill it rather than
//! inherit the hang. `std` has no `wait_timeout`, so this polls `try_wait` — a
//! coarse but honest implementation whose worst case is one poll interval of latency.
//!
//! Nothing here knows about PDF or WinRT: it runs whatever executable it is given and
//! reports how it ended. That keeps the policy (timeout, kill, output size) testable
//! with a trivial child process instead of a real document.

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

/// A hung helper is killed instead of blocking the viewer forever.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(20);
const POLL_INTERVAL: Duration = Duration::from_millis(25);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunOutcome {
    /// The helper exited on its own with this status.
    Exited(ExitStatus),
    /// The deadline expired and the child was killed.
    TimedOut,
}

#[derive(Debug)]
pub enum RunError {
    Spawn(io::Error),
    /// Killing the child failed; it may still be running, which the caller must know.
    Kill(io::Error),
    Wait(io::Error),
}

impl std::fmt::Display for RunError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Spawn(error) => write!(f, "无法启动 PDF 解码进程：{error}"),
            Self::Kill(error) => write!(f, "无法终止 PDF 解码进程：{error}"),
            Self::Wait(error) => write!(f, "等待 PDF 解码进程失败：{error}"),
        }
    }
}

impl std::error::Error for RunError {}

/// Run `executable` with `arguments` and wait at most `timeout`.
///
/// The child never inherits our stdio: a helper that writes to a closed pipe would
/// otherwise block forever on a full buffer, which is exactly the hang this function
/// exists to bound.
pub fn run(
    executable: &Path,
    arguments: &[String],
    timeout: Duration,
) -> Result<RunOutcome, RunError> {
    run_controlled(executable, arguments, timeout, |_| Ok(()), || false)
}

/// Keep the parent's process guard alive through exit and reap a cancelled job.
pub fn run_controlled<S: AsRef<std::ffi::OsStr>, G>(
    executable: &Path,
    arguments: &[S],
    timeout: Duration,
    attach: impl FnOnce(&Child) -> io::Result<G>,
    cancelled: impl Fn() -> bool,
) -> Result<RunOutcome, RunError> {
    let mut command = Command::new(executable);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = command
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(RunError::Spawn)?;
    let _guard = match attach(&child) {
        Ok(guard) => guard,
        Err(error) => {
            terminate(&mut child)?;
            return Err(RunError::Spawn(error));
        }
    };
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(RunOutcome::Exited(status)),
            Ok(None) => {}
            Err(error) => {
                terminate(&mut child)?;
                return Err(RunError::Wait(error));
            }
        }
        if cancelled() {
            terminate(&mut child)?;
            return Err(RunError::Wait(io::ErrorKind::Interrupted.into()));
        }
        if started.elapsed() >= timeout {
            terminate(&mut child)?;
            return Ok(RunOutcome::TimedOut);
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

fn terminate(child: &mut Child) -> Result<(), RunError> {
    child.kill().map_err(RunError::Kill)?;
    child.wait().map_err(RunError::Wait)?;
    Ok(())
}

/// Where a page raster is written. The helper never receives a path it can pick.
pub fn output_path(directory: &Path, page: u32) -> PathBuf {
    directory.join(format!("page-{page:04}.bgra"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command_interpreter() -> PathBuf {
        PathBuf::from(
            std::env::var("COMSPEC").unwrap_or_else(|_| r"C:\Windows\System32\cmd.exe".into()),
        )
    }

    #[test]
    fn a_fast_child_exits_normally() {
        let outcome = run(
            &command_interpreter(),
            &["/d".into(), "/c".into(), "exit".into(), "0".into()],
            Duration::from_secs(10),
        )
        .expect("spawn");
        match outcome {
            RunOutcome::Exited(status) => assert!(status.success()),
            RunOutcome::TimedOut => panic!("exit must not time out"),
        }
    }

    #[test]
    fn a_hung_child_is_killed_at_the_deadline() {
        let started = Instant::now();
        let outcome = run(
            // Start the delayed child directly so it cannot outlive a killed
            // shell and the test also works with a restricted build PATH.
            &command_interpreter().with_file_name("ping.exe"),
            &["-n".into(), "30".into(), "127.0.0.1".into()],
            Duration::from_millis(300),
        )
        .expect("spawn");
        assert_eq!(outcome, RunOutcome::TimedOut);
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "killing must not wait for the child"
        );
    }

    #[test]
    fn output_paths_are_stable_and_zero_padded() {
        let directory = Path::new(r"C:\temp\pdf");
        assert_eq!(
            output_path(directory, 7),
            PathBuf::from(r"C:\temp\pdf\page-0007.bgra")
        );
        assert_eq!(
            output_path(directory, 7),
            output_path(directory, 7),
            "the same page always maps to the same file"
        );
    }
}
