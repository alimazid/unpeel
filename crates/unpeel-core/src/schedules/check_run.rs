//! Running a Scheduled Task's check command (#96, ADR 0021): in the user's
//! login shell, as typed, in the task's Project folder, with the Host's
//! environment plus the task and Run ids. No Session and no PTY: stdin is
//! empty, stdout and stderr are captured (bounded), and the check runs in
//! its own process group. One still running at its deadline is killed by
//! that group, only once the group's leader is proven to be the process
//! this Host started (its pid and recorded kernel start time, or its own
//! unreaped child), as every kill path checks. What the exit means is the
//! Host's to say (`unpeel_serve::schedules::check`).

use std::io::Read;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super::{SCHEDULE_ID_ENV, SCHEDULE_RUN_ID_ENV};
use crate::session_host::{self, PidIdentity};

/// Most stdout bytes kept, from its start: more than a Run takes.
const STDOUT_KEEP_BYTES: usize = 64 * 1024;
/// Most stderr bytes kept, from its end: enough for its last line.
const STDERR_KEEP_BYTES: usize = 4 * 1024;
/// How often the wait looks at the check.
const POLL: Duration = Duration::from_millis(50);
/// How long a killed check's pipes get to close.
const DRAIN_GRACE: Duration = Duration::from_secs(1);

/// One check to run.
#[derive(Debug, Clone, Copy)]
pub struct CheckProcess<'a> {
    pub command: &'a str,
    pub cwd: &'a str,
    pub schedule_id: &'a str,
    pub run_id: &'a str,
    pub timeout: Duration,
}

/// How a check ended. `stderr` is the end of what it wrote there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckExit {
    Exited {
        code: i32,
        stdout: String,
        stderr: String,
    },
    Signaled {
        signal: i32,
        stderr: String,
    },
    /// Still running (or holding its output open) at the deadline.
    TimedOut {
        stderr: String,
    },
    /// It could not be started or waited for.
    Error(String),
}

/// Run `process` to its end or its deadline. Blocks: call it off the tick.
pub fn run(process: &CheckProcess<'_>) -> CheckExit {
    let program = shell_program();
    let mut child = match command(&program, process).spawn() {
        Ok(child) => child,
        Err(error) => return CheckExit::Error(format!("could not start {program}: {error}")),
    };
    let pid = child.id();
    let started_at = session_host::process_start_time_ms(pid);
    let stdout = drain(child.stdout.take(), Keep::Head(STDOUT_KEEP_BYTES));
    let stderr = drain(child.stderr.take(), Keep::Tail(STDERR_KEEP_BYTES));
    let deadline = Instant::now() + process.timeout;
    match wait(&mut child, [&stdout, &stderr], deadline) {
        Waited::Exited(status) => exited(status, joined(stdout), joined(stderr)),
        Waited::Error(error) => {
            stop_group(&mut child, pid, started_at);
            CheckExit::Error(format!("could not wait for it: {error}"))
        }
        Waited::Deadline => {
            let stopped = stop_group(&mut child, pid, started_at);
            let stderr = if stopped && settles(&stderr, DRAIN_GRACE) {
                joined(stderr)
            } else {
                String::new()
            };
            CheckExit::TimedOut { stderr }
        }
    }
}

/// The login shell a check runs in: the user's, or `/bin/sh` for one that
/// does not take `-l -c` the POSIX way (as a Session's launch falls back).
fn shell_program() -> String {
    let shell = crate::setup::resolved_user_shell();
    match session_host::shell_family(&shell) {
        session_host::ShellFamily::Posix | session_host::ShellFamily::Fish => shell,
        session_host::ShellFamily::Other => "/bin/sh".to_owned(),
    }
}

