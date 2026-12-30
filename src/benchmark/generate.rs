//! Scenarios from the plaintext transcripts (`-plain.jsonl`) a dump
//! directory holds: every own-home delivery starts a farm scenario, every
//! Greg visit, fishing-area or town entry starts another, and the client
//! turns that follow until the next area change belong to it.
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde_json::Value;

use crate::protocol::{Message, messages::{AiHomeData, OwnHomeData}};

use super::{Area, Benchmark, GREG_HOME, OWN_FISHING, OWN_HOME, OWN_TOWN, VERSION};

const TURN: u16 = 11292;
const POST_LOGIN_READY: u16 = 10366;
const VISIT_PLAYER: u16 = 18485;
const GREG_SHOP: u16 = 13198;
const OWN_FISHING_REQUEST: u16 = 17534;
const OTHER_FISHING: u16 = 16986;
const OWN_TOWN_REQUEST: u16 = 19214;
const OTHER_TOWN: u16 = 14581;
const GREG_TOWN: u16 = 11833;

struct Segment {
    area: Area,
    home: String,
    entry: Option<String>,
    turns: Vec<String>,
}

/// The client mode a message announces (see the session's `announced_mode`)
/// as `(mode, why turns there are only logged)`, for the modes that matter.
fn replayed_mode(kind: u16) -> Option<(Option<u8>, &'static str)> {
    match kind {
        POST_LOGIN_READY => Some((Some(1), "")),
        GREG_SHOP => Some((Some(3), "")),
        OWN_FISHING_REQUEST => Some((Some(4), "")),
        OWN_TOWN_REQUEST => Some((Some(6), "")),
        VISIT_PLAYER => Some((None, "while visiting a player's farm")),
        OTHER_FISHING => Some((None, "in another player's fishing area")),
        OTHER_TOWN => Some((None, "in another player's town")),
        GREG_TOWN => Some((None, "in Greg's town")),
        _ => None,
    }
}

fn area(mode: Option<u8>) -> Option<Area> {
    match mode {
        Some(1) => Some(Area::Farm),
        Some(3) => Some(Area::Greg),
        Some(4) => Some(Area::Lake),
        Some(6) => Some(Area::Town),
        _ => None,
    }
}

/// What farm and neighborhood names are replaced with, so a benchmark file
/// does not carry them.
const NAME: &str = "test";

fn generic(home: &mut OwnHomeData) {
    if let Some(name) = &mut home.farm_name { *name = NAME.into(); }
    if let Some(neighborhood) = &mut home.neighborhood { neighborhood.name = NAME.into(); }
}

/// A home or area entry message body with its names made generic.
pub(super) fn anonymize(body: &str, greg: bool) -> Result<String> {
    let bytes = super::unhex(body, "message to anonymize")?;
    let bytes = if greg {
        let mut message = AiHomeData::from_bytes(&bytes)?;
        generic(&mut message.home);
        message.to_bytes()
    } else {
        let mut message = OwnHomeData::from_bytes(&bytes)?;
        generic(&mut message);
        message.to_bytes()
    };
    Ok(crate::net::connection::hex(&bytes))
}

fn finish(open: &mut Option<Segment>, scenarios: &mut Vec<super::Scenario>) {
    if let Some(segment) = open.take()
        && !segment.turns.is_empty()
    {
        scenarios.push(super::Scenario {
            name: String::new(),
            area: segment.area,
            home: segment.home,
            entry: segment.entry,
            turns: segment.turns,
        });
    }
}

pub(crate) fn collect(dir: &Path) -> Result<(Benchmark, String)> {
    ensure!(dir.is_dir(), "dump directory {} does not exist", dir.display());
    let mut files: Vec<PathBuf> = fs::read_dir(dir)
        .with_context(|| format!("reading dump directory {}", dir.display()))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.to_str().is_some_and(|name| name.ends_with("-plain.jsonl")))
        .collect();
    // Capture names start with the connection time, so this is chronological.
    files.sort();
    let mut scenarios = Vec::new();
    let mut skipped: BTreeMap<String, usize> = BTreeMap::new();
    for file in &files {
        let text = fs::read_to_string(file).with_context(|| format!("reading {}", file.display()))?;
        let mut mode: Option<u8> = None;
        let mut unreplayed = "before any area was entered";
        let mut farm_home: Option<String> = None;
        let mut open: Option<Segment> = None;
        let start = |area: Area, farm_home: &Option<String>, entry: Option<String>| -> Option<Segment> {
            farm_home.clone().map(|home| Segment { area, home, entry, turns: Vec::new() })
        };
        for line in text.lines() {
            let Ok(row) = serde_json::from_str::<Value>(line) else { continue };
            let Some(kind) = row["type"].as_u64().map(|kind| kind as u16) else { continue };
            let body = || row["body"].as_str().unwrap_or_default().to_owned();
            match row["dir"].as_str() {
                Some("s2c") => match kind {
                    OWN_HOME => {
                        finish(&mut open, &mut scenarios);
                        farm_home = Some(body());
                    }
                    GREG_HOME | OWN_FISHING | OWN_TOWN => {
                        let want = match kind {
                            GREG_HOME => (3, Area::Greg),
                            OWN_FISHING => (4, Area::Lake),
                            _ => (6, Area::Town),
                        };
                        if mode != Some(want.0) {
                            continue;
                        }
                        finish(&mut open, &mut scenarios);
                        open = start(want.1, &farm_home, Some(body()));
                    }
                    _ => {}
                },
                Some("c2s") => match kind {
                    TURN => {
                        let Some(want) = area(mode) else {
                            *skipped.entry(format!("turn {unreplayed}")).or_insert(0) += 1;
                            continue;
                        };
                        if open.as_ref().map(|segment| segment.area) != Some(want) {
                            finish(&mut open, &mut scenarios);
                            open = start(want, &farm_home, None);
                        }
                        let Some(segment) = open.as_mut() else {
                            *skipped.entry(format!("{:?} turn before the farm was delivered", want)).or_insert(0) += 1;
                            continue;
                        };
                        segment.turns.push(body());
                    }
                    _ => {
                        if let Some((announced, why)) = replayed_mode(kind) {
                            mode = announced;
                            unreplayed = why;
                            finish(&mut open, &mut scenarios);
                        }
                    }
                },
                _ => {}
            }
        }
        finish(&mut open, &mut scenarios);
    }
    // The same turn list captured twice (a reconnected client) adds nothing.
    let mut seen = BTreeSet::new();
    let before = scenarios.len();
    scenarios.retain(|scenario| seen.insert((scenario.area, scenario.home.clone(), scenario.entry.clone(), scenario.turns.clone())));
    let duplicates = before - scenarios.len();
    let mut extra = Vec::new();
    for (reason, count) in &skipped {
        extra.push(format!("{count} {reason}"));
    }
    if duplicates > 0 {
        extra.push(format!("{duplicates} duplicate scenarios"));
    }
    for (index, scenario) in scenarios.iter_mut().enumerate() {
        scenario.name = format!("{} #{}", scenario.area.name(), index + 1);
        scenario.home = anonymize(&scenario.home, false)?;
        if let Some(entry) = &mut scenario.entry {
            *entry = anonymize(entry, scenario.area == Area::Greg)?;
        }
    }
    let mut summary = format!("{} captures", files.len());
    if !extra.is_empty() {
        summary.push_str(&format!("; skipped {}", extra.join(", ")));
    }
    Ok((Benchmark { version: VERSION, scenarios }, summary))
}
