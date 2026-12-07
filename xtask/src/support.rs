//! Shared paths, temporary directories, and process helpers for repository commands.

use std::{
    env, fs,
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime},
};

/// Returns the workspace root, the parent of the `xtask` manifest directory.
pub(crate) fn repo_root() -> Result<PathBuf, String> {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| "xtask manifest directory has no workspace parent".to_string())
}

/// A uniquely named temporary directory that is removed when dropped, including on error paths.
pub(crate) struct TempDir {
    path: PathBuf,
}

impl TempDir {
    pub(crate) fn new(prefix: &str) -> Result<Self, String> {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_err(|error| format!("system clock is before the Unix epoch: {error}"))?
            .as_nanos();
        let path = env::temp_dir().join(format!("{prefix}-{nanos}-{}", std::process::id()));
        fs::create_dir_all(&path).map_err(|error| {
            format!(
                "failed to create temporary directory {}: {error}",
                path.display()
            )
        })?;
        Ok(Self { path })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.path)
            && error.kind() != io::ErrorKind::NotFound
        {
            eprintln!(
                "warning: failed to remove temporary directory {}: {error}",
                self.path.display()
            );
        }
    }
}

/// Runs `command` with stdin closed and captured output, killing it after `timeout`.
///
/// Both output pipes are drained on their own threads while the child runs, so a child that
/// writes more than the pipe buffer cannot stall until the deadline.
pub(crate) fn command_output_with_timeout(
    command: &mut Command,
    timeout: Duration,
) -> Result<Output, String> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| error.to_string())?;
    let stdout = child.stdout.take().map(drain_pipe);
    let stderr = child.stderr.take().map(drain_pipe);
    let deadline = Instant::now() + timeout;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|error| error.to_string())? {
            break status;
        }
        if Instant::now() >= deadline {
            if let Err(error) = child.kill()
                && error.kind() != io::ErrorKind::InvalidInput
            {
                return Err(format!("failed to terminate timed-out process: {error}"));
            }
            child
                .wait()
                .map_err(|error| format!("failed to reap timed-out process: {error}"))?;
            // The reader threads are detached: a surviving grandchild may still hold the pipes.
            return Err(format!("timed out after {timeout:?}"));
        }
        thread::sleep(Duration::from_millis(10));
    };
    Ok(Output {
        status,
        stdout: join_pipe(stdout, "stdout")?,
        stderr: join_pipe(stderr, "stderr")?,
    })
}

fn drain_pipe(mut pipe: impl Read + Send + 'static) -> JoinHandle<io::Result<Vec<u8>>> {
    thread::spawn(move || {
        let mut bytes = Vec::new();
        pipe.read_to_end(&mut bytes).map(|_| bytes)
    })
}

fn join_pipe(
    reader: Option<JoinHandle<io::Result<Vec<u8>>>>,
    name: &str,
) -> Result<Vec<u8>, String> {
    let Some(reader) = reader else {
        return Ok(Vec::new());
    };
    reader
        .join()
        .map_err(|_| format!("{name} reader thread panicked"))?
        .map_err(|error| format!("failed to read child {name}: {error}"))
}

/// Renders a command line for error messages.
pub(crate) fn format_command(command: &Command) -> String {
    let mut parts = vec![command.get_program().to_string_lossy().into_owned()];
    parts.extend(
        command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned()),
    );
    parts.join(" ")
}

/// Runs `command` from the repository root with inherited stdio and requires success.
pub(crate) fn run_in_repo(command: &mut Command) -> Result<(), String> {
    command.current_dir(repo_root()?);
    let rendered = format_command(command);
    let status = command
        .status()
        .map_err(|error| format!("failed to run `{rendered}`: {error}"))?;
    status
        .success()
        .then_some(())
        .ok_or_else(|| format!("command failed ({status}): `{rendered}`"))
}

#[cfg(test)]
mod tests {
    use std::{process::Command, time::Duration};

    use super::command_output_with_timeout;

    #[test]
    fn command_timeout_preserves_completed_output() {
        let mut command = Command::new("sh");
        command.args(["-c", "printf ysa"]);
        let output = command_output_with_timeout(&mut command, Duration::from_secs(1))
            .unwrap_or_else(|error| panic!("completed command failed: {error}"));
        assert!(output.status.success());
        assert_eq!(output.stdout, b"ysa");
    }

    #[test]
    fn command_timeout_terminates_a_stuck_process() {
        let mut command = Command::new("sleep");
        command.arg("10");
        let Err(error) = command_output_with_timeout(&mut command, Duration::from_millis(10))
        else {
            panic!("sleep must exceed the command timeout");
        };
        assert!(error.contains("timed out after 10ms"));
    }

    #[test]
    fn command_timeout_drains_output_larger_than_a_pipe_buffer() {
        let mut command = Command::new("sh");
        command.args(["-c", "head -c 1048576 /dev/zero"]);
        let output = command_output_with_timeout(&mut command, Duration::from_secs(10))
            .unwrap_or_else(|error| panic!("large-output command failed: {error}"));
        assert_eq!(output.stdout.len(), 1_048_576);
    }
}
