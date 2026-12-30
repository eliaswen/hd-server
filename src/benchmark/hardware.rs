//! The CPU and memory a benchmark ran on, without anything that names the
//! machine or its user.
use std::fmt;

use serde::Serialize;

#[derive(Clone, Debug, Default, Serialize)]
pub struct Hardware {
    pub os: &'static str,
    pub arch: &'static str,
    /// Model name, where `/proc/cpuinfo` has one.
    pub cpu: Option<String>,
    /// Threads this process may use.
    pub threads: Option<usize>,
    pub memory_kib: Option<u64>,
}

impl Hardware {
    pub(super) fn detect() -> Self {
        let read = |path: &str| std::fs::read_to_string(path).unwrap_or_default();
        Self {
            os: std::env::consts::OS,
            arch: std::env::consts::ARCH,
            cpu: cpu_model(&read("/proc/cpuinfo")),
            threads: std::thread::available_parallelism().ok().map(usize::from),
            memory_kib: memory_kib(&read("/proc/meminfo")),
        }
    }
}

fn cpu_model(cpuinfo: &str) -> Option<String> {
    cpuinfo.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        (key.trim() == "model name").then(|| value.trim().to_owned())
    })
}

fn memory_kib(meminfo: &str) -> Option<u64> {
    let value = meminfo.lines().find_map(|line| line.strip_prefix("MemTotal:"))?;
    value.trim().trim_end_matches("kB").trim().parse().ok()
}

impl fmt::Display for Hardware {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.cpu.as_deref().unwrap_or("unknown CPU"))?;
        if let Some(threads) = self.threads {
            write!(f, ", {threads} threads")?;
        }
        if let Some(kib) = self.memory_kib {
            write!(f, ", {:.1} GiB RAM", kib as f64 / (1024.0 * 1024.0))?;
        }
        write!(f, ", {} {}", self.os, self.arch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_and_memory_are_read_from_proc() {
        assert_eq!(cpu_model("processor\t: 0\nmodel name\t: Some CPU @ 2.0GHz\n").as_deref(), Some("Some CPU @ 2.0GHz"));
        assert_eq!(cpu_model("processor\t: 0\n"), None);
        assert_eq!(memory_kib("MemTotal:       16384000 kB\nMemFree: 1 kB\n"), Some(16_384_000));
    }
}
