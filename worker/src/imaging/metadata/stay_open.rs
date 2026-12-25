//! A pool of stay-open ExifTool processes (feature 37 §3.1). Every call blocks.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

const MAX_STDOUT: usize = 4 << 20;
const MAX_STDERR: u64 = 4 << 10;

#[derive(Debug, thiserror::Error)]
pub enum CallError {
    /// The process, not the file: missing, dead or stuck. It is never reused.
    #[error("{0}")]
    Fault(String),
    /// ExifTool's own verdict: a non-zero status for this call.
    #[error("{0}")]
    Rejected(String),
}

fn fault(e: impl std::fmt::Display) -> CallError {
    CallError::Fault(e.to_string())
}

/// Idle processes; grows to peak concurrency.
pub struct Pool {
    command: fn() -> Command,
    timeout: Duration,
    idle: Mutex<Vec<Process>>,
}

impl Pool {
    pub const fn new(command: fn() -> Command, timeout: Duration) -> Self {
        Self {
            command,
            timeout,
            idle: Mutex::new(Vec::new()),
        }
    }

    /// Run one ExifTool command and return its stdout; `Ok` means ExifTool reported status 0.
    pub fn execute(&self, args: &[impl AsRef<str>]) -> Result<Vec<u8>, CallError> {
        let mut request = String::new();
        for arg in args {
            // Arguments are newline-separated: a control character would inject options.
            if arg.as_ref().contains(char::is_control) {
                return Err(CallError::Rejected("control character in argument".into()));
            }
            request.push_str(arg.as_ref());
            request.push('\n');
        }
        // On stdout, so that the outcome cannot arrive after the end marker as stderr can.
        request.push_str("-echo3\nstatus=${status}\n-execute\n");

        let idle = self.idle().pop();
        let mut process = match idle {
            Some(process) => process,
            None => Process::spawn((self.command)())?,
        };
        let (stdout, ok) = process.call(request, self.timeout)?;
        let errors = process.take_errors().map_err(fault)?;
        self.idle().push(process);
        if ok {
            Ok(stdout)
        } else {
            Err(CallError::Rejected(errors))
        }
    }

