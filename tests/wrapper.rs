//! Checks that wrapping a job does not change how it behaves.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

fn medic(name: &str, options: &[&str], script: &str) -> (Command, PathBuf) {
    let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_train-medic"));
    command.arg("run").arg("--dir").arg(base.join("medic")).args(options);
    command.args(["--", "sh", "-c", script]).current_dir(&base).stdin(Stdio::null());
    (command, base)
}

fn case(base: &std::path::Path) -> serde_json::Value {
    let run = fs::read_dir(base.join("medic/runs")).unwrap().next().unwrap().unwrap().path();
    serde_json::from_str(&fs::read_to_string(run.join("case.json")).unwrap()).unwrap()
}

fn wait_for(path: PathBuf) {
    let start = Instant::now();
    while !path.exists() {
        assert!(start.elapsed() < Duration::from_secs(10), "{} never appeared", path.display());
        sleep(Duration::from_millis(20));
    }
}

#[test]
fn keeps_output_and_exit_code() {
    let (mut command, _) = medic("output", &[], r"printf 'a\nb'; printf 'c\000d' >&2; exit 7");
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert_eq!(output.stdout, b"a\nb");
    assert!(output.stderr.starts_with(b"c\0d"));
}

#[test]
fn reports_death_by_signal() {
    let (mut command, base) = medic("signal", &[], "kill -SEGV $$");
    assert_eq!(command.output().unwrap().status.code(), Some(128 + 11));
    assert_eq!(case(&base)["signal"], 11);
    assert_eq!(case(&base)["diagnosis"]["status"], "unknown");
}

#[test]
fn does_not_wait_for_background_processes() {
    let (mut command, _) = medic("background", &[], "sleep 20 & echo done");
    let start = Instant::now();
    command.output().unwrap();
    assert!(start.elapsed() < Duration::from_secs(10));
}

#[test]
fn passes_sigterm_to_the_job() {
    let script = "trap 'echo saved > saved; exit 3' TERM; touch ready; while :; do sleep 0.05; done";
    let (mut command, base) = medic("sigterm", &[], script);
    let mut medic = command.stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    wait_for(base.join("ready"));
    unsafe { libc::kill(medic.id() as i32, libc::SIGTERM) };
    assert_eq!(medic.wait().unwrap().code(), Some(3));
    assert!(base.join("saved").exists());
    assert_eq!(case(&base)["diagnosis"]["status"], "stopped");
}

#[test]
fn job_survives_if_train_medic_is_killed() {
    let script = "touch ready; sleep 0.5; echo still here; echo err >&2; touch finished";
    let (mut command, base) = medic("killed", &[], script);
    let mut medic = command.stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    wait_for(base.join("ready"));
    medic.kill().unwrap();
    medic.wait().unwrap();
    wait_for(base.join("finished"));
}

#[test]
fn warns_about_a_silent_job_once_and_leaves_it_running() {
    let (mut command, base) = medic("stall", &["--stall-after", "1"], "echo hi; sleep 3; echo bye");
    let output = command.output().unwrap();
    assert_eq!(output.stdout, b"hi\nbye\n");
    let stalls = case(&base)["stalls"].as_array().unwrap().clone();
    assert_eq!(stalls.len(), 1);
    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn reports_a_program_that_does_not_exist() {
    let output = Command::new(env!("CARGO_BIN_EXE_train-medic"))
        .args(["run", "--dir", concat!(env!("CARGO_TARGET_TMPDIR"), "/none"), "/no/such/program"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("/no/such/program"));
}

#[test]
fn redirected_output_stays_plain() {
    let (mut command, _) = medic("plain", &[], "echo 'ValueError: x' >&2; exit 1");
    let output = command.output().unwrap();
    let text = String::from_utf8(output.stderr).unwrap();
    assert!(text.contains("[train-medic] exit code 1 after"), "{text}");
    assert!(!text.contains(['\x1b', '│']), "{text}");
}

#[test]
fn styled_messages_start_on_a_new_line_and_leave_stdout_alone() {
    let (mut command, _) = medic("styled", &["--color", "always"], "echo out; printf 50%% >&2; exit 1");
    let output = command.output().unwrap();
    let text = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.stdout, b"out\n");
    assert!(text.contains("50%\x1b[0m\n"), "{text}");
    assert!(text.contains("✚ train-medic") && text.contains("╰"), "{text}");
}