fn command(program: &str, process: &CheckProcess<'_>) -> Command {
    let mut command = Command::new(program);
    command
        .args(["-l", "-c", process.command])
        .current_dir(process.cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    session_host::strip_leaked_herdr_process_env(&mut command);
    // No Session: nothing in the check may claim one.
    for key in [
        "UNPEEL_SESSION_ID",
        "UNPEEL_RUNTIME_GENERATION",
        crate::session_identity::TRUST_EXPORTED_ID_ENV,
    ] {
        command.env_remove(key);
    }
    command
        .env("TERM_PROGRAM", "Unpeel")
        .env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"))
        // As a Session's `-c` launch: keeps a dotfile shim from replacing
        // the login shell before the command runs.
        .env("PROCESS_LAUNCHED_BY_Q", "1")
        .env(SCHEDULE_ID_ENV, process.schedule_id)
        .env(SCHEDULE_RUN_ID_ENV, process.run_id);
    command
}

/// Which bytes of a stream are kept; the rest is read and dropped, so the
/// check never blocks on a full pipe.
#[derive(Clone, Copy)]
enum Keep {
    Head(usize),
    Tail(usize),
}

type Drain = Option<JoinHandle<Vec<u8>>>;

fn drain(stream: Option<impl Read + Send + 'static>, keep: Keep) -> Drain {
    let mut stream = stream?;
    thread::Builder::new()
        .name("unpeel-schedule-check".into())
        .spawn(move || {
            let mut kept = Vec::new();
            let mut buffer = [0_u8; 8192];
            while let Ok(read) = stream.read(&mut buffer) {
                if read == 0 {
                    break;
                }
                kept.extend_from_slice(&buffer[..read]);
                match keep {
                    Keep::Head(most) => kept.truncate(most),
                    Keep::Tail(most) => {
                        let excess = kept.len().saturating_sub(most);
                        kept.drain(..excess);
                    }
                }
            }
            kept
        })
        .ok()
}

fn settled(drain: &Drain) -> bool {
    drain.as_ref().is_none_or(JoinHandle::is_finished)
}

fn settles(drain: &Drain, within: Duration) -> bool {
    let until = Instant::now() + within;
    while !settled(drain) && Instant::now() < until {
        thread::sleep(POLL);
    }
    settled(drain)
}

fn joined(drain: Drain) -> String {
    let bytes = drain
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();
    String::from_utf8_lossy(&bytes).into_owned()
}

enum Waited {
    Exited(ExitStatus),
    Deadline,
    Error(std::io::Error),
}

/// Wait for the check's output to close and then its exit. The leader is
/// reaped only once both pipes closed, so until then its pid (the group's
/// id) stays this Host's.
fn wait(child: &mut Child, drains: [&Drain; 2], deadline: Instant) -> Waited {
    loop {
        if drains.iter().all(|drain| settled(drain)) {
            match child.try_wait() {
                Ok(Some(status)) => return Waited::Exited(status),
                Ok(None) => {}
                Err(error) => return Waited::Error(error),
            }
        }
        if Instant::now() >= deadline {
            return Waited::Deadline;
        }
        thread::sleep(POLL);
    }
}

/// Kill the check's process group and reap its leader, once the leader is
/// proven ours: its recorded start time matches, or it is this Host's own
/// unreaped child (a zombie keeps its pid, and so the group's id). Whether
/// it was signalled.
fn stop_group(child: &mut Child, pid: u32, started_at: Option<u64>) -> bool {
    let ours = session_host::recorded_pid_identity(pid, started_at) == PidIdentity::Matches
        || session_host::process_is_zombie(pid);
    let Ok(group) = libc::pid_t::try_from(pid) else {
        return false;
    };
    if !ours {
        log::warn!("schedule check {pid}: not provably ours; not signalling its group");
        return false;
    }
    // SAFETY: killpg only sends a signal; the group id is the leader's pid,
    // proven to be this Host's child above.
    unsafe {
        libc::killpg(group, libc::SIGKILL);
    }
    let _ = child.wait();
    true
}

fn exited(status: ExitStatus, stdout: String, stderr: String) -> CheckExit {
    match (status.code(), status.signal()) {
        (Some(code), _) => CheckExit::Exited {
            code,
            stdout,
            stderr,
        },
        (None, Some(signal)) => CheckExit::Signaled { signal, stderr },
        (None, None) => CheckExit::Error(format!("it ended without a status ({status})")),
    }
}