    fn idle(&self) -> std::sync::MutexGuard<'_, Vec<Process>> {
        self.idle.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

type Reply = io::Result<(Vec<u8>, bool)>;

/// One child. A thread owns its pipes, so that a call can stop waiting for a stuck process.
struct Process {
    child: Child,
    requests: Sender<String>,
    replies: Receiver<Reply>,
    /// Shares its offset with the child's stderr.
    stderr: File,
}

impl Process {
    fn spawn(mut command: Command) -> Result<Self, CallError> {
        let stderr = tempfile::tempfile().map_err(fault)?;
        let mut child = command
            .args(["-stay_open", "True", "-@", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(stderr.try_clone().map_err(fault)?)
            .spawn()
            .map_err(|e| fault(format!("failed to spawn (on PATH?): {e}")))?;
        let mut stdin = child.stdin.take().expect("piped");
        let mut stdout = BufReader::new(child.stdout.take().expect("piped"));
        let (requests, inbox) = mpsc::channel::<String>();
        let (outbox, replies) = mpsc::channel();
        std::thread::spawn(move || {
            for request in inbox {
                let reply = exchange(&mut stdin, &mut stdout, &request);
                if outbox.send(reply).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            child,
            requests,
            replies,
            stderr,
        })
    }

    fn call(&self, request: String, timeout: Duration) -> Result<(Vec<u8>, bool), CallError> {
        self.requests.send(request).map_err(fault)?;
        match self.replies.recv_timeout(timeout) {
            Ok(reply) => reply.map_err(fault),
            Err(RecvTimeoutError::Timeout) => Err(fault("timed out")),
            Err(e) => Err(fault(e)),
        }
    }

    fn take_errors(&mut self) -> io::Result<String> {
        let mut text = Vec::new();
        self.stderr.rewind()?;
        (&self.stderr).take(MAX_STDERR).read_to_end(&mut text)?;
        self.stderr.set_len(0)?;
        self.stderr.rewind()?;
        Ok(String::from_utf8_lossy(&text).trim().to_string())
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Send one command and read its output up to the end marker: the output, and whether the status
/// was 0. No tag value can forge the marker, JSON escapes its newlines.
fn exchange(stdin: &mut ChildStdin, stdout: &mut BufReader<ChildStdout>, request: &str) -> Reply {
    let invalid = |what: &str| io::Error::new(io::ErrorKind::InvalidData, what);
    stdin.write_all(request.as_bytes())?;
    let mut out = Vec::new();
    loop {
        let line = out.len();
        let left = (MAX_STDOUT - line) as u64;
        if left == 0 {
            return Err(invalid("output too large"));
        }
        if stdout.by_ref().take(left).read_until(b'\n', &mut out)? == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "process died"));
        }
        if &out[line..] == b"{ready}\n" {
            out.truncate(line);
            break;
        }
    }
    let at = out
        .windows(7)
        .rposition(|w| w == b"status=")
        .ok_or_else(|| invalid("no status reported"))?;
    let ok = &out[at..] == b"status=0\n";
    out.truncate(at);
    Ok((out, ok))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::imaging::metadata::exiftool_available;
    use crate::tool;
    use std::time::Instant;

    const LONG: Duration = Duration::from_secs(60);

    fn real() -> Command {
        tool::std_command("exiftool")
    }

    fn pid(pool: &Pool) -> i32 {
        pool.idle().last().expect("an idle process").child.id() as i32
    }

    fn signal(pid: i32, signal: i32) {
        assert_eq!(unsafe { libc::kill(pid, signal) }, 0);
    }

    macro_rules! needs_exiftool {
        () => {
            if !exiftool_available() {
                eprintln!("exiftool not found; skipping");
                return;
            }
        };
    }

    #[test]
    fn the_outcome_does_not_depend_on_when_stderr_arrives() {
        needs_exiftool!();
        fn late_stderr() -> Command {
            let mut cmd = tool::std_command("bash");
            let script =
                r#"exec exiftool "$@" 2> >(while read -r l; do sleep 0.05; echo "$l" >&2; done)"#;
            cmd.args(["-c", script, "exiftool"]);
            cmd
        }
        let pool = Pool::new(late_stderr, LONG);
        for _ in 0..20 {
            let refused = pool.execute(&["-Make=x", "/nonexistent.jpg"]);
            assert!(matches!(refused, Err(CallError::Rejected(_))));
            assert_eq!(pool.execute(&["-ver"]).unwrap().last(), Some(&b'\n'));
        }
    }

    #[test]
    fn a_process_is_reused_and_reports_each_calls_own_errors() {
        needs_exiftool!();
        let pool = Pool::new(real, LONG);
        for name in ["/nonexistent-a", "/nonexistent-b"] {
            let e = pool.execute(&[name]).unwrap_err().to_string();
            assert_eq!(e, format!("Error: File not found - {name}"));
        }
        let first = pid(&pool);
        pool.execute(&["-ver"]).unwrap();
        assert_eq!(pid(&pool), first);
        assert_eq!(pool.idle().len(), 1);
    }

    #[test]
    fn a_stuck_or_dead_process_is_replaced() {
        needs_exiftool!();
        let pool = Pool::new(real, Duration::from_secs(5));
        for sig in [libc::SIGSTOP, libc::SIGKILL] {
            pool.execute(&["-ver"]).unwrap();
            let broken = pid(&pool);
            signal(broken, sig);
            let start = Instant::now();
            let e = pool.execute(&["-ver"]).unwrap_err();
            assert!(matches!(e, CallError::Fault(_)), "{e}");
            assert!(start.elapsed() < Duration::from_secs(20));
            assert!(pool.idle().is_empty());
            assert!(!std::path::Path::new(&format!("/proc/{broken}")).exists());
        }
        pool.execute(&["-ver"]).unwrap();
    }

    #[test]
    fn calls_run_side_by_side() {
        fn slow() -> Command {
            let mut cmd = tool::std_command("sh");
            let script = r#"while read -r l; do [ "$l" = -execute ] || continue
                sleep 0.5; printf 'status=0\n{ready}\n'; done"#;
            cmd.args(["-c", script]);
            cmd
        }
        let pool = Pool::new(slow, LONG);
        let start = Instant::now();
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| pool.execute(&["-ver"]).unwrap());
            }
        });
        assert!(start.elapsed() < Duration::from_secs(3));
        assert_eq!(pool.idle().len(), 8);
    }

    #[test]
    fn an_unreported_or_endless_outcome_is_a_fault() {
        fn no_status() -> Command {
            let mut cmd = tool::std_command("sh");
            cmd.args(["-c", "echo '{ready}'; sleep 60"]);
            cmd
        }
        fn endless() -> Command {
            let mut cmd = tool::std_command("sh");
            cmd.args(["-c", "exec yes"]);
            cmd
        }
        for command in [no_status as fn() -> Command, endless] {
            let e = Pool::new(command, LONG).execute(&["-ver"]).unwrap_err();
            assert!(matches!(e, CallError::Fault(_)), "{e}");
        }
    }

    #[test]
    fn a_control_character_never_reaches_the_process() {
        let pool = Pool::new(|| unreachable!(), LONG);
        for arg in ["-Make=a\n-Model=b", "/tmp/a\r.jpg", "-Make=a\0"] {
            assert!(matches!(pool.execute(&[arg]), Err(CallError::Rejected(_))));
        }
    }

    #[test]
    fn a_process_has_no_worker_environment_and_bounded_memory() {
        needs_exiftool!();
        let pool = Pool::new(real, LONG);
        pool.execute(&["-ver"]).unwrap();
        let proc = format!("/proc/{}", pid(&pool));
        let environ = std::fs::read(format!("{proc}/environ")).unwrap();
        assert!(!String::from_utf8_lossy(&environ).contains("CARGO_"));
        let limits = std::fs::read_to_string(format!("{proc}/limits")).unwrap();
        let memory = limits.lines().find(|l| l.starts_with("Max address space"));
        assert!(memory.unwrap().contains(&(8u64 << 30).to_string()));
    }
}
