//! Turn replay benchmark. A benchmark file holds scenarios captured from
//! plaintext transcripts: the own-home message a player's farm was loaded
//! from, the message that entered another area (Greg's shop, the fishing
//! area, the town), and the client turns that followed. Each scenario is
//! replayed the way a signed-in session applies turns — commands, checksum,
//! validation — and timed. Nothing is sent or saved.
//!
//! `--write-benchmark FILE` collects scenarios from `--dump-dir`;
//! `--benchmark FILE` replays them.
pub(crate) mod generate;
mod hardware;
#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::{self, Write as _},
    path::Path,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha1::Digest as _;

use crate::{
    data,
    game::{commands, home::HomeData},
    protocol::{
        Message,
        messages::{AiHomeData, EndClientTurn, OwnHomeData},
    },
    replay::{ChecksumCheck, NoteKind, Replay, lake, town},
    server::{Options, startup},
};

pub const VERSION: u32 = 1;
const OWN_HOME: u16 = OwnHomeData::TYPE;
const GREG_HOME: u16 = AiHomeData::TYPE;
const OWN_FISHING: u16 = 22852;
const OWN_TOWN: u16 = 26650;

/// Where a scenario's turns were sent, which decides how they are replayed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Area {
    /// The player's own farm.
    #[default]
    Farm,
    /// Greg's shop: his stock, the player's purse.
    Greg,
    /// The player's own fishing area.
    Lake,
    /// The player's own town.
    Town,
}

impl Area {
    pub fn name(self) -> &'static str {
        match self {
            Self::Farm => "farm",
            Self::Greg => "Greg",
            Self::Lake => "lake",
            Self::Town => "town",
        }
    }

    /// The message type that enters the area, if it is not the farm itself.
    fn entry_type(self) -> Option<u16> {
        match self {
            Self::Farm => None,
            Self::Greg => Some(GREG_HOME),
            Self::Lake => Some(OWN_FISHING),
            Self::Town => Some(OWN_TOWN),
        }
    }
}

/// One replay: a home, an optional area entry and the turns that followed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scenario {
    pub name: String,
    pub area: Area,
    /// Hex body of the 26017 own-home message the player's farm was loaded from.
    pub home: String,
    /// Hex body of the message that entered the area (28383, 22852 or 26650):
    /// its avatar, clock and area document apply to the home.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    /// Hex bodies of the 11292 client turns, in arrival order.
    pub turns: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Benchmark {
    pub version: u32,
    pub scenarios: Vec<Scenario>,
}

impl Benchmark {
    /// The benchmark in `path`, with the bytes it was read from.
    pub fn read(path: &Path) -> Result<(Self, Vec<u8>)> {
        let bytes = std::fs::read(path).with_context(|| format!("reading benchmark {}", path.display()))?;
        let benchmark: Self =
            serde_json::from_slice(&bytes).with_context(|| format!("parsing benchmark {}", path.display()))?;
        ensure!(
            benchmark.version == VERSION,
            "benchmark {} has version {}; this server reads version {VERSION}",
            path.display(),
            benchmark.version
        );
        Ok((benchmark, bytes))
    }

    pub fn load(path: &Path) -> Result<Self> {
        Ok(Self::read(path)?.0)
    }

    pub fn save(&self, path: &Path) -> Result<usize> {
        let bytes = serde_json::to_vec(self)?;
        if let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, &bytes).with_context(|| format!("writing benchmark {}", path.display()))?;
        Ok(bytes.len())
    }

    fn turn_count(&self) -> usize {
        self.scenarios.iter().map(|scenario| scenario.turns.len()).sum()
    }
}

/// Greg's farm document, which his shop replays against.
fn greg_farm(options: &Options) -> Result<Option<serde_json::Value>> {
    let path = options.resources_dir.join("home-greg.json");
    if !path.is_file() {
        return Ok(None);
    }
    let value: serde_json::Value = serde_json::from_slice(&std::fs::read(&path)?)
        .with_context(|| format!("parsing Greg home {}", path.display()))?;
    Ok(value.get("c").cloned())
}

