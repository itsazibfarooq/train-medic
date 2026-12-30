//! Runs a job and watches it from the outside.
//!
//! The job writes straight to log files and Train Medic follows them. There is
//! no pipe between the two, so the job never waits for Train Medic, and it keeps
//! running if Train Medic is killed.

use crate::analyze::{Analyzer, Diagnosis, Finding, Outcome, Stream};
use crate::proc;
use crate::rules::{Evidence, Layer, Rules};
use crate::style::{Screen, Tone};
use serde::Serialize;
use std::fs::{self, File, OpenOptions};
use std::io::{self, IsTerminal, Read};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const POLL: Duration = Duration::from_millis(50);
const SAMPLE_EVERY: Duration = Duration::from_secs(2);
const MAX_PENDING: usize = 64 * 1024;

pub struct Options {
    pub command: Vec<String>,
    pub base_dir: PathBuf,
    pub stall_after: Duration,
}

/// Everything known about one run. Saved as `case.json`.
#[derive(Debug, Serialize)]
pub struct Case {
    pub command: Vec<String>,
    pub directory: PathBuf,
    pub git: Option<Git>,
    pub started_unix_ms: u128,
    pub duration_ms: u64,
    pub exit_code: i32,
    pub signal: Option<i32>,
    pub peak_rss_bytes: u64,
    pub stalls: Vec<Stall>,
    pub diagnosis: Diagnosis,
}

#[derive(Debug, Serialize)]
pub struct Git {
    pub commit: String,
    pub uncommitted_changes: bool,
}

#[derive(Debug, Serialize)]
pub struct Stall {
    pub at_ms: u64,
    pub silent_ms: u64,
    /// Average CPU cores in use while silent. A hung GPU collective often keeps
    /// a core busy, so high CPU does not mean that the job makes progress.
    pub cpu_cores: Option<f64>,
}

static SIGNALS: AtomicU32 = AtomicU32::new(0);

extern "C" fn on_signal(signal: libc::c_int) {
    SIGNALS.fetch_or(1 << signal, Ordering::Relaxed);
}

/// Signals passed on to the job. Slurm and Kubernetes send these before a kill.
const FORWARDED: [i32; 4] = [libc::SIGTERM, libc::SIGHUP, libc::SIGUSR1, libc::SIGUSR2];

fn catch_signals() {
    for signal in FORWARDED.into_iter().chain([libc::SIGINT]) {
        let handler: extern "C" fn(libc::c_int) = on_signal;
        // SAFETY: the handler only touches an atomic. A handler, unlike SIG_IGN,
        // is reset in the child, so the job keeps its normal signal behaviour.
        unsafe { libc::signal(signal, handler as libc::sighandler_t) };
    }
}

