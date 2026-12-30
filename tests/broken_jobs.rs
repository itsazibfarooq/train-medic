//! Runs each job in examples/broken for real and checks the diagnosis.
//! The expected answers live here, not in the scripts, so nothing in a job's
//! own source can leak into its diagnosis.
//!
//! These tests need python3 with PyTorch, and are ignored by default:
//!     cargo test -- --ignored

use serde_json::Value;
use std::path::PathBuf;
use std::process::{Command, Output};

fn medic(name: &str, command: &[&str]) -> (Output, Value) {
    let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&base);
    let output = Command::new(env!("CARGO_BIN_EXE_train-medic"))
        .args(["run", "--dir"])
        .arg(&base)
        .arg("--")
        .args(command)
        .env("OMP_NUM_THREADS", "1")
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/examples/broken"))
        .output()
        .unwrap();
    let run = std::fs::read_dir(base.join("runs")).unwrap().next().unwrap().unwrap().path();
    let case = std::fs::read_to_string(run.join("case.json")).unwrap();
    (output, serde_json::from_str(&case).unwrap())
}

fn check(command: &[&str], code: i32, status: &str, rule: Option<&str>) -> Value {
    let name = command.last().unwrap();
    let (output, case) = medic(name, command);
    let context = format!("{name}: {}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(output.status.code(), Some(code), "{context}");
    assert_eq!(case["diagnosis"]["status"], status, "{context}");
    assert_eq!(case["diagnosis"]["primary"]["rule"].as_str(), rule, "{context}");
    case
}

fn python(script: &str, code: i32, status: &str, rule: Option<&str>) -> Value {
    check(&["python3", script], code, status, rule)
}

const TORCHRUN: [&str; 4] = ["torchrun", "--standalone", "--nproc-per-node", "2"];

#[test]
#[ignore = "needs PyTorch"]
fn healthy() {
    let case = python("healthy.py", 0, "healthy", None);
    assert!(case["peak_rss_bytes"].as_u64().unwrap() > 10_000_000);
}

#[test]
#[ignore = "needs PyTorch"]
fn shape_mismatch() {
    let case = python("shape_mismatch.py", 1, "confirmed", Some("code.shape_mismatch"));
    let frame = &case["diagnosis"]["tracebacks"][0]["user_frame"];
    assert!(frame["file"].as_str().unwrap().ends_with("shape_mismatch.py"));
    assert_eq!(frame["line"], 5);
}

#[test]
#[ignore = "needs PyTorch"]
fn dtype_mismatch() {
    python("dtype_mismatch.py", 1, "confirmed", Some("code.dtype_mismatch"));
}

#[test]
#[ignore = "needs PyTorch"]
fn loss_becomes_nan() {
    // The job exits with 0, so only the loss shows that it failed.
    python("loss_becomes_nan.py", 0, "likely", Some("train.nonfinite_loss"));
}

#[test]
#[ignore = "needs PyTorch"]
fn missing_file() {
    python("missing_file.py", 1, "confirmed", Some("data.missing_file"));
}

#[test]
#[ignore = "needs PyTorch"]
fn checkpoint_mismatch() {
    python("checkpoint_mismatch.py", 1, "confirmed", Some("checkpoint.mismatch"));
}

#[test]
#[ignore = "needs PyTorch"]
fn worker_killed() {
    python("worker_killed.py", 1, "likely", Some("data.worker_died"));
}

#[test]
#[ignore = "needs PyTorch"]
fn one_rank_crashes() {
    let command = [&TORCHRUN[..], &["one_rank_crashes.py"]].concat();
    check(&command, 1, "confirmed", Some("code.shape_mismatch"));
}

#[test]
#[ignore = "needs PyTorch"]
fn skipped_collective() {
    let command = [&TORCHRUN[..], &["skipped_collective.py"]].concat();
    check(&command, 1, "symptoms_only", None);
}