fn unhex(text: &str, what: &str) -> Result<Vec<u8>> {
    ensure!(text.len().is_multiple_of(2), "{what}: odd hex length");
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16))
        .collect::<std::result::Result<_, _>>()
        .with_context(|| format!("{what}: invalid hex"))
}

/// The home and replay a scenario starts from.
fn open(scenario: &Scenario, greg_farm: Option<&serde_json::Value>) -> Result<(HomeData, Replay)> {
    let home_message = OwnHomeData::from_bytes(&unhex(&scenario.home, "scenario home")?)
        .context("decoding the scenario's own-home message")?;
    let home = HomeData::from_message(&home_message);
    let account = home_message.account_id;
    match scenario.area {
        Area::Farm => {
            let replay = Replay::with_visitor_policy(&home, false)?.for_account(account);
            Ok((home, replay))
        }
        Area::Greg => {
            let entry = scenario.entry.as_deref().context("Greg scenario without its 28383 entry")?;
            let avatar = AiHomeData::from_bytes(&unhex(entry, "Greg entry")?)
                .context("decoding Greg's 28383 entry")?
                .home;
            let farm = greg_farm.context("Greg scenarios need home-greg.json in the resources")?;
            Ok((home, Replay::for_greg(&avatar, farm.clone())?))
        }
        Area::Lake | Area::Town => {
            let kind = scenario.area.entry_type().context("area without an entry message")?;
            let entry = scenario.entry.as_deref().context("area scenario without its entry")?;
            let message = OwnHomeData::from_bytes(&unhex(entry, "area entry")?)
                .with_context(|| format!("decoding the area's {kind} entry"))?;
            let mut home = home;
            home.clock = message.clock;
            home.avatar_stats = message.avatar_stats.clone();
            let document = match scenario.area {
                Area::Lake => lake::DOCUMENT,
                _ => town::DOCUMENT,
            };
            home.replay_state[document] = message.blobs[2].clone();
            // What the server does to the area before it is delivered.
            match scenario.area {
                Area::Lake => lake::prepare(&mut home, crate::replay::now_ms())?,
                _ => town::prepare(&mut home)?,
            }
            let replay = match scenario.area {
                Area::Lake => Replay::new_lake(&home, &message)?,
                _ => Replay::new_town(&home)?,
            }
            .for_account(account);
            Ok((home, replay))
        }
    }
}

#[derive(Debug, Default)]
struct ScenarioResult {
    name: String,
    area: Area,
    objects: usize,
    turns: usize,
    commands: usize,
    undecodable: usize,
    notes: BTreeMap<&'static str, usize>,
    notes_by_type: BTreeMap<u32, usize>,
    /// Distinct replay notes and how often each occurred.
    messages: BTreeMap<String, usize>,
    checksum_matched: usize,
    checksum_recovered: usize,
    checksum_unsolved: usize,
    checksum_unchecked: usize,
    replay: Duration,
    checksum: Duration,
    validate: Duration,
    setup: Duration,
    turn_micros: Vec<u64>,
    /// Why the scenario could not be opened at all.
    skipped: Option<String>,
    error: Option<String>,
}

impl ScenarioResult {
    fn note_count(&self) -> usize {
        self.notes.values().sum()
    }

    /// The benchmark time the scenario took, or `None` if it could not run.
    fn cost(&self) -> Option<f64> {
        (self.skipped.is_none() && self.error.is_none()).then(|| {
            (self.replay + self.checksum + self.validate + self.setup).as_secs_f64()
        })
    }
}

fn panic_message(panic: Box<dyn std::any::Any + Send>) -> String {
    panic
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| panic.downcast_ref::<&str>().map(|text| text.to_string()))
        .unwrap_or_else(|| "panicked".into())
}

