//! The human-readable report.

use crate::analyze::{Diagnosis, Finding, Status, Stream};
use crate::rules::Layer;
use crate::style::{Style, Tone};
use std::fmt::Write;

/// What to tell the user, before any layout.
pub struct Report {
    pub tone: Tone,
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
        let tone = match d.status {
            Status::Healthy => Tone::Good,
            Status::Confirmed | Status::Unknown => Tone::Bad,
            Status::Likely | Status::SymptomsOnly | Status::Stopped => Tone::Warning,
        };
        let mut rows = Vec::new();
        if let Some(f) = &d.primary {
            rows.push(("Evidence", evidence(f)));
            rows.push(("Layer", layer(f.layer).to_string()));
        }
        if matches!(d.status, Status::Healthy | Status::Stopped) {
            return Report { tone, headline, rows };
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
        Report { tone, headline, rows }
    }

    /// Simple text, for log files and pipes.
    pub fn plain(&self) -> String {
        let mut out = format!("{}\n", self.headline);
        for (label, text) in &self.rows {
            let _ = writeln!(out, "  {:<9} {text}", format!("{label}:"));
        }
        out
    }

    /// A framed report, for terminals. The right side stays open so that long
    /// paths are never cut and can be copied.
    pub fn card(&self, style: Style, width: usize, summary: &str) -> String {
        let width = width.clamp(40, 100);
        let edge = |text: &str| style.paint("36", text);
        let bar = edge("│");
        // The badge is 15 columns wide, plus the corner and three spaces or lines.
        let mut out = format!("{} {} {}\n{bar}\n", edge("╭─"), style.badge(), edge(&"─".repeat(width - 19)));

        for (i, line) in wrap(&self.headline, width - 5).iter().enumerate() {
            let line = if i == 0 { style.tone(self.tone, line) } else { style.paint("1", &format!("  {line}")) };
            let _ = writeln!(out, "{bar}  {line}");
        }
        if !summary.is_empty() {
            let _ = writeln!(out, "{bar}    {}", style.paint("2", summary));
        }
        let _ = writeln!(out, "{bar}");

        for (label, text) in &self.rows {
            let (label_codes, text_codes) = match *label {
                "Try" => ("1;32", "1"),
                "Not seen" | "Saved in" | "Layer" => ("2", "2"),
                _ => ("1;36", ""),
            };
            for (i, line) in wrap(text, width - 13).iter().enumerate() {
                let label = format!("{:<9}", if i == 0 { label } else { "" });
                let line = if text_codes.is_empty() { line.clone() } else { style.paint(text_codes, line) };
                let _ = writeln!(out, "{bar}  {} {line}", style.paint(label_codes, &label));
            }
        }
        let _ = writeln!(out, "{bar}\n{}", edge(&format!("╰{}", "─".repeat(width - 1))));
        out
    }
}

/// Breaks text at spaces. A longer word, such as a path, stays whole.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = vec![String::new()];
    for word in printable(text).split_whitespace() {
        let line = lines.last_mut().unwrap();
        if line.is_empty() {
            line.push_str(word);
        } else if line.chars().count() + 1 + word.chars().count() <= width {
            line.push(' ');
            line.push_str(word);
        } else {
            lines.push(word.to_string());
        }
    }
    lines
}

/// Drops colour codes and control characters that came from the job's log.
fn printable(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if chars.clone().next() == Some('[') {
                chars.next();
                let _ = chars.by_ref().find(|c| ('@'..='~').contains(c));
            }
        } else if c.is_control() {
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    out
}

/// A length of time that is easy to read, from seconds to days.
pub fn duration(ms: u64) -> String {
    let seconds = ms / 1000;
    match seconds {
        0..=59 => format!("{:.1}s", ms as f64 / 1000.0),
        60..=3599 => format!("{}m {}s", seconds / 60, seconds % 60),
        _ => format!("{}h {}m", seconds / 3600, seconds % 3600 / 60),
    }
}

pub fn memory(bytes: u64) -> String {
    let mb = bytes as f64 / 1e6;
    if mb >= 1000.0 {
        format!("{:.1} GB", mb / 1000.0)
    } else {
        format!("{mb:.0} MB")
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

    fn report(text: &str) -> Report {
        Report { tone: Tone::Bad, headline: "It broke.".into(), rows: vec![("Try", text.into())] }
    }

    #[test]
    fn card_fits_the_terminal() {
        let style = Style { fancy: true, color: false };
        let card = report(&"word ".repeat(60)).card(style, 60, "exit code 1");
        assert!(card.lines().all(|line| line.chars().count() <= 60), "{card}");
        assert!(!card.contains('\x1b'));
    }

    #[test]
    fn card_keeps_long_paths_whole() {
        let path = "/a/long/path".repeat(20);
        let style = Style { fancy: true, color: true };
        assert!(report(&path).card(style, 60, "").contains(&path));
    }

    #[test]
    fn card_drops_codes_from_the_log() {
        assert_eq!(wrap("a \x1b[31mred\x1b[0m b\r\x07c", 80), ["a red b c"]);
    }

    #[test]
    fn durations_are_easy_to_read() {
        assert_eq!(duration(2100), "2.1s");
        assert_eq!(duration(125_000), "2m 5s");
        assert_eq!(duration(3 * 3_600_000 + 60_000), "3h 1m");
    }

    #[test]
    fn numbers_stay_short() {
        assert_eq!(number(0.52), "0.5200");
        assert_eq!(number(3.231e37), "3.23e37");
        assert_eq!(number(-2e-7), "-2.00e-7");
    }
}
