//! Child processes that parse untrusted media: no secrets in their environment, bounded in time,
//! memory and output (doc/04 "Untrusted media").

use crate::error::{Result, WorkerError};
use std::ffi::OsStr;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;

/// The only variables a child sees: what it takes to locate binaries and libraries.
const ENV: &[&str] = &["PATH", "LD_LIBRARY_PATH"];

/// Address space of one child; the largest accepted image needs about half of it.
#[cfg(target_os = "linux")]
const MAX_ADDRESS_SPACE: libc::rlim_t = 8 << 30;

const MAX_STDOUT: u64 = 4 << 20;
const MAX_STDERR: u64 = 4 << 10;

pub fn command(program: impl AsRef<OsStr>) -> Command {
    let mut cmd = Command::from(std_command(program));
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    cmd
}

/// The restrictions alone, for a caller that manages the process itself.
pub fn std_command(program: impl AsRef<OsStr>) -> std::process::Command {
    let mut cmd = std::process::Command::new(program);
    cmd.env_clear()
        .envs(ENV.iter().filter_map(|k| Some((k, std::env::var_os(k)?))));
    #[cfg(target_os = "linux")]
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(&mut cmd, || {
            let limit = libc::rlimit {
                rlim_cur: MAX_ADDRESS_SPACE,
                rlim_max: MAX_ADDRESS_SPACE,
            };
            match libc::setrlimit(libc::RLIMIT_AS, &limit) {
                0 => Ok(()),
                _ => Err(std::io::Error::last_os_error()),
            }
        });
    }
    cmd
}

/// Run to completion and return stdout. A missing binary is a retriable worker fault; a failure,
/// crash, timeout or oversized output is a verdict about the file.
pub async fn run(mut cmd: Command, timeout: Duration) -> Result<Vec<u8>> {
    let name = cmd.as_std().get_program().to_string_lossy().into_owned();
    let name = name.rsplit('/').next().unwrap_or_default();
    let mut child = cmd.spawn().map_err(|e| {
        WorkerError::ToolUnavailable(format!("failed to spawn {name} (on PATH?): {e}"))
    })?;
    let stdout = child.stdout.take().expect("piped");
    let stderr = child.stderr.take().expect("piped");
    let work = async {
        let out = tokio::try_join!(
            read_capped(stdout, MAX_STDOUT),
            read_capped(stderr, MAX_STDERR)
        )?;
        Ok::<_, std::io::Error>((out, child.wait().await?))
    };
    let ((stdout, stderr), status) = tokio::time::timeout(timeout, work)
        .await
        .map_err(|_| WorkerError::Imaging(format!("{name} timed out")))??;
    if !status.success() {
        let reason = String::from_utf8_lossy(&stderr);
        return Err(WorkerError::Imaging(format!(
            "{name} failed ({status}): {}",
            reason.trim()
        )));
    }
    if stdout.len() as u64 >= MAX_STDOUT {
        return Err(WorkerError::Imaging(format!("{name} output too large")));
    }
    Ok(stdout)
}

/// The first `cap` bytes; the rest is drained so the child never blocks on a full pipe.
async fn read_capped(mut from: impl AsyncRead + Unpin, cap: u64) -> std::io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    (&mut from).take(cap).read_to_end(&mut buf).await?;
    tokio::io::copy(&mut from, &mut tokio::io::sink()).await?;
    Ok(buf)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    fn sh(script: &str) -> Command {
        let mut cmd = command("sh");
        cmd.args(["-c", script]);
        cmd
    }

    #[tokio::test]
    async fn children_see_no_worker_environment() {
        // CARGO_* variables are set in every test run and stand in for the worker's own.
        assert!(std::env::var_os("CARGO_MANIFEST_DIR").is_some());
        let out = run(sh("env"), Duration::from_secs(5)).await.unwrap();
        assert!(!String::from_utf8(out).unwrap().contains("CARGO_"));
    }

    #[tokio::test]
    async fn failures_are_permanent_except_a_missing_binary() {
        let short = Duration::from_millis(200);
        for script in [
            "exit 3",
            "kill -SEGV $$",
            "sleep 30",
            "yes | head -c 5000000",
        ] {
            let timeout = if script.starts_with("sleep") {
                short
            } else {
                Duration::from_secs(20)
            };
            let err = run(sh(script), timeout).await.unwrap_err();
            assert!(!err.is_retriable(), "{script}: {err}");
        }
        let err = run(command("no-such-tool"), short).await.unwrap_err();
        assert!(err.is_retriable());
    }

    #[tokio::test]
    async fn a_noisy_child_still_succeeds() {
        let out = run(
            sh("yes | head -c 200000 >&2; echo ok"),
            Duration::from_secs(20),
        );
        assert_eq!(out.await.unwrap(), b"ok\n");
    }
}