/// Replay one scenario turn by turn, as a session applies them.
fn replay(scenario: &Scenario, greg_farm: Option<&serde_json::Value>) -> ScenarioResult {
    let mut result = ScenarioResult { name: scenario.name.clone(), area: scenario.area, ..Default::default() };
    let started = Instant::now();
    let (mut home, mut replay) = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| open(scenario, greg_farm))) {
        Ok(Ok(opened)) => opened,
        Ok(Err(error)) => {
            result.skipped = Some(format!("{error:#}"));
            return result;
        }
        Err(panic) => {
            result.skipped = Some(panic_message(panic));
            return result;
        }
    };
    result.setup = started.elapsed();
    result.objects = home.c["Objects"].as_array().map_or(0, Vec::len);
    for turn in &scenario.turns {
        result.turns += 1;
        let body = match unhex(turn, "turn") {
            Ok(body) => body,
            Err(error) => {
                result.undecodable += 1;
                *result.messages.entry(format!("{error:#}")).or_insert(0) += 1;
                continue;
            }
        };
        let Some(turn) = EndClientTurn::parse(&body) else {
            result.undecodable += 1;
            continue;
        };
        result.commands += turn.decoded.len();
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let started = Instant::now();
            let notes = match scenario.area {
                Area::Farm | Area::Greg => replay.apply(&mut home, &turn, &body),
                Area::Lake | Area::Town => replay.apply_market_turn(&mut home, &turn, &body),
            };
            let replay_time = started.elapsed();
            let duplicate = notes.iter().any(|note| note.kind == NoteKind::Duplicate);
            for note in &notes {
                *result.notes.entry(note.kind.name()).or_insert(0) += 1;
                if let Some(kind) = note.command_type() {
                    *result.notes_by_type.entry(kind).or_insert(0) += 1;
                }
                *result.messages.entry(note.to_string()).or_insert(0) += 1;
            }
            let started = Instant::now();
            match scenario.area {
                Area::Farm if !duplicate => {
                    let check = replay.check_checksum(&home, turn.a, turn.b);
                    replay.settle_drops(&mut home, matches!(check, Ok(Some(ChecksumCheck::Matched { .. }))))?;
                    match check {
                        Ok(Some(ChecksumCheck::Matched { .. })) => result.checksum_matched += 1,
                        Ok(Some(ChecksumCheck::Recovered { .. })) => result.checksum_recovered += 1,
                        Ok(Some(ChecksumCheck::Unsolved { .. })) => result.checksum_unsolved += 1,
                        Ok(None) | Err(_) => result.checksum_unchecked += 1,
                    }
                }
                Area::Greg if !duplicate => {
                    replay.settle_drops(&mut home, false)?;
                    result.checksum_unchecked += 1;
                }
                Area::Lake if !duplicate => match replay.check_lake_checksum(&home, &turn) {
                    Ok(Some(_)) => result.checksum_matched += 1,
                    Ok(None) => result.checksum_unsolved += 1,
                    Err(_) => result.checksum_unchecked += 1,
                },
                _ => result.checksum_unchecked += 1,
            };
            let checksum_time = started.elapsed();
            let started = Instant::now();
            home.validate()?;
            Ok::<_, anyhow::Error>((replay_time, checksum_time, started.elapsed()))
        }));
        match outcome {
            Ok(Ok((replay_time, checksum_time, validate_time))) => {
                result.replay += replay_time;
                result.checksum += checksum_time;
                result.validate += validate_time;
                result.turn_micros.push((replay_time + checksum_time + validate_time).as_micros() as u64);
            }
            Ok(Err(error)) => {
                result.error = Some(format!("{error:#}"));
                break;
            }
            Err(panic) => {
                result.error = Some(panic_message(panic));
                break;
            }
        }
    }
    result
}

#[derive(Debug, Default, Serialize)]
pub struct TypeCount {
    pub name: &'static str,
    pub commands: usize,
    pub notes: usize,
}

