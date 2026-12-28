//! The machine the server runs on.
use serde_json::{Value, json};

pub(super) fn describe() -> Value {
    let read = |path: &str| std::fs::read_to_string(path).ok();
    json!({
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "distribution": read("/etc/os-release").and_then(|text| field(&text, "PRETTY_NAME=")),
        "kernel": read("/proc/sys/kernel/osrelease").map(|text| text.trim().to_owned()),
        "cpus": std::thread::available_parallelism().ok().map(usize::from),
        "memory_kib": read("/proc/meminfo").and_then(|text| field(&text, "MemTotal:"))
            .and_then(|value| value.trim_end_matches("kB").trim().parse::<u64>().ok()),
        "container": std::path::Path::new("/.dockerenv").exists()
            || std::path::Path::new("/run/.containerenv").exists(),
        "debug_build": cfg!(debug_assertions),
    })
}

fn field(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|line| line.strip_prefix(key)).map(|value| value.trim().trim_matches('"').to_owned())
}
