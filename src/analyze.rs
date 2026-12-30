//! Turns log lines into findings, and findings into a diagnosis.
//! Memory use does not grow with the length of the log.

use crate::rules::{Evidence, Layer, Rules};
use regex::Regex;
use serde::Serialize;
use std::collections::{BTreeMap, VecDeque};

const MAX_LINE: usize = 4096;
const MAX_TRACEBACKS: usize = 16;
const LOSSES_KEPT: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Stream {
    Stdout,
    Stderr,
    Log,
    /// Not a log line: something Train Medic observed about the process.
    System,
}

/// The first line that matched a rule, and how often the rule matched.
#[derive(Clone, Debug, Serialize)]
pub struct Finding {
    pub rule: String,
    pub layer: Layer,
    pub evidence: Evidence,
    pub meaning: String,
    pub advice: String,
    pub stream: Stream,
    pub line_number: u64,
    pub line: String,
    pub rank: Option<u32>,
    pub at_ms: u64,
    pub count: u64,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Traceback {
    pub error: String,
    /// Innermost frame outside installed packages: usually the user's own line.
    pub user_frame: Option<Frame>,
    pub rank: Option<u32>,
    pub at_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Frame {
    pub file: String,
    pub line: u32,
    pub function: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Nothing went wrong.
    Healthy,
    /// The user or scheduler stopped the job.
    Stopped,
    /// A log line or the system names the cause.
    Confirmed,
    /// Evidence points at a cause, but does not settle it.
    Likely,
    /// Only after-effects were seen. The cause is somewhere else.
    SymptomsOnly,
    /// The job failed in a way no rule covers.
    Unknown,
}

#[derive(Debug, Serialize)]
pub struct Diagnosis {
    pub status: Status,
    pub primary: Option<Finding>,
    pub others: Vec<Finding>,
    pub tracebacks: Vec<Traceback>,
    pub ruled_out: Vec<String>,
    pub last_losses: Vec<f64>,
}

/// How the job ended, as far as it is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Success,
    Failure,
    Stopped,
}

#[derive(Default)]
struct StreamState {
    line_number: u64,
    /// Tracebacks being read, by rank: ranks interleave in one stream.
    open: BTreeMap<Option<u32>, OpenTraceback>,
}

struct OpenTraceback {
    user_frame: Option<Frame>,
    any_frame: Option<Frame>,
}

pub struct Analyzer {
    rules: Rules,
    findings: BTreeMap<usize, Finding>,
    system: Vec<Finding>,
    tracebacks: Vec<Traceback>,
    losses: VecDeque<f64>,
    streams: [StreamState; 3],
    rank_prefix: Regex,
    frame: Regex,
    loss: Regex,
}

impl Analyzer {
    pub fn new(rules: Rules) -> Analyzer {
        Analyzer {
            rules,
            findings: BTreeMap::new(),
            system: Vec::new(),
            tracebacks: Vec::new(),
            losses: VecDeque::new(),
            streams: Default::default(),
            rank_prefix: Regex::new(r"^\[rank(\d+)\]:\s?").unwrap(),
            frame: Regex::new(r#"^\s*File "([^"]+)", line (\d+), in (.+)$"#).unwrap(),
            loss: Regex::new(r#"(?i)loss["']?\s*[:=]?\s*([-+]?\d+\.?\d*(?:e[-+]?\d+)?)"#).unwrap(),
        }
    }

    /// Reads one line. Returns a finding the first time its rule matches.
    pub fn line(&mut self, stream: Stream, raw: &str, at_ms: u64) -> Option<&Finding> {
        let state = &mut self.streams[match stream {
            Stream::Stdout => 0,
            Stream::Stderr => 1,
            Stream::Log | Stream::System => 2,
        }];
        state.line_number += 1;
        let line_number = state.line_number;

        let mut line = truncate(raw.trim_end(), MAX_LINE);
        let mut rank = None;
        if line.starts_with("[rank") {
            if let Some(found) = self.rank_prefix.captures(line) {
                rank = found[1].parse().ok();
                line = &line[found[0].len()..];
            }
        }

        if line.contains("Traceback (most recent call last):") {
            state.open.insert(rank, OpenTraceback { user_frame: None, any_frame: None });
        } else if let Some(open) = state.open.get_mut(&rank) {
            if let Some(found) = self.frame.captures(line) {
                let frame = Frame {
                    file: found[1].to_string(),
                    line: found[2].parse().unwrap_or(0),
                    function: found[3].to_string(),
                };
                if is_user_code(&frame.file) {
                    open.user_frame = Some(frame.clone());
                }
                open.any_frame = Some(frame);
            } else if !line.is_empty() && !line.starts_with(char::is_whitespace) {
                let open = state.open.remove(&rank).unwrap();
                if self.tracebacks.len() < MAX_TRACEBACKS {
                    self.tracebacks.push(Traceback {
                        error: line.to_string(),
                        user_frame: open.user_frame.or(open.any_frame),
                        rank,
                        at_ms,
                    });
                }
            }
        }

        // Once the loss is bad, keep the values that led up to it.
        if !self.has("train.nonfinite_loss") {
            if let Some(value) = self.loss.captures(line).and_then(|found| found[1].parse().ok()) {
                if self.losses.len() == LOSSES_KEPT {
                    self.losses.pop_front();
                }
                self.losses.push_back(value);
            }
        }

        let mut first_new = None;
        for index in self.rules.matches(line) {
            if let Some(finding) = self.findings.get_mut(&index) {
                finding.count += 1;
                continue;
            }
            let rule = &self.rules.rules[index];
            let finding = Finding {
                rule: rule.id.clone(),
                layer: rule.layer,
                evidence: rule.evidence,
                meaning: rule.meaning.clone(),
                advice: rule.advice.clone(),
                stream,
                line_number,
                line: line.to_string(),
                rank,
                at_ms,
                count: 1,
            };
            self.findings.insert(index, finding);
            first_new.get_or_insert(index);
        }
        first_new.map(|index| &self.findings[&index])
    }

    /// Adds something observed outside the log, such as a kernel OOM kill.
    pub fn system(&mut self, finding: Finding) {
        self.system.push(finding);
    }

    fn has(&self, id: &str) -> bool {
        self.findings.values().any(|f| f.rule == id)
    }

    pub fn diagnose(self, outcome: Outcome) -> Diagnosis {
        let mut findings: Vec<Finding> = self.findings.into_values().chain(self.system).collect();
        // Strongest evidence first, then earliest: a cause comes before its effects.
        // The id makes the order the same on every run.
        findings.sort_by(|a, b| {
            (b.evidence, a.at_ms, &a.rule).cmp(&(a.evidence, b.at_ms, &b.rule))
        });

        if outcome == Outcome::Success {
            // A handled exception in a job that finished is not a failure.
            findings.retain(|f| f.rule == "train.nonfinite_loss");
        }

        let ruled_out = self
            .rules
            .classes()
            .into_iter()
            .filter(|class| {
                !findings.iter().any(|f| {
                    let rule = self.rules.rules.iter().find(|r| r.id == f.rule);
                    rule.and_then(|r| r.class.as_deref()) == Some(class)
                        || (f.stream == Stream::System && *class == "out of memory")
                })
            })
            .map(str::to_string)
            .collect();

        let status = match (outcome, findings.first().map(|f| f.evidence)) {
            (Outcome::Stopped, _) => Status::Stopped,
            (Outcome::Success, None) => Status::Healthy,
            (Outcome::Failure, None) => Status::Unknown,
            (_, Some(Evidence::Cause)) => Status::Confirmed,
            (_, Some(Evidence::Likely)) => Status::Likely,
            (_, Some(Evidence::Symptom)) => Status::SymptomsOnly,
        };
        let primary = match status {
            Status::Confirmed | Status::Likely => Some(findings.remove(0)),
            _ => None,
        };
        Diagnosis {
            status,
            primary,
            others: findings,
            tracebacks: self.tracebacks,
            ruled_out,
            last_losses: self.losses.into(),
        }
    }
}

fn is_user_code(file: &str) -> bool {
    !file.contains("site-packages")
        && !file.contains("dist-packages")
        && !file.contains("/lib/python")
        && !file.starts_with('<')
}

fn truncate(line: &str, max: usize) -> &str {
    if line.len() <= max {
        return line;
    }
    let mut end = max;
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    &line[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diagnose(log: &str, outcome: Outcome) -> Diagnosis {
        let mut analyzer = Analyzer::new(Rules::builtin());
        for (i, line) in log.lines().enumerate() {
            analyzer.line(Stream::Log, line, i as u64);
        }
        analyzer.diagnose(outcome)
    }

    #[test]
    fn cause_beats_an_earlier_symptom() {
        let d = diagnose(
            "Connection reset by peer\nWatchdog caught collective operation timeout\nNVRM: Xid (PCI:0): 79",
            Outcome::Failure,
        );
        assert_eq!(d.status, Status::Confirmed);
        assert_eq!(d.primary.unwrap().rule, "gpu.xid");
        assert_eq!(d.others.len(), 2);
    }

    #[test]
    fn symptoms_alone_never_name_a_cause() {
        let d = diagnose("Watchdog caught collective operation timeout", Outcome::Failure);
        assert_eq!(d.status, Status::SymptomsOnly);
        assert!(d.primary.is_none());
        assert!(d.ruled_out.contains(&"out of memory".to_string()));
    }

    #[test]
    fn unknown_failure_is_reported_as_unknown() {
        let d = diagnose("starting\nboom", Outcome::Failure);
        assert_eq!(d.status, Status::Unknown);
    }

    #[test]
    fn handled_errors_in_a_finished_job_are_healthy() {
        let d = diagnose("FileNotFoundError: cache miss, rebuilding\ndone", Outcome::Success);
        assert_eq!(d.status, Status::Healthy);
    }

    #[test]
    fn reads_interleaved_rank_tracebacks() {
        let d = diagnose(
            r#"[rank0]: Traceback (most recent call last):
[rank1]: Traceback (most recent call last):
[rank0]:   File "/job/train.py", line 10, in step
[rank1]:   File "/job/train.py", line 20, in step
[rank1]:   File "/x/site-packages/torch/nn.py", line 5, in forward
[rank0]:     loss.backward()
[rank0]: RuntimeError: a
[rank1]: ValueError: b"#,
            Outcome::Failure,
        );
        assert_eq!(d.tracebacks.len(), 2);
        assert_eq!((d.tracebacks[0].rank, d.tracebacks[0].error.as_str()), (Some(0), "RuntimeError: a"));
        assert_eq!(d.tracebacks[1].user_frame.as_ref().unwrap().line, 20);
    }

    #[test]
    fn keeps_the_losses_before_nan() {
        let mut log: String = (0..20).map(|i| format!("step {i} loss={i}.5\n")).collect();
        log += "step 20 loss=nan\nstep 21 loss=0.0\n";
        let d = diagnose(&log, Outcome::Success);
        assert_eq!(d.status, Status::Likely);
        assert_eq!(d.last_losses.last(), Some(&19.5));
        assert_eq!(d.last_losses.len(), LOSSES_KEPT);
    }

    #[test]
    fn long_lines_are_cut_on_a_character_boundary() {
        let line = "é".repeat(MAX_LINE);
        assert!(truncate(&line, MAX_LINE - 1).len() < MAX_LINE);
    }
}