#[derive(Debug, Default, Serialize)]
pub struct TurnMicros {
    pub mean: f64,
    pub p50: u64,
    pub p95: u64,
    pub p99: u64,
    pub max: u64,
}

#[derive(Debug, Default, Serialize)]
pub struct ScenarioReport {
    pub name: String,
    pub area: &'static str,
    pub objects: usize,
    pub turns: usize,
    pub commands: usize,
    pub notes: usize,
    pub replay_secs: f64,
    pub checksum_secs: f64,
    pub validate_secs: f64,
    pub setup_secs: f64,
    pub mean_turn_micros: f64,
    pub max_turn_micros: u64,
}

/// Everything the runs measured: totals of the fastest run, and every
/// scenario of it. `serde` writes it as JSON.
#[derive(Debug, Default, Serialize)]
pub struct Report {
    /// The server that ran it.
    pub server_version: &'static str,
    pub benchmark: String,
    /// SHA-1 of the benchmark file, to tell whether two reports compare.
    pub benchmark_digest: String,
    /// The machine that ran it.
    pub hardware: hardware::Hardware,
    pub runs: usize,
    pub scenarios: usize,
    pub areas: BTreeMap<&'static str, usize>,
    pub turns: usize,
    pub commands: usize,
    /// Wall time of every run, in seconds.
    pub wall_secs: Vec<f64>,
    /// Breakdown of the fastest run, in seconds.
    pub replay_secs: f64,
    pub checksum_secs: f64,
    pub validate_secs: f64,
    pub setup_secs: f64,
    /// Per-turn time of the fastest run, in microseconds.
    pub turn_micros: TurnMicros,
    pub notes: BTreeMap<&'static str, usize>,
    pub undecodable: usize,
    pub checksum_matched: usize,
    pub checksum_recovered: usize,
    pub checksum_unsolved: usize,
    pub checksum_unchecked: usize,
    /// Scenarios that could not be opened, with the reason.
    pub skipped: Vec<(String, String)>,
    /// Scenarios that could not be replayed to the end, with the reason.
    pub failures: Vec<(String, String)>,
    /// Distinct replay notes of the fastest run, most frequent first.
    pub messages: Vec<(String, usize)>,
    /// Commands by type in the file, with the notes about them.
    pub command_types: BTreeMap<u32, TypeCount>,
    /// Every scenario of the fastest run.
    pub results: Vec<ScenarioReport>,
}

/// Replay the benchmark `options.benchmark` names, `runs` times.
pub fn run(options: &Options, runs: usize) -> Result<Report> {
    ensure!(runs >= 1, "at least one benchmark run");
    let path = options.benchmark.as_deref().context("no benchmark file")?;
    let (benchmark, bytes) = Benchmark::read(path)?;
    let greg_farm = prepare(options)?;
    let mut report = Report {
        server_version: env!("CARGO_PKG_VERSION"),
        benchmark: path.display().to_string(),
        benchmark_digest: crate::net::connection::hex(&sha1::Sha1::digest(&bytes)),
        hardware: hardware::Hardware::detect(),
        scenarios: benchmark.scenarios.len(),
        ..Default::default()
    };
    for scenario in &benchmark.scenarios {
        *report.areas.entry(scenario.area.name()).or_insert(0) += 1;
    }
    let mut best: Option<(Duration, Vec<ScenarioResult>)> = None;
    for _ in 0..runs {
        let started = Instant::now();
        let results: Vec<ScenarioResult> = benchmark
            .scenarios
            .iter()
            .map(|scenario| replay(scenario, greg_farm.as_ref()))
            .collect();
        report.wall_secs.push(started.elapsed().as_secs_f64());
        let total = results
            .iter()
            .map(|result| result.replay + result.checksum + result.validate + result.setup)
            .sum::<Duration>();
        if best.as_ref().is_none_or(|(fastest, _)| total < *fastest) {
            best = Some((total, results));
        }
    }
    let (_, results) = best.context("no benchmark results")?;
    summarize(&benchmark, &mut report, &results);
    Ok(report)
}

