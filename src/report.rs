//! The human-readable report.

use crate::analyze::{Diagnosis, Finding, Status, Stream};
use crate::rules::Layer;
use std::fmt::Write;

/// What to tell the user, before any layout.
pub struct Report {
    pub headline: String,
    pub rows: Vec<(&'static str, String)>,
}

impl Report {
    pub fn new(d: &Diagnosis) -> Report {
        let headline = match (d.status, &d.primary) {
            (Status::Confirmed, Some(f)) => format!("Cause: {}", f.meaning),
            (Status::Likely, Some(f)) => format!("Likely cause: {}", f.meaning),
            (Status::SymptomsOnly, _) => {
                "The cause is not in this log. Only after-effects were found:".to_string()
            }
            (Status::Unknown, _) => "The job failed, and no known failure pattern matched.".to_string(),
            (Status::Stopped, _) => "The job was stopped from outside.".to_string(),
            _ => "No problems found.".to_string(),
        };
        let mut rows = Vec::new();
        if let Some(f) = &d.primary {
            rows.push(("Evidence", evidence(f)));
            rows.push(("Layer", layer(f.layer).to_string()));
        }
        if matches!(d.status, Status::Healthy | Status::Stopped) {
            return Report { headline, rows };
        }
        // The first traceback is the closest to the cause.
        if let Some(t) = d.tracebacks.first() {
            rows.push(("Error", format!("{}{}", rank(t.rank), t.error)));
            if let Some(frame) = &t.user_frame {
                rows.push(("Where", format!("{}:{} in {}", frame.file, frame.line, frame.function)));
            }
        }
        let numeric = d.primary.as_ref().is_some_and(|f| f.rule == "train.nonfinite_loss");
        if numeric && !d.last_losses.is_empty() {
            let losses: Vec<String> = d.last_losses.iter().map(|l| number(*l)).collect();
            rows.push(("Before", format!("loss {}", losses.join(", "))));
        }
        if let Some(f) = &d.primary {
            rows.push(("Try", f.advice.clone()));
        }
        for f in &d.others {
            rows.push(("Also", f.meaning.clone()));
            if d.primary.is_none() {
                rows.push(("Evidence", evidence(f)));
                rows.push(("Try", f.advice.clone()));
            }
        }
        if !d.ruled_out.is_empty() {
            rows.push(("Not seen", d.ruled_out.join(", ")));
        }
        Report { headline, rows }
    }

    /// Simple text, for log files and pipes.
    pub fn plain(&self) -> String {
        let mut out = format!("{}\n", self.headline);
        for (label, text) in &self.rows {
            let _ = writeln!(out, "  {:<9} {text}", format!("{label}:"));
        }
        out
    }
}

fn evidence(f: &Finding) -> String {
    let place = match f.stream {
        Stream::Stdout => format!("stdout line {}", f.line_number),
        Stream::Stderr => format!("stderr line {}", f.line_number),
        Stream::Log => format!("line {}", f.line_number),
        Stream::System => "system".to_string(),
    };
    let times = if f.count > 1 { format!(", seen {} times", f.count) } else { String::new() };
    format!("{}{} ({place}{times})", rank(f.rank), f.line.trim())
}

fn number(value: f64) -> String {
    if value != 0.0 && !(1e-3..1e5).contains(&value.abs()) {
        format!("{value:.2e}")
    } else {
        format!("{value:.4}")
    }
}

fn rank(rank: Option<u32>) -> String {
    rank.map(|r| format!("rank {r}: ")).unwrap_or_default()
}

fn layer(layer: Layer) -> &'static str {
    match layer {
        Layer::Application => "application",
        Layer::Communication => "communication",
        Layer::Hardware => "hardware or system",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_stay_short() {
        assert_eq!(number(0.52), "0.5200");
        assert_eq!(number(3.231e37), "3.23e37");
        assert_eq!(number(-2e-7), "-2.00e-7");
    }
}
