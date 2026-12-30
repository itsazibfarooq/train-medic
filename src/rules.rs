//! Failure signatures: data in `rules/builtin.toml`, matching here.

use regex::{Regex, RegexSet};
use serde::{Deserialize, Serialize};

/// How much a matching line says about the root cause. Ordered weakest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Evidence {
    Symptom,
    Likely,
    Cause,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Layer {
    Application,
    Communication,
    Hardware,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub id: String,
    pub layer: Layer,
    pub evidence: Evidence,
    #[serde(default)]
    pub class: Option<String>,
    pub pattern: String,
    pub meaning: String,
    pub advice: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RuleFile {
    rule: Vec<Rule>,
}

pub struct Rules {
    pub rules: Vec<Rule>,
    set: RegexSet,
}

impl Rules {
    pub fn builtin() -> Rules {
        Rules::parse(include_str!("../rules/builtin.toml")).expect("built-in rules are valid")
    }

    /// Rejects the whole file if any rule is bad: a silently skipped rule
    /// would look like a failure that never happens.
    pub fn parse(text: &str) -> Result<Rules, String> {
        let rules = toml::from_str::<RuleFile>(text).map_err(|e| e.to_string())?.rule;
        let mut ids = std::collections::HashSet::new();
        for rule in &rules {
            if !ids.insert(&rule.id) {
                return Err(format!("duplicate rule id {}", rule.id));
            }
            Regex::new(&rule.pattern).map_err(|e| format!("rule {}: {e}", rule.id))?;
        }
        let set = RegexSet::new(rules.iter().map(|r| &r.pattern)).map_err(|e| e.to_string())?;
        Ok(Rules { rules, set })
    }

    /// Indexes of the rules that match a line.
    pub fn matches(&self, line: &str) -> impl Iterator<Item = usize> {
        self.set.matches(line).into_iter()
    }

    pub fn classes(&self) -> Vec<&str> {
        let mut classes: Vec<&str> = self.rules.iter().filter_map(|r| r.class.as_deref()).collect();
        classes.sort_unstable();
        classes.dedup();
        classes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(line: &str) -> Vec<String> {
        let rules = Rules::builtin();
        rules.matches(line).map(|i| rules.rules[i].id.clone()).collect()
    }

    #[test]
    fn matches_real_messages() {
        for (line, id) in [
            ("NVRM: Xid (PCI:0000:3b:00): 79, pid=1, GPU has fallen off the bus.", "gpu.xid"),
            ("torch.OutOfMemoryError: CUDA out of memory. Tried to allocate 2.00 GiB", "gpu.oom"),
            ("RuntimeError: CUDA error: device-side assert triggered", "gpu.device_assert"),
            ("RuntimeError: DataLoader worker (pid 4242) is killed by signal: Killed.", "data.worker_died"),
            ("step 10 loss=nan lr=0.1", "train.nonfinite_loss"),
            ("{'loss': nan, 'epoch': 1}", "train.nonfinite_loss"),
            ("OSError: [Errno 28] No space left on device", "storage.disk_full"),
        ] {
            assert_eq!(ids(line), [id], "{line}");
        }
    }

    #[test]
    fn ignores_harmless_lines() {
        for line in [
            "step 10 loss=0.52 info: saving",
            "loss: 1.2 inference time 3ms",
            "using nan_to_num on the loss",
            "peak memory 12.1 GiB, no OOM so far",
            "epoch 3 done in 79s",
        ] {
            assert!(ids(line).is_empty(), "{line} matched {:?}", ids(line));
        }
    }

    #[test]
    fn rejects_bad_files() {
        let rule = |id: &str, pattern: &str| {
            format!("[[rule]]\nid='{id}'\nlayer='hardware'\nevidence='cause'\npattern='{pattern}'\nmeaning=''\nadvice=''\n")
        };
        assert!(Rules::parse(&rule("a", "(")).is_err());
        assert!(Rules::parse(&(rule("a", "x") + &rule("a", "y"))).is_err());
        assert!(Rules::parse(&(rule("a", "x") + "evidnce='typo'\n")).is_err());
        assert!(Rules::parse(&rule("a", "x")).is_ok());
    }
}