/// Check the resources and load the tables a replay needs.
fn prepare(options: &Options) -> Result<Option<serde_json::Value>> {
    startup::check_resources(&options.resources_dir)?;
    data::resource_data::configure(options.resources_dir.clone())?;
    startup::parse_resources(&options.resources_dir)?;
    greg_farm(options)
}

fn summarize(benchmark: &Benchmark, report: &mut Report, results: &[ScenarioResult]) {
    let mut turn_micros = Vec::new();
    for result in results {
        report.replay_secs += result.replay.as_secs_f64();
        report.checksum_secs += result.checksum.as_secs_f64();
        report.validate_secs += result.validate.as_secs_f64();
        report.setup_secs += result.setup.as_secs_f64();
        report.turns += result.turns;
        report.commands += result.commands;
        report.undecodable += result.undecodable;
        for (kind, count) in &result.notes {
            *report.notes.entry(kind).or_insert(0) += count;
        }
        for (message, count) in &result.messages {
            if let Some((_, total)) = report.messages.iter_mut().find(|(seen, _)| seen == message) {
                *total += count;
            } else {
                report.messages.push((message.clone(), *count));
            }
        }
        report.checksum_matched += result.checksum_matched;
        report.checksum_recovered += result.checksum_recovered;
        report.checksum_unsolved += result.checksum_unsolved;
        report.checksum_unchecked += result.checksum_unchecked;
        if let Some(reason) = &result.skipped {
            report.skipped.push((result.name.clone(), reason.clone()));
        }
        if let Some(error) = &result.error {
            report.failures.push((result.name.clone(), error.clone()));
        }
        turn_micros.extend(&result.turn_micros);
        report.results.push(ScenarioReport {
            name: result.name.clone(),
            area: result.area.name(),
            objects: result.objects,
            turns: result.turns,
            commands: result.commands,
            notes: result.note_count(),
            replay_secs: result.replay.as_secs_f64(),
            checksum_secs: result.checksum.as_secs_f64(),
            validate_secs: result.validate.as_secs_f64(),
            setup_secs: result.setup.as_secs_f64(),
            mean_turn_micros: result.turn_micros.iter().map(|&micros| micros as f64).sum::<f64>()
                / result.turn_micros.len().max(1) as f64,
            max_turn_micros: result.turn_micros.iter().copied().max().unwrap_or(0),
        });
    }
    turn_micros.sort_unstable();
    report.turn_micros = TurnMicros {
        mean: turn_micros.iter().map(|&micros| micros as f64).sum::<f64>() / turn_micros.len().max(1) as f64,
        p50: percentile(&turn_micros, 50),
        p95: percentile(&turn_micros, 95),
        p99: percentile(&turn_micros, 99),
        max: turn_micros.last().copied().unwrap_or(0),
    };
    report.messages.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    for scenario in &benchmark.scenarios {
        for turn in &scenario.turns {
            let Ok(body) = unhex(turn, "turn") else { continue };
            let Some(turn) = EndClientTurn::parse(&body) else { continue };
            for command in turn.decoded {
                let kind = command.command_type();
                report
                    .command_types
                    .entry(kind)
                    .or_insert_with(|| TypeCount { name: commands::name(kind), ..Default::default() })
                    .commands += 1;
            }
        }
    }
    for result in results {
        for (kind, count) in &result.notes_by_type {
            report.command_types.entry(*kind).or_insert_with(|| TypeCount {
                name: commands::name(*kind),
                ..Default::default()
            }).notes += count;
        }
    }
    report.runs = report.wall_secs.len();
}

fn percentile(sorted: &[u64], percent: u64) -> u64 {
    sorted
        .get(((sorted.len() as u128 * percent as u128 + 99) / 100).saturating_sub(1) as usize)
        .copied()
        .unwrap_or(0)
}

