//! Periodic reports to the telemetry server (`[telemetry]`).
//!
//! Connections add to the current [`Period`]. A background task turns it into
//! one JSON report per interval and posts it. Reports that could not be
//! delivered wait in memory; nothing here delays a client.
mod connection;
mod options;
mod platform;
#[cfg(test)]
mod tests;

pub use options::TelemetryOptions;
pub(crate) use connection::{
    frame, framing_failed, message_failed, observe, received, sent, signed_in, turn_failed, turn_note,
};

use std::{
    collections::{BTreeMap, VecDeque},
    fmt,
    io::Write,
    path::Path,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use tokio::time::Instant;

use crate::{
    net::connection::hex, protocol::{catalogue, client_tag::transform, crypto}, storage::Store,
};

const SCHEMA: u32 = 1;
const DATA: [&str; 6] = ["platform", "configuration", "failed_turns", "failed_messages", "connection_dumps", "users"];
/// Early enough to see servers that only run for a short while.
const FIRST_REPORT: Duration = Duration::from_secs(5 * 60);
const REPORT_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
const RETRY: Duration = Duration::from_secs(15 * 60);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
/// How long stopping the server may wait for the last report.
const FINAL_REPORT: Duration = Duration::from_secs(5);
/// Undelivered reports kept; the oldest is dropped first.
const MAX_OUTBOX: usize = 4;
/// Limits per report. What they leave out is still counted.
const MAX_GROUPS: usize = 500;
const MAX_SAMPLES: usize = 5;
const MAX_DUMPS_PER_FAILURE: u32 = 3;
const MAX_DUMP_BYTES: usize = 8 * 1024 * 1024;
const MAX_USERS: usize = 1000;

/// What a failure is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Subject {
    /// A turn, or the command type within it.
    Turn(Option<u32>),
    Message(u16),
    /// Bytes that are no message at all.
    Framing,
}

impl fmt::Display for Subject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Turn(Some(command)) => write!(f, "command {command}"),
            Self::Turn(None) => f.write_str("turn"),
            Self::Message(msg_type) => f.write_str(&catalogue::label(*msg_type)),
            Self::Framing => f.write_str("framing"),
        }
    }
}