pub fn run(options: &Options, rules: Rules, screen: &mut Screen) -> io::Result<(Case, PathBuf)> {
    let started = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
    let dir = create_run_dir(&options.base_dir, started)?;
    let mut out = Tail::create(&dir.join("stdout.log"), Stream::Stdout)?;
    let mut err = Tail::create(&dir.join("stderr.log"), Stream::Stderr)?;
    let git = git_state();
    let oom_kills = proc::oom_kills();

    catch_signals();
    let mut command = Command::new(&options.command[0]);
    command.args(&options.command[1..]);
    command.stdout(out.writer.take().unwrap()).stderr(err.writer.take().unwrap());
    // Python buffers output that does not go to a terminal, which would hide the
    // last lines before a crash. The fault handler prints a stack on a segfault.
    for name in ["PYTHONUNBUFFERED", "PYTHONFAULTHANDLER"] {
        if std::env::var_os(name).is_none() {
            command.env(name, "1");
        }
    }
    if screen.style.fancy {
        screen.note(Tone::Info, &format!("watching {}", options.command.join(" ")));
    }
    let clock = Instant::now();
    let mut child = command.spawn()?;
    drop(command);
    let pid = child.id();

    let mut analyzer = Analyzer::new(rules);
    let mut stopped = false;
    let mut peak_rss_bytes = 0;
    let mut stalls: Vec<Stall> = Vec::new();
    let mut last_output = clock.elapsed();
    let mut cpu_at_last_output = None;
    let mut next_sample = Duration::ZERO;
    let mut stalled = false;

    let status = loop {
        let exited = child.try_wait()?;
        let now = clock.elapsed();
        // Read after checking for exit, so the last lines are never missed.
        let moved = out.poll(&mut analyzer, screen, now)? | err.poll(&mut analyzer, screen, now)?;
        if let Some(status) = exited {
            break status;
        }

        stopped |= pass_on_signals(pid);

        if moved {
            last_output = now;
            cpu_at_last_output = None;
            stalled = false;
        }
        if now >= next_sample {
            next_sample = now + SAMPLE_EVERY;
            if let Some(usage) = proc::tree_usage(pid) {
                peak_rss_bytes = peak_rss_bytes.max(usage.rss_bytes);
                cpu_at_last_output.get_or_insert((now, usage.cpu_seconds));
            }
        }
        let silent = now - last_output;
        if silent >= options.stall_after && !stalled {
            stalled = true;
            let cpu_cores = cpu_at_last_output.and_then(|(since, cpu)| {
                let elapsed = (now - since).as_secs_f64();
                let used = proc::tree_usage(pid)?.cpu_seconds - cpu;
                (elapsed > 0.0).then(|| (used / elapsed).max(0.0))
            });
            let message = format!("no output for {}s; the job may be stuck", silent.as_secs());
            screen.note(Tone::Warning, &message);
            stalls.push(Stall { at_ms: millis(now), silent_ms: millis(silent), cpu_cores });
        }
        sleep(POLL);
    };

    let now = clock.elapsed();
    out.finish(&mut analyzer, screen, now);
    err.finish(&mut analyzer, screen, now);

    let signal = status.signal();
    if let (Some(before), Some(after)) = (oom_kills, proc::oom_kills()) {
        if after > before && !status.success() {
            analyzer.system(kernel_oom(after - before, millis(now)));
        }
    }
    // Ctrl-C reaches the job directly; Python turns it into exit code 130.
    let interrupted = SIGNALS.load(Ordering::Relaxed) & (1 << libc::SIGINT) != 0;
    let outcome = if status.success() {
        Outcome::Success
    } else if stopped || interrupted || signal == Some(libc::SIGINT) {
        Outcome::Stopped
    } else {
        Outcome::Failure
    };
    let case = Case {
        command: options.command.clone(),
        directory: std::env::current_dir()?,
        git,
        started_unix_ms: started,
        duration_ms: millis(now),
        exit_code: status.code().unwrap_or_else(|| 128 + signal.unwrap_or(0)),
        signal,
        peak_rss_bytes,
        stalls,
        diagnosis: analyzer.diagnose(outcome),
    };
    let json = serde_json::to_string_pretty(&case).map_err(io::Error::other)?;
    fs::write(dir.join("case.json"), json)?;
    Ok((case, dir))
}

/// Returns true if the job was asked to stop.
fn pass_on_signals(pid: u32) -> bool {
    let mut stop = false;
    // At a terminal, Ctrl-C already reached the job through the process group.
    let forward_interrupt = !io::stdin().is_terminal();
    let pending = SIGNALS.load(Ordering::Relaxed);
    for signal in FORWARDED.into_iter().chain(forward_interrupt.then_some(libc::SIGINT)) {
        if pending & (1 << signal) != 0 {
            if signal != libc::SIGINT {
                SIGNALS.fetch_and(!(1 << signal), Ordering::Relaxed);
            } else if INTERRUPT_SENT.swap(1, Ordering::Relaxed) != 0 {
                continue;
            }
            // SAFETY: the child has not been waited for yet, so the pid is still its own.
            unsafe { libc::kill(pid as i32, signal) };
            stop |= signal == libc::SIGTERM || signal == libc::SIGHUP || signal == libc::SIGINT;
        }
    }
    stop
}

