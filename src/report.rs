//! The human-readable report.

use crate::analyze::{Diagnosis, Finding, Status, Stream};
use crate::rules::Layer;
use std::fmt::Write;

pub fn render(d: &Diagnosis) -> String {
    let mut out = String::new();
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
    let _ = writeln!(out, "{headline}");

    if let Some(f) = &d.primary {
        evidence(&mut out, f);
        let _ = writeln!(out, "  Layer:    {}", layer(f.layer));
    }
    if !matches!(d.status, Status::Healthy | Status::Stopped) {
        // The first traceback is the closest to the cause.
        if let Some(t) = d.tracebacks.first() {
            let _ = writeln!(out, "  Error:    {}{}", rank(t.rank), t.error);
            if let Some(frame) = &t.user_frame {
                let _ = writeln!(out, "  Where:    {}:{} in {}", frame.file, frame.line, frame.function);
            }
        }
        let numeric = d.primary.as_ref().is_some_and(|f| f.rule == "train.nonfinite_loss");
        if numeric && !d.last_losses.is_empty() {
            let losses: Vec<String> = d.last_losses.iter().map(|l| number(*l)).collect();
            let _ = writeln!(out, "  Before:   loss {}", losses.join(", "));
        }
        if let Some(f) = &d.primary {
            let _ = writeln!(out, "  Try:      {}", f.advice);
        }
        for f in &d.others {
            let _ = writeln!(out, "  Also:     {}", f.meaning);
            if d.primary.is_none() {
                evidence(&mut out, f);
                let _ = writeln!(out, "  Try:      {}", f.advice);
            }
        }
        if !d.ruled_out.is_empty() {
            let _ = writeln!(out, "  Not seen: {}", d.ruled_out.join(", "));
        }
    }
    out
}

fn evidence(out: &mut String, f: &Finding) {
    let place = match f.stream {
        Stream::Stdout => format!("stdout line {}", f.line_number),
        Stream::Stderr => format!("stderr line {}", f.line_number),
        Stream::Log => format!("line {}", f.line_number),
        Stream::System => "system".to_string(),
    };
    let times = if f.count > 1 { format!(", seen {} times", f.count) } else { String::new() };
    let _ = writeln!(out, "  Evidence: {}{} ({place}{times})", rank(f.rank), f.line.trim());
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