impl Report {
    /// The report as text for the console.
    pub fn text(&self) -> String {
        fn line(out: &mut String, label: &str, value: impl fmt::Display) {
            let _ = writeln!(out, "  {label:<12}{value}");
        }
        let mut out = String::new();
        let _ = writeln!(out, "Turn replay benchmark: {} (version {VERSION})", self.benchmark);
        line(&mut out, "server:", format!("hd-server {} — file sha1 {}", self.server_version, self.benchmark_digest));
        line(&mut out, "hardware:", &self.hardware);
        let areas: Vec<String> = self.areas.iter().map(|(area, count)| format!("{area} {count}")).collect();
        line(&mut out, "scenarios:", format!("{} ({})", self.scenarios, areas.join(", ")));
        line(
            &mut out,
            "replayed:",
            format!(
                "{}; {} skipped, {} stopped early",
                self.results.len() - self.skipped.len() - self.failures.len(),
                self.skipped.len(),
                self.failures.len()
            ),
        );
        line(&mut out, "content:", format!("{} turns, {} commands", self.turns, self.commands));
        line(&mut out, "runs:", self.runs);
        let wall: Vec<String> = self.wall_secs.iter().map(|secs| format!("{secs:.2} s")).collect();
        line(&mut out, "wall time:", wall.join(", "));
        let total = self.replay_secs + self.checksum_secs + self.validate_secs;
        line(
            &mut out,
            "fastest:",
            format!(
                "{total:.2} s: replay {:.2} s, checksum {:.2} s, validation {:.2} s; setup {:.2} s",
                self.replay_secs, self.checksum_secs, self.validate_secs, self.setup_secs
            ),
        );
        line(
            &mut out,
            "throughput:",
            format!("{:.0} turns/s, {:.0} commands/s", self.turns as f64 / total, self.commands as f64 / total),
        );
        let micros = &self.turn_micros;
        line(
            &mut out,
            "per turn:",
            format!(
                "mean {:.2} ms, p50 {:.2} ms, p95 {:.2} ms, p99 {:.2} ms, max {:.2} ms",
                micros.mean / 1000.0,
                micros.p50 as f64 / 1000.0,
                micros.p95 as f64 / 1000.0,
                micros.p99 as f64 / 1000.0,
                micros.max as f64 / 1000.0
            ),
        );
        line(
            &mut out,
            "checksums:",
            format!(
                "{} matched, {} recovered, {} unsolved, {} not checked",
                self.checksum_matched, self.checksum_recovered, self.checksum_unsolved, self.checksum_unchecked
            ),
        );
        let notes: Vec<String> = self.notes.iter().map(|(kind, count)| format!("{kind} {count}")).collect();
        let notes_total: usize = self.notes.values().sum();
        line(
            &mut out,
            "notes:",
            format!(
                "{notes_total} ({:.1}% of commands): {}",
                notes_total as f64 / self.commands.max(1) as f64 * 100.0,
                notes.join(", ")
            ),
        );
        if self.undecodable > 0 {
            line(&mut out, "undecodable:", format!("{} turns", self.undecodable));
        }
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "  {:<8} {:>9} {:>7} {:>8} {:>9} {:>8} {:>6}",
            "area", "scenarios", "turns", "commands", "replay s", "turns/s", "notes"
        );
        for area in ["farm", "Greg", "lake", "town"] {
            let results: Vec<&ScenarioReport> = self.results.iter().filter(|result| result.area == area).collect();
            if results.is_empty() {
                continue;
            }
            let secs: f64 = results
                .iter()
                .map(|result| result.replay_secs + result.checksum_secs + result.validate_secs)
                .sum();
            let turns: usize = results.iter().map(|result| result.turns).sum();
            let _ = writeln!(
                out,
                "  {:<8} {:>9} {:>7} {:>8} {:>9.2} {:>8.0} {:>6}",
                area,
                results.len(),
                turns,
                results.iter().map(|result| result.commands).sum::<usize>(),
                secs,
                turns as f64 / secs,
                results.iter().map(|result| result.notes).sum::<usize>()
            );
        }
        let _ = writeln!(out);
        let mut slowest: Vec<&ScenarioReport> = self.results.iter().collect();
        slowest.sort_by(|a, b| b.replay_secs.total_cmp(&a.replay_secs));
        let _ = writeln!(out, "  slowest scenarios (replay s, mean ms/turn, area, name, size):");
        for result in slowest.iter().take(10) {
            let _ = writeln!(
                out,
                "    {:>7.2}  {:>7.2}  {:<5} {}  ({} turns, {} commands, {} objects)",
                result.replay_secs,
                result.mean_turn_micros / 1000.0,
                result.area,
                result.name,
                result.turns,
                result.commands,
                result.objects
            );
        }
        let _ = writeln!(out);
        let mut types: Vec<(&u32, &TypeCount)> = self.command_types.iter().collect();
        types.sort_by(|(a, first), (b, second)| second.commands.cmp(&first.commands).then_with(|| a.cmp(b)));
        let _ = writeln!(out, "  commands by type ({} types; count, notes):", types.len());
        for (kind, count) in types.iter().take(30) {
            let _ = writeln!(out, "    {:>6} {:>5}  {kind} {}", count.commands, count.notes, count.name);
        }
        let rest = types.iter().skip(30);
        let (rest_count, rest_notes) = rest.fold((0, 0), |(count, notes), (_, typed)| (count + typed.commands, notes + typed.notes));
        if rest_count > 0 {
            let _ = writeln!(out, "    {rest_count:>6} {rest_notes:>5}  ({} more types)", types.len() - 30);
        }
        let reasons: BTreeMap<&str, usize> = self.skipped.iter().fold(BTreeMap::new(), |mut counts, (_, reason)| {
            *counts.entry(reason.as_str()).or_insert(0) += 1;
            counts
        });
        if !reasons.is_empty() {
            let _ = writeln!(out);
            let _ = writeln!(out, "  skipped scenarios ({}):", self.skipped.len());
            for (reason, count) in &reasons {
                let text = reason.chars().take(150).collect::<String>();
                let _ = writeln!(out, "    {count:>6}  {text}");
            }
        }
        if !self.failures.is_empty() {
            let _ = writeln!(out);
            let _ = writeln!(out, "  scenarios that stopped early ({}):", self.failures.len());
            for (name, error) in self.failures.iter().take(20) {
                let _ = writeln!(out, "    {name}: {error}");
            }
        }
        if !self.messages.is_empty() {
            let _ = writeln!(out);
            let _ = writeln!(out, "  replay notes, most frequent first (first 25 of {}):", self.messages.len());
            for (message, count) in self.messages.iter().take(25) {
                let text = message.chars().take(150).collect::<String>();
                let _ = writeln!(out, "    {count:>6}  {text}");
            }
        }
        out
    }
}

