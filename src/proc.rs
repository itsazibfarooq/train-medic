//! Memory and CPU use of a process tree, read from /proc (Linux only).

use std::fs;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Usage {
    pub rss_bytes: u64,
    pub cpu_seconds: f64,
    pub processes: u32,
}

pub fn tree_usage(root: u32) -> Option<Usage> {
    let mut total = Usage::default();
    let mut queue = vec![root];
    while let Some(pid) = queue.pop() {
        // Processes can exit while we look at them; skip those.
        let Some((cpu_seconds, rss_bytes)) = process_usage(pid) else { continue };
        total.cpu_seconds += cpu_seconds;
        total.rss_bytes += rss_bytes;
        total.processes += 1;
        queue.extend(children(pid));
    }
    (total.processes > 0).then_some(total)
}

fn children(pid: u32) -> Vec<u32> {
    let Ok(tasks) = fs::read_dir(format!("/proc/{pid}/task")) else { return Vec::new() };
    tasks
        .flatten()
        .filter_map(|task| fs::read_to_string(task.path().join("children")).ok())
        .flat_map(|list| list.split_whitespace().filter_map(|p| p.parse().ok()).collect::<Vec<_>>())
        .collect()
}

fn process_usage(pid: u32) -> Option<(f64, u64)> {
    parse_stat(&fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
}

fn parse_stat(stat: &str) -> Option<(f64, u64)> {
    // The command name may hold spaces and brackets, so read after the last one.
    let fields: Vec<&str> = stat[stat.rfind(')')? + 1..].split_whitespace().collect();
    let ticks = fields.get(11)?.parse::<u64>().ok()? + fields.get(12)?.parse::<u64>().ok()?;
    let pages = fields.get(21)?.parse::<u64>().ok()?;
    // SAFETY: sysconf only reads system constants.
    let (hz, page) = unsafe { (libc::sysconf(libc::_SC_CLK_TCK), libc::sysconf(libc::_SC_PAGESIZE)) };
    Some((ticks as f64 / hz as f64, pages * page as u64))
}

/// How many processes the kernel has OOM-killed in this process's cgroup (v2).
pub fn oom_kills() -> Option<u64> {
    let cgroup = fs::read_to_string("/proc/self/cgroup").ok()?;
    let path = cgroup.lines().find_map(|l| l.strip_prefix("0::"))?;
    let events = fs::read_to_string(format!("/sys/fs/cgroup{path}/memory.events")).ok()?;
    events.lines().find_map(|l| l.strip_prefix("oom_kill "))?.trim().parse().ok()
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn reads_this_process() {
        let usage = tree_usage(std::process::id()).unwrap();
        assert!(usage.rss_bytes > 100_000);
        assert!(usage.processes >= 1);
    }

    #[test]
    fn command_names_with_brackets() {
        let stat = "7 (a) b) S 1 2 3 4 5 6 7 8 9 10 100 200 0 0 20 0 1 0 5 999 3 x";
        let (cpu, rss) = parse_stat(stat).unwrap();
        assert!(cpu > 0.0);
        assert!(rss >= 3 * 4096);
    }
}