static INTERRUPT_SENT: AtomicU32 = AtomicU32::new(0);

fn kernel_oom(kills: u64, at_ms: u64) -> Finding {
    Finding {
        rule: "host.oom_killed".into(),
        layer: Layer::Hardware,
        evidence: Evidence::Cause,
        meaning: "The kernel killed a process because the memory limit was reached.".into(),
        advice: "Raise the job's memory limit, or reduce data loader workers and prefetching.".into(),
        stream: Stream::System,
        line_number: 0,
        line: format!("cgroup memory.events: oom_kill rose by {kills}"),
        rank: None,
        at_ms,
        count: kills,
    }
}

/// Follows one log file: copies it to the terminal and feeds it to the analyzer.
struct Tail {
    reader: File,
    writer: Option<File>,
    stream: Stream,
    pending: Vec<u8>,
}

impl Tail {
    fn create(path: &Path, stream: Stream) -> io::Result<Tail> {
        let writer = OpenOptions::new().append(true).create_new(true).mode(0o600).open(path)?;
        Ok(Tail { reader: File::open(path)?, writer: Some(writer), stream, pending: Vec::new() })
    }

    fn poll(&mut self, analyzer: &mut Analyzer, screen: &mut Screen, now: Duration) -> io::Result<bool> {
        let mut buffer = [0u8; 64 * 1024];
        let mut moved = false;
        loop {
            let read = self.reader.read(&mut buffer)?;
            if read == 0 {
                return Ok(moved);
            }
            moved = true;
            screen.job(self.stream, &buffer[..read]);
            self.pending.extend_from_slice(&buffer[..read]);
            self.take_lines(analyzer, screen, now);
        }
    }

    fn take_lines(&mut self, analyzer: &mut Analyzer, screen: &mut Screen, now: Duration) {
        let mut start = 0;
        // Progress bars end their updates with \r, not \n.
        while let Some(length) = self.pending[start..].iter().position(|b| matches!(b, b'\n' | b'\r')) {
            feed(analyzer, screen, self.stream, &self.pending[start..start + length], now);
            start += length + 1;
        }
        self.pending.drain(..start);
        if self.pending.len() > MAX_PENDING {
            feed(analyzer, screen, self.stream, &self.pending, now);
            self.pending.clear();
        }
    }

    fn finish(&mut self, analyzer: &mut Analyzer, screen: &mut Screen, now: Duration) {
        if !self.pending.is_empty() {
            feed(analyzer, screen, self.stream, &self.pending, now);
        }
    }
}

fn feed(analyzer: &mut Analyzer, screen: &mut Screen, stream: Stream, bytes: &[u8], now: Duration) {
    if let Some(finding) = analyzer.line(stream, &String::from_utf8_lossy(bytes), millis(now)) {
        let tone = if finding.evidence == Evidence::Cause { Tone::Bad } else { Tone::Warning };
        screen.note(tone, &finding.meaning);
    }
}

fn millis(duration: Duration) -> u64 {
    duration.as_millis() as u64
}

fn create_run_dir(base: &Path, started: u128) -> io::Result<PathBuf> {
    let mut builder = fs::DirBuilder::new();
    // Logs can hold secrets, so only the owner may read them.
    builder.recursive(true).mode(0o700);
    builder.create(base.join("runs"))?;
    let ignore = base.join(".gitignore");
    if !ignore.exists() {
        fs::write(ignore, "*\n")?;
    }
    let dir = base.join("runs").join(format!("{started}-{}", std::process::id()));
    builder.recursive(false).create(&dir)?;
    Ok(dir)
}

fn git_state() -> Option<Git> {
    let git = |args: &[&str]| {
        let output = Command::new("git").args(args).output().ok()?;
        output.status.success().then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
    };
    Some(Git {
        commit: git(&["rev-parse", "HEAD"])?,
        uncommitted_changes: !git(&["status", "--porcelain", "--untracked-files=no"])?.is_empty(),
    })
}