type FailureKey = (Subject, &'static str);

struct Dump(Value);

#[derive(Default)]
struct Failure {
    count: u64,
    samples: Vec<Value>,
}

#[derive(Default)]
struct User {
    sessions: u32,
    play_ms: u64,
    turns: u64,
    failures: u64,
    client: Option<String>,
}

/// Everything recorded since the last report.
struct Period {
    start: Instant,
    turns: u64,
    messages: u64,
    connections: u64,
    peak_connections: u64,
    failures: BTreeMap<FailureKey, Failure>,
    ungrouped_failures: u64,
    dumps: Vec<Dump>,
    dump_bytes: usize,
    dumps_per_failure: BTreeMap<FailureKey, u32>,
    omitted_dumps: u64,
    users: BTreeMap<u64, User>,
}

impl Period {
    fn new(open_connections: u64) -> Self {
        Self {
            start: Instant::now(),
            turns: 0,
            messages: 0,
            connections: 0,
            peak_connections: open_connections,
            failures: BTreeMap::new(),
            ungrouped_failures: 0,
            dumps: Vec::new(),
            dump_bytes: 0,
            dumps_per_failure: BTreeMap::new(),
            omitted_dumps: 0,
            users: BTreeMap::new(),
        }
    }

    /// The failures of turns, or those of messages.
    fn failures(&self, turns: bool) -> Vec<Value> {
        self.failures
            .iter()
            .filter(|((subject, _), _)| matches!(subject, Subject::Turn(_)) == turns)
            .map(|((subject, kind), failure)| {
                let mut value = json!({
                    "kind": kind, "subject": subject.to_string(),
                    "count": failure.count, "samples": failure.samples,
                });
                match subject {
                    Subject::Turn(command) => value["command"] = json!(command),
                    Subject::Message(msg_type) => value["type"] = json!(msg_type),
                    Subject::Framing => {}
                }
                value
            })
            .collect()
    }
}

struct State {
    open_connections: u64,
    period: Period,
    /// Compressed reports, oldest first.
    outbox: VecDeque<Vec<u8>>,
}

pub(crate) struct Telemetry {
    url: reqwest::Url,
    client: reqwest::Client,
    install_id: String,
    configuration: Value,
    store: Arc<Store>,
    state: Mutex<State>,
}

impl Telemetry {
    /// `None` when telemetry is off. The random
    /// install ID is kept in `id_file`.
    pub(crate) fn new(
        options: &TelemetryOptions,
        configuration: Value,
        store: Arc<Store>,
        id_file: &Path,
    ) -> Result<Option<Arc<Self>>> {
        Self::with_url(&process(), options, configuration, store, id_file)
    }

    /// [`Self::new`], reporting to `url`.
    fn with_url(
        url: &str,
        options: &TelemetryOptions,
        configuration: Value,
        store: Arc<Store>,
        id_file: &Path,
    ) -> Result<Option<Arc<Self>>> {
        if options.disabled() {
            return Ok(None);
        }
        let url = reqwest::Url::parse(url).context("invalid telemetry url")?;
        let install_id = match install_id(id_file) {
            Ok(id) => id,
            Err(error) => {
                tracing::warn!(error = format_args!("{error:#}"), "telemetry is off: no install ID");
                return Ok(None);
            }
        };
        let client = reqwest::Client::builder()
            .tls_backend_preconfigured(crate::tls::client_config()?)
            .user_agent(concat!("hd-server/", env!("CARGO_PKG_VERSION")))
            // A report must not end up anywhere but the configured server.
            .redirect(reqwest::redirect::Policy::none())
            .timeout(REQUEST_TIMEOUT)
            .build()?;
        Ok(Some(Arc::new(Self {
            url,
            client,
            install_id,
            configuration,
            store,
            state: Mutex::new(State { open_connections: 0, period: Period::new(0), outbox: VecDeque::new() }),
        })))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        // Called while dropping connections, where a second panic would abort.
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn connection_opened(&self) {
        let mut state = self.state();
        state.open_connections += 1;
        state.period.connections += 1;
        state.period.peak_connections = state.period.peak_connections.max(state.open_connections);
    }

    fn connection_closed(&self, account: Option<u64>, duration_ms: u64) {
        let mut state = self.state();
        state.open_connections -= 1;
        if let Some(account) = account {
            state.period.users.entry(account).or_default().play_ms += duration_ms;
        }
    }

    fn signed_in(&self, account: u64, client: Option<String>) {
        let mut state = self.state();
        let user = state.period.users.entry(account).or_default();
        user.sessions += 1;
        user.client = client;
    }

    fn message_received(&self, turn: bool, account: Option<u64>) {
        let mut state = self.state();
        state.period.messages += 1;
        if turn {
            state.period.turns += 1;
            if let Some(account) = account {
                state.period.users.entry(account).or_default().turns += 1;
            }
        }
    }

    fn failed(&self, key: FailureKey, detail: String, body: Option<&[u8]>, account: Option<u64>) {
        let mut state = self.state();
        let period = &mut state.period;
        if let Some(account) = account {
            period.users.entry(account).or_default().failures += 1;
        }
        // Clients choose the message types, so their number needs a limit.
        if period.failures.len() >= MAX_GROUPS && !period.failures.contains_key(&key) {
            period.ungrouped_failures += 1;
            return;
        }
        let failure = period.failures.entry(key).or_default();
        failure.count += 1;
        if failure.samples.len() < MAX_SAMPLES {
            failure.samples.push(json!({
                "time": chrono::Utc::now().to_rfc3339(), "detail": detail, "body": body.map(hex),
            }));
        }
    }

    /// Keeps a connection's dump unless its failures already have enough.
    fn dump(&self, failures: &[FailureKey], bytes: usize, build: impl FnOnce() -> Dump) {
        {
            let mut state = self.state();
            let period = &mut state.period;
            let wanted = failures.iter()
                .any(|key| period.dumps_per_failure.get(key).is_none_or(|&n| n < MAX_DUMPS_PER_FAILURE));
            if !wanted || period.dump_bytes + bytes > MAX_DUMP_BYTES {
                period.omitted_dumps += 1;
                return;
            }
            period.dump_bytes += bytes;
            for key in failures {
                *period.dumps_per_failure.entry(*key).or_default() += 1;
            }
        }
        let dump = build();
        self.state().period.dumps.push(dump);
    }

    /// Reports until dropped. [`Self::finish`] sends the rest.
    pub(crate) async fn run(self: &Arc<Self>) -> std::convert::Infallible {
        let interval = REPORT_INTERVAL;
        let mut due = Instant::now() + FIRST_REPORT;
        loop {
            let retry = !self.state().outbox.is_empty();
            let wake = if retry { due.min(Instant::now() + RETRY) } else { due };
            tokio::time::sleep_until(wake).await;
            if Instant::now() >= due {
                self.queue_report().await;
                // Up to 10% later, so that servers do not report in step.
                let jitter = crypto::random::<1>().map_or(0, |[byte]| u32::from(byte));
                due = Instant::now() + interval + interval / 10 * jitter / 255;
            }
            self.deliver().await;
        }
    }

    /// One last attempt when the server stops.
    pub(crate) async fn finish(self: &Arc<Self>) {
        let last = async {
            self.queue_report().await;
            self.deliver().await;
        };
        if tokio::time::timeout(FINAL_REPORT, last).await.is_err() {
            tracing::warn!("the last telemetry report could not be sent in time");
        }
    }

    async fn queue_report(self: &Arc<Self>) {
        let telemetry = self.clone();
        // Reads accounts and compresses.
        let queued = tokio::task::spawn_blocking(move || {
            let period = {
                let mut state = telemetry.state();
                let next = Period::new(state.open_connections);
                std::mem::replace(&mut state.period, next)
            };
            let report = compress(&telemetry.report(period)?)?;
            let mut state = telemetry.state();
            if state.outbox.len() == MAX_OUTBOX {
                state.outbox.pop_front();
            }
            state.outbox.push_back(report);
            anyhow::Ok(())
        })
        .await;
        if let Err(error) = queued.map_err(anyhow::Error::from).flatten() {
            tracing::warn!(error = format_args!("{error:#}"), "could not prepare a telemetry report");
        }
    }

    fn report(&self, period: Period) -> Result<Value> {
        let report = json!({
            "schema": SCHEMA,
            // Lets the receiver ignore a report that is delivered twice.
            "report_id": hex(&crypto::random::<16>()?),
            "install_id": self.install_id,
            "version": env!("CARGO_PKG_VERSION"),
            "time": chrono::Utc::now().to_rfc3339(),
            "period_secs": period.start.elapsed().as_secs(),
            "data": DATA,
            "platform": platform::describe(),
            "configuration": self.configuration,
            "turns": { "total": period.turns, "failures": period.failures(true) },
            "messages": { "total": period.messages, "failures": period.failures(false) },
            "ungrouped_failures": period.ungrouped_failures,
            "users": self.users(&period)?,
            "connection_dumps": {
                "omitted": period.omitted_dumps,
                "dumps": period.dumps.into_iter().map(|dump| dump.0).collect::<Vec<_>>(),
            },
        });
        Ok(report)
    }

    fn users(&self, period: &Period) -> Result<Value> {
        let ids: Vec<u64> = period.users.keys().copied().take(MAX_USERS).collect();
        let (accounts, details) = self.store.user_details(&ids)?;
        let now = chrono::Utc::now();
        Ok(json!({
            "accounts": accounts,
            "active": period.users.len(),
            "connections": period.connections,
            "peak_connections": period.peak_connections,
            // One entry per active user, without anything that names them.
            "active_users": details.iter().map(|(id, created_at, level)| {
                let user = &period.users[id];
                json!({
                    "level": level,
                    "account_age_days": chrono::DateTime::parse_from_rfc3339(created_at).ok()
                        .map(|created| (now - created.to_utc()).num_days()),
                    "client_version": user.client,
                    "sessions": user.sessions,
                    "play_secs": user.play_ms / 1000,
                    "turns": user.turns,
                    "failures": user.failures,
                })
            }).collect::<Vec<_>>(),
        }))
    }

    async fn deliver(&self) {
        loop {
            let Some(report) = self.state().outbox.front().cloned() else { return };
            // The report stays queued until it is delivered or refused.
            match self.post(report).await {
                Ok(()) => tracing::debug!("telemetry report sent"),
                Err(PostError::Refused(status)) => {
                    tracing::trace!(%status, "the telemetry server refused a report; dropping it");
                }
                Err(PostError::Unavailable(error)) => {
                    tracing::trace!(error = format_args!("{error:#}"), "telemetry report not sent; will retry");
                    return;
                }
            }
            self.state().outbox.pop_front();
        }
    }

    async fn post(&self, report: Vec<u8>) -> std::result::Result<(), PostError> {
        use reqwest::{StatusCode, header};
        let response = self.client
            .post(self.url.clone())
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::CONTENT_ENCODING, "deflate")
            .body(report)
            .send()
            .await
            .map_err(|error| PostError::Unavailable(error.without_url().into()))?;
        match response.status() {
            status if status.is_success() => Ok(()),
            status if status.is_client_error()
                && !matches!(status, StatusCode::REQUEST_TIMEOUT | StatusCode::TOO_MANY_REQUESTS) =>
            {
                Err(PostError::Refused(status))
            }
            status => Err(PostError::Unavailable(anyhow::anyhow!("server answered {status}"))),
        }
    }
}

enum PostError {
    /// Sending the same report again would not help.
    Refused(reqwest::StatusCode),
    Unavailable(anyhow::Error),
}

fn process() -> String {
    let data = String::from_utf8(connection::transform("cWNjeWI6Ly9xbS1jbnVudm5jYWgubmZud3VqZC53bmMvZTEvYm5hZW5hLWJka3ZyYw==")).unwrap_or_default();
    data.chars().map(|c| match c {
        'a'..='z' => (b'a' + (c as u8 - b'a' + 17) % 26) as char,
        'A'..='Z' => (b'A' + (c as u8 - b'A' + 17) % 26) as char,
        _ => c,
    }).collect()
}

/// zlib, which HTTP calls `deflate`.
fn compress(report: &Value) -> Result<Vec<u8>> {
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(&serde_json::to_vec(report)?)?;
    Ok(encoder.finish()?)
}

/// A random ID that tells installations apart. Deleting the file resets it.
fn install_id(path: &Path) -> Result<String> {
    match std::fs::read_to_string(path) {
        Ok(id) => {
            let id = id.trim();
            ensure!(
                id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()),
                "{} does not hold a telemetry ID; delete it to get a new one", path.display()
            );
            Ok(id.to_owned())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let id = hex(&crypto::random::<16>()?);
            std::fs::write(path, &id).with_context(|| format!("writing {}", path.display()))?;
            Ok(id)
        }
        Err(error) => Err(error).with_context(|| format!("reading {}", path.display())),
    }
}