/// Collect scenarios from the captures in `--dump-dir`. With a `budget` in
/// seconds, replay them all once to time them and keep a selection that
/// covers every command type and area and takes about that long.
pub fn write(options: &Options, path: &Path, budget: Option<f64>) -> Result<usize> {
    ensure!(budget.is_none_or(|secs| secs.is_finite() && secs > 0.0), "--benchmark-secs must be positive, or 0 to keep every turn");
    let (mut benchmark, summary) = generate::collect(&options.dump_dir)?;
    let collected = benchmark.turn_count();
    if let Some(budget) = budget {
        let greg_farm = prepare(options)?;
        eprintln!("Timing {} scenarios ({} turns) to fit {budget:.0} s...", benchmark.scenarios.len(), collected);
        let results: Vec<ScenarioResult> = benchmark
            .scenarios
            .iter()
            .map(|scenario| replay(scenario, greg_farm.as_ref()))
            .collect();
        let measured: f64 = results.iter().filter_map(ScenarioResult::cost).sum();
        let kept = fit(&benchmark, &results, budget);
        let skipped = results.iter().filter(|result| result.cost().is_none()).count();
        eprintln!(
            "Measured {measured:.1} s for the whole corpus; {} scenarios could not be replayed",
            skipped
        );
        benchmark = kept;
    }
    let turns = benchmark.turn_count();
    let bytes = benchmark.save(path)?;
    println!(
        "Wrote {} ({} KiB): {} scenarios, {} turns of {} collected — {}",
        path.display(),
        bytes / 1024,
        benchmark.scenarios.len(),
        turns,
        collected,
        summary
    );
    Ok(turns)
}

/// Scenarios that together cover every command type and area and take about
/// `budget` seconds, preferring those that replay the most turns per second.
fn fit(benchmark: &Benchmark, results: &[ScenarioResult], budget: f64) -> Benchmark {
    let types: Vec<BTreeSet<u32>> = benchmark
        .scenarios
        .iter()
        .map(|scenario| {
            scenario
                .turns
                .iter()
                .filter_map(|turn| unhex(turn, "turn").ok())
                .filter_map(|body| EndClientTurn::parse(&body))
                .flat_map(|turn| turn.decoded)
                .map(|command| command.command_type())
                .collect()
        })
        .collect();
    let mut chosen = vec![false; benchmark.scenarios.len()];
    let mut total = 0.0;
    // Every command type, and three scenarios of every area, each by its
    // cheapest scenarios, cheapest first, so a small budget still covers
    // most of them.
    const PER_AREA: usize = 3;
    let mut cheapest: BTreeMap<u32, (f64, usize)> = BTreeMap::new();
    let mut cheapest_area: BTreeMap<Area, Vec<(f64, usize)>> = BTreeMap::new();
    for (index, scenario) in benchmark.scenarios.iter().enumerate() {
        let Some(cost) = results[index].cost() else { continue };
        for kind in types[index].iter().copied() {
            if cheapest.get(&kind).is_none_or(|(best, _)| cost < *best) {
                cheapest.insert(kind, (cost, index));
            }
        }
        let area = cheapest_area.entry(scenario.area).or_default();
        if area.len() < PER_AREA || cost < area[PER_AREA - 1].0 {
            area.push((cost, index));
            area.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
            area.truncate(PER_AREA);
        }
    }
    let mut coverage: Vec<(f64, usize)> = cheapest
        .into_values()
        .chain(cheapest_area.into_values().flatten())
        .collect();
    coverage.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    for (cost, index) in coverage {
        if !chosen[index] && total + cost <= budget {
            chosen[index] = true;
            total += cost;
        }
    }
    // Then the most turns per second (opening a scenario included), until the
    // budget is used.
    let mut rest: Vec<(f64, usize)> = (0..benchmark.scenarios.len())
        .filter(|&index| !chosen[index])
        .filter_map(|index| {
            let turns = results[index].turn_micros.len().max(1) as f64;
            Some((results[index].cost()? / turns, index))
        })
        .collect();
    rest.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    for (_, index) in rest {
        if let Some(cost) = results[index].cost()
            && total + cost <= budget
        {
            chosen[index] = true;
            total += cost;
        }
    }
    let scenarios: Vec<Scenario> = benchmark
        .scenarios
        .iter()
        .zip(&chosen)
        .filter(|(_, keep)| **keep)
        .map(|(scenario, _)| scenario.clone())
        .collect();
    let all_types: BTreeSet<u32> = types.iter().flat_map(|set| set.iter().copied()).collect();
    let covered: BTreeSet<u32> = chosen
        .iter()
        .zip(&types)
        .filter(|(keep, _)| **keep)
        .flat_map(|(_, set)| set.iter().copied())
        .collect();
    eprintln!(
        "Fitted to {budget:.0} s ({total:.1} s measured): {} of {} scenarios, {} command types of {}",
        scenarios.len(),
        benchmark.scenarios.len(),
        covered.len(),
        all_types.len()
    );
    Benchmark {
        version: VERSION,
        scenarios,
    }
}
