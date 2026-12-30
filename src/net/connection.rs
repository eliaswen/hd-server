//! Game TCP connection: drives a [`Session`] and records traffic.
//!
//! Per connection three files are written under the dump directory:
//! `-c2s.bin` / `-s2c.bin` (exact raw bytes, preserved even when framing
//! fails) and `-plain.jsonl` (one decrypted message per line). With a rotation
//! size set, a capture continues in `-part2-*`, `-part3-*`, ... files.

use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};

use anyhow::Result;
use serde_json::json;
use tokio::{
    fs::File,
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::{sleep_until, Instant},
};

use crate::protocol::scframe::Frame;
use crate::{
    protocol::{catalogue, messages::OtherDeviceConnected},
    telemetry,
    net::session::{Config, Direction, Outgoing, Push, Record, Session},
};

pub const MAX_PAYLOAD: usize = 1024 * 1024;

/// A local port probe seen from Android devices: the start of a D-Bus login,
/// most likely a check for Frida. It is not a game message.
const DBUS_PROBE: &[u8] = b"\0AUTH\r\n";

/// How long the socket stays open after the final message of a session the
/// server ends. Closing at once makes the client show its connection-lost
/// dialog before the notice.
const CLOSE_DELAY: Duration = Duration::from_secs(3);

/// A point-in-time snapshot of activity on the game TCP listener.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ServerStatus {
    /// Accepted game TCP connections that are still open, including those awaiting login.
    pub open_connections: usize,
    /// Wall-clock time when bytes were last received on a game connection.
    /// Starts at `None` on each server start and is retained after clients disconnect.
    pub last_client_activity: Option<SystemTime>,
}

#[derive(Default)]
pub(crate) struct ConnectionActivity {
    status: Mutex<ServerStatus>,
}

impl ConnectionActivity {
    pub(crate) fn open(self: &Arc<Self>) -> OpenConnection {
        self.status.lock().unwrap().open_connections += 1;
        OpenConnection(self.clone())
    }

    pub(crate) fn status(&self) -> ServerStatus {
        *self.status.lock().unwrap()
    }
}

pub(crate) struct OpenConnection(Arc<ConnectionActivity>);

impl OpenConnection {
    fn record_read(&self) {
        self.0.status.lock().unwrap().last_client_activity = Some(SystemTime::now());
    }
}

impl Drop for OpenConnection {
    fn drop(&mut self) {
        self.0.status.lock().unwrap().open_connections -= 1;
    }
}

/// A connection's capture files; [`Dumps::disabled`] records nothing.
pub struct Dumps {
    files: Option<Files>,
    start: Instant,
    scenario: String,
    /// Start new files once one of them holds this many bytes.
    rotate_bytes: Option<u64>,
}

struct Files {
    /// Path prefix of the first part.
    stem: PathBuf,
    part: u32,
    c2s: Capture,
    s2c: Capture,
    plain: Capture,
}

/// A capture file and the number of bytes written to it.
struct Capture {
    file: File,
    len: u64,
}

impl Capture {
    async fn create(stem: &Path, suffix: &str) -> std::io::Result<Self> {
        let mut name = stem.as_os_str().to_owned();
        name.push(suffix);
        let file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(name)
            .await?;
        Ok(Self { file, len: 0 })
    }

    async fn write(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.file.write_all(bytes).await?;
        self.len += bytes.len() as u64;
        Ok(())
    }
}

impl Files {
    async fn create(stem: &Path, part: u32) -> std::io::Result<Self> {
        let mut prefix = stem.as_os_str().to_owned();
        if part > 1 {
            prefix.push(format!("-part{part}"));
        }
        let prefix = Path::new(&prefix);
        Ok(Self {
            stem: stem.into(),
            part,
            c2s: Capture::create(prefix, "-c2s.bin").await?,
            s2c: Capture::create(prefix, "-s2c.bin").await?,
            plain: Capture::create(prefix, "-plain.jsonl").await?,
        })
    }

    async fn flush(&mut self) -> std::io::Result<()> {
        self.c2s.file.flush().await?;
        self.s2c.file.flush().await?;
        self.plain.file.flush().await
    }
}

impl Dumps {
    /// `stem` is the path prefix; suffixes are appended.
    pub async fn create(stem: &Path, scenario: &str) -> Result<Self> {
        Ok(Self {
            files: Some(Files::create(stem, 1).await?),
            start: Instant::now(),
            scenario: scenario.into(),
            rotate_bytes: None,
        })
    }

    /// Continue in a new set of files once one reaches `megabytes`; zero or
    /// less never rotates.
    pub fn rotate_after(mut self, megabytes: i64) -> Self {
        self.rotate_bytes = u64::try_from(megabytes)
            .ok()
            .filter(|&mb| mb > 0)
            .map(|mb| mb.saturating_mul(1_000_000));
        self
    }

    /// Start the next part when the current one is full. Called only before
    /// a read or a sent message is captured, so neither is split over parts.
    async fn rotate_if_full(&mut self) -> Result<()> {
        if let (Some(files), Some(limit)) = (&mut self.files, self.rotate_bytes)
            && files.c2s.len.max(files.s2c.len).max(files.plain.len) >= limit
        {
            files.flush().await?;
            *files = Files::create(&files.stem, files.part + 1).await?;
        }
        Ok(())
    }

    /// Record nothing.
    pub fn disabled() -> Self {
        Self {
            files: None,
            start: Instant::now(),
            scenario: String::new(),
            rotate_bytes: None,
        }
    }

    async fn capture_c2s(&mut self, bytes: &[u8]) -> Result<()> {
        self.rotate_if_full().await?;
        if let Some(files) = &mut self.files {
            files.c2s.write(bytes).await?;
        }
        Ok(())
    }

    async fn line(&mut self, mut value: serde_json::Value) -> Result<()> {
        let Some(files) = &mut self.files else {
            return Ok(());
        };
        value["time"] = json!(chrono::Utc::now().to_rfc3339());
        value["t_ms"] = json!(self.start.elapsed().as_millis() as u64);
        value["scenario"] = json!(self.scenario);
        files
            .plain
            .write(format!("{value}\n").as_bytes())
            .await?;
        Ok(())
    }

    /// A non-message event (connection start/close, configuration).
    pub async fn event(&mut self, event: &str, details: serde_json::Value) -> Result<()> {
        self.line(json!({ "event": event, "details": details }))
            .await
    }

    async fn record(&mut self, record: &Record) -> Result<()> {
        self.line(json!({
            "dir": match record.direction {
                Direction::ClientToServer => "c2s",
                Direction::ServerToClient => "s2c",
            },
            "type": record.msg_type,
            "label": catalogue::label(record.msg_type),
            "version": record.version,
            "encrypted": record.encrypted,
            "len": record.body.len(),
            "body": hex(&record.body),
        }))
        .await
    }

    async fn send(&mut self, stream: &mut TcpStream, record: &Record, frame: &Frame) -> Result<()> {
        let wire = frame.to_wire();
        self.rotate_if_full().await?;
        if let Some(files) = &mut self.files {
            files.s2c.write(&wire).await?;
        }
        telemetry::sent(record.msg_type, &record.body);
        stream.write_all(&wire).await?;
        tracing::debug!(direction="s2c",label=%catalogue::label(frame.msg_type),wire_bytes=wire.len(),body_bytes=record.body.len(),"server message written to TCP socket and capture");
        self.record(record).await
    }

    async fn flush(&mut self) -> Result<()> {
        if let Some(files) = &mut self.files {
            files.flush().await?;
        }
        Ok(())
    }
}

/// Closes a session the server ended, after `delay`. Input is captured but
/// ignored until then. Returns the number of bytes read.
async fn finish(
    stream: &mut TcpStream,
    dumps: &mut Dumps,
    connection: &OpenConnection,
    delay: Duration,
) -> Result<usize> {
    let close_at = Instant::now() + delay;
    let mut chunk = [0; 8192];
    let mut total = 0;
    loop {
        let n = tokio::select! {
            biased;
            _ = sleep_until(close_at) => break,
            read = stream.read(&mut chunk) => match read {
                Ok(0) | Err(_) => return Ok(total),
                Ok(n) => n,
            },
        };
        connection.record_read();
        dumps.capture_c2s(&chunk[..n]).await?;
        total += n;
    }
    stream.shutdown().await?;
    Ok(total)
}

pub async fn serve(
    mut stream: TcpStream,
    mut dumps: Dumps,
    config: &Config,
    connection: &OpenConnection,
) -> Result<()> {
    let mut session = Session::new(config);
    let mut chunk = [0; 8192];
    let mut pending = Vec::new();
    let mut framing = true;
    let mut total = 0;
    let mut scheduled: VecDeque<(Instant, Outgoing)> = VecDeque::new();
    let mut reason = "client closed";
    let mut idle_deadline = Instant::now() + config.idle;
    let result = async {
        loop {
            let next = scheduled.front().map(|(at, ..)| *at);
            let n = tokio::select! {
                read = tokio::time::timeout_at(idle_deadline, stream.read(&mut chunk)) => match read {
                    Ok(result) => result?,
                    Err(_) => {
                        reason = "idle timeout";
                        tracing::info!("closing idle connection");
                        break;
                    }
                },
                push = session.next_push() => match push {
                    Push::Displaced => {
                        reason = "another game signed in";
                        tracing::info!("another game signed in; ending this session");
                        let out = Outgoing::new(&OtherDeviceConnected { reason: 1 });
                        let (record, frame) = session.seal_deferred(&out)?;
                        dumps.send(&mut stream, &record, &frame).await?;
                        total += finish(&mut stream, &mut dumps, connection, CLOSE_DELAY).await?;
                        break;
                    }
                    Push::Social(None) => {
                        reason = "neighborhood notification queue closed";
                        break;
                    }
                    Push::Social(Some(out)) => {
                        let (record, frame) = session.seal_social(&out)?;
                        dumps.send(&mut stream, &record, &frame).await?;
                        continue;
                    }
                },
                _ = sleep_until(next.unwrap_or_else(Instant::now)), if next.is_some() => {
                    let (_, out) = scheduled.pop_front().unwrap();
                    let (record, frame) = session.seal_deferred(&out)?;
                    tracing::info!(label = %catalogue::label(frame.msg_type), "sent deferred message");
                    dumps.send(&mut stream, &record, &frame).await?;
                    continue;
                }
            };
            if n == 0 {
                break;
            }
            idle_deadline = Instant::now() + config.idle;
            connection.record_read();
            dumps.capture_c2s(&chunk[..n]).await?;
            total += n;
            if framing {
                pending.extend_from_slice(&chunk[..n]);
                loop {
                    match crate::protocol::scframe::try_parse(&mut pending, MAX_PAYLOAD) {
                        Ok(Some(frame)) => {
                            // These types have a sampled plaintext log in Session;
                            // logging every encrypted frame here would defeat it.
                            if !matches!(frame.msg_type, 16368 | 11292) {
                                tracing::info!(
                                    label = %catalogue::label(frame.msg_type),
                                    version = frame.version,
                                    len = frame.payload.len(),
                                    "client frame"
                                );
                            }
                            // A client logging in may need a freshly looked-up
                            // version-sweep ceiling; refresh it if the TTL lapsed.
                            if frame.msg_type == crate::protocol::messages::ids::LOGIN {
                                config.patcher_version_bounds.refresh_if_stale().await;
                            }
                            telemetry::frame(frame.msg_type);
                            let step = session.handle(&frame)
                                .inspect_err(|error| telemetry::message_failed("error", format_args!("{error:#}")))?;
                            if step.clear_deferred {
                                scheduled.clear();
                            }
                            // Inbound record(s) first, then replies in order.
                            let inbound = step.records.len() - step.replies.len();
                            for record in &step.records[..inbound] {
                                dumps.record(record).await?;
                            }
                            for (record, reply) in step.records[inbound..].iter().zip(&step.replies) {
                                dumps.send(&mut stream, record, reply).await?;
                            }
                            if step.close {
                                reason = "server ended the session";
                                // Only a final message needs time to be read.
                                let delay = if step.replies.is_empty() { Duration::ZERO } else { CLOSE_DELAY };
                                total += finish(&mut stream, &mut dumps, connection, delay).await?;
                                return anyhow::Ok(());
                            }
                            let at = Instant::now() + config.after_ready_delay;
                            if step.replies.is_empty() && step.deferred.is_empty() {
                                tracing::debug!(label=%catalogue::label(frame.msg_type),"client message handled without a server reply");
                            }
                            scheduled.extend(step.deferred.into_iter().map(|out| (at, out)));
                        }
                        Ok(None) => break,
                        Err(error) => {
                            if pending == DBUS_PROBE {
                                tracing::debug!("D-Bus probe; preserving raw capture");
                            } else {
                                tracing::warn!(%error, "unrecognized framing; preserving raw capture");
                                telemetry::framing_failed(&error);
                            }
                            framing = false;
                            pending.clear();
                            break;
                        }
                    }
                }
            }
        }
        anyhow::Ok(())
    }
    .await;
    let error = result.as_ref().err().map(|e| format!("{e:#}"));
    dumps
        .event(
            "close",
            json!({
                "reason": if error.is_some() { "error" } else { reason },
                "error": error,
                "client_bytes": total,
                "unparsed": pending.len(),
                "unsent_deferred": scheduled.len(),
                "post_login": session.post_login_counts(),
                "client_types_seen": session.seen_counts(),
            }),
        )
        .await?;
    dumps.flush().await?;
    tracing::info!(
        total,
        unparsed = pending.len(),
        post_login = ?session.post_login_counts(),
        "game connection closed"
    );
    result
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::session::tests::{config, TestClient};
    use tokio::net::TcpListener;

    fn stem(tag: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "hd-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    async fn cleanup(stem: &Path) -> (Vec<u8>, Vec<u8>, String) {
        let mut out = Vec::new();
        for suffix in ["-c2s.bin", "-s2c.bin", "-plain.jsonl"] {
            let mut name = stem.as_os_str().to_owned();
            name.push(suffix);
            out.push(tokio::fs::read(&name).await.unwrap());
            tokio::fs::remove_file(name).await.unwrap();
        }
        let plain = String::from_utf8(out.pop().unwrap()).unwrap();
        let s2c = out.pop().unwrap();
        (out.pop().unwrap(), s2c, plain)
    }

    async fn read(client: &mut TcpStream) -> Frame {
        use tokio::io::AsyncReadExt;
        let mut pending = Vec::new();
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if let Some(frame) = crate::protocol::scframe::try_parse(&mut pending, MAX_PAYLOAD).unwrap() {
                    return frame;
                }
                let mut chunk = [0u8; 4096];
                let n = client.read(&mut chunk).await.unwrap();
                assert!(n > 0, "connection closed before a full frame arrived");
                pending.extend_from_slice(&chunk[..n]);
            }
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn neighborhood_chat_pushes_to_an_idle_tcp_connection() {
        use crate::net::session::tests::ClientCiphers;
        use crate::protocol::stream::Writer;

        async fn receive(stream: &mut TcpStream, pending: &mut Vec<u8>) -> Frame {
            tokio::time::timeout(Duration::from_secs(3), async {
                loop {
                    if let Some(frame) = crate::protocol::scframe::try_parse(pending, MAX_PAYLOAD).unwrap() {
                        return frame;
                    }
                    let mut chunk = [0; 4096];
                    let n = stream.read(&mut chunk).await.unwrap();
                    assert!(n > 0);
                    pending.extend_from_slice(&chunk[..n]);
                }
            }).await.unwrap()
        }
        async fn connect(addr: std::net::SocketAddr, id: u64) -> (TcpStream, ClientCiphers, Vec<u8>) {
            let client = TestClient::new(&config().secret);
            let mut socket = TcpStream::connect(addr).await.unwrap();
            let mut pending = Vec::new();
            socket.write_all(&TestClient::hello().to_wire()).await.unwrap();
            let hello = receive(&mut socket, &mut pending).await;
            let mut body = Writer::new();
            body.long(id).string("test");
            socket.write_all(&client.login_body(&hello, &body.into_bytes()).to_wire()).await.unwrap();
            let ok = receive(&mut socket, &mut pending).await;
            let (_, mut ciphers) = client.login_ok(&ok);
            socket.write_all(&ciphers.send(10366, &[]).to_wire()).await.unwrap();
            let home = receive(&mut socket, &mut pending).await;
            assert_eq!(home.msg_type, 26017);
            ciphers.receive(&home);
            (socket, ciphers, pending)
        }
        async fn until(socket: &mut TcpStream, pending: &mut Vec<u8>, cipher: &mut ClientCiphers, kind: u16) -> Vec<u8> {
            for _ in 0..10 {
                let frame = receive(socket, pending).await;
                let body = cipher.receive(&frame);
                if frame.msg_type == kind { return body; }
            }
            panic!("expected message {kind}");
        }

        let (old, dir) = crate::storage::test_store("neighborhood-tcp");
        drop(old);
        let mut initial = crate::game::home::HomeData::default();
        initial.avatar_stats.extend([(1900000, 1000), (1900002, 10)]);
        let store = Arc::new(crate::storage::open_file(dir.join("accounts.json"), initial).unwrap());
        store.set_account_recovery(true);
        let cfg = Arc::new(Config {
            accounts: Some(store.clone()),
            account_home: true,
            after_ready: Config::default_after_ready(),
            ..config()
        });
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let mut tasks = Vec::new();
            for _ in 0..2 {
                let (stream, _) = listener.accept().await.unwrap();
                let cfg = cfg.clone();
                tasks.push(tokio::spawn(async move {
                    let activity = Arc::new(ConnectionActivity::default()).open();
                    serve(stream, Dumps::disabled(), &cfg, &activity).await
                }));
            }
            for task in tasks { task.await.unwrap().ok(); }
        });
        let (mut owner, mut owner_cipher, mut owner_pending) = connect(addr, 1).await;
        let (mut guest, mut guest_cipher, mut guest_pending) = connect(addr, 2).await;
        let mut create = Writer::new();
        create.vint(146717760).vint(12500005).vint(79608878).string("Club").string("").string("")
            .vint(0).vint(10).bool(false).string("EN").long(0);
        owner.write_all(&owner_cipher.send(12793, &create.into_bytes()).to_wire()).await.unwrap();
        until(&mut owner, &mut owner_pending, &mut owner_cipher, 26973).await;
        let id = store.neighborhood_avatar(1).unwrap().unwrap().id;
        let mut join = Writer::new();
        join.long(id);
        guest.write_all(&guest_cipher.send(13902, &join.into_bytes()).to_wire()).await.unwrap();
        until(&mut guest, &mut guest_pending, &mut guest_cipher, 26973).await;
        // Consume the owner's join event and count update. No input from the
        // owner's socket is needed for either these pushes or the next chat.
        until(&mut owner, &mut owner_pending, &mut owner_cipher, 26973).await;
        let mut chat = Writer::new();
        chat.string("hello over TCP");
        guest.write_all(&guest_cipher.send(11023, &chat.into_bytes()).to_wire()).await.unwrap();
        let body = until(&mut owner, &mut owner_pending, &mut owner_cipher, 27554).await;
        assert!(body.ends_with(b"hello over TCP"));
        drop(guest);
        drop(owner);
        tokio::time::timeout(Duration::from_secs(3), server).await.unwrap().unwrap();
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn reset_sends_home_and_replays_on_the_same_tcp_connection() {
        use crate::protocol::{
            messages::{OwnHomeData, VisitPlayer},
            Message,
        };
        let (old_store, dir) = crate::storage::test_store("tcp-reset");
        drop(old_store);
        let initial = crate::game::starter::new_home().unwrap();
        let store = std::sync::Arc::new(
            crate::storage::open_file(dir.join("accounts.json"), initial.clone()).unwrap(),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let path = stem("reset-home");
        let dumps = Dumps::create(&path, "test").await.unwrap();
        let server_store = store.clone();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let cfg = crate::net::session::Config {
                accounts: Some(server_store),
                account_home: true,
                dev_friends: true,
                after_ready: crate::net::session::Config::default_after_ready(),
                after_ready_delay: Duration::from_secs(60),
                ..config()
            };
            let connection = Arc::new(ConnectionActivity::default()).open();
            serve(stream, dumps, &cfg, &connection).await.unwrap();
        });
        let test = TestClient::new(&config().secret);
        client
            .write_all(&TestClient::hello().to_wire())
            .await
            .unwrap();
        let hello = read(&mut client).await;
        client
            .write_all(&test.login(&hello).to_wire())
            .await
            .unwrap();
        let ok = read(&mut client).await;
        let (account, mut ciphers) = test.login_ok(&ok);
        let mut changed = initial.clone();
        changed.avatar_stats.insert(1900000, 9999);
        changed.tutorial_words = [u32::MAX; 6];
        store.replace_home(account.account_id, changed).unwrap();
        // Queue an old home before reset; reset must clear this deferred send.
        client
            .write_all(&ciphers.send(10366, &[]).to_wire())
            .await
            .unwrap();
        let visit = VisitPlayer {
            selector: 0,
            target_account_id: crate::game::dev_friends::RESET_ID,
        };
        client
            .write_all(&ciphers.send(18485, &visit.to_bytes()).to_wire())
            .await
            .unwrap();
        let reply = read(&mut client).await;
        assert_eq!(reply.msg_type, 26017);
        // The clock is the time of delivery.
        let sent = OwnHomeData::from_bytes(&ciphers.receive(&reply)).unwrap();
        let mut expected = crate::replay::orders::prepare(initial.clone()).unwrap().message();
        expected.clock = sent.clock;
        expected.account_id = account.account_id;
        expected.second_id = account.account_id;
        assert_eq!(sent, expected);
        assert_eq!(store.home(account.account_id).unwrap(), initial);
        // Same cipher and socket: tick 1/field 400000 belong to the fresh world.
        let turn = crate::replay::tests::turn(304, &[vec![2, 400000, 1]]);
        client
            .write_all(&ciphers.send(11292, &turn).to_wire())
            .await
            .unwrap();
        client
            .write_all(&ciphers.send(18485, &visit.to_bytes()).to_wire())
            .await
            .unwrap();
        let retry = read(&mut client).await;
        assert_eq!(retry.msg_type, 26017);
        let current = store.home(account.account_id).unwrap();
        assert_eq!(
            current.avatar_stats[&400001],
            initial.avatar_stats.get(&400001).copied().unwrap_or(0) + 2
        );
        // The ages of timed achievement events follow the wall clock.
        let mut sent = OwnHomeData::from_bytes(&ciphers.receive(&retry)).unwrap();
        let mut expected = current.message();
        for home in [&mut sent, &mut expected] {
            home.blobs[2]["TimeLists"].take();
            home.avatar_stats.remove(&1900070);
        }
        expected.clock = sent.clock;
        expected.account_id = account.account_id;
        expected.second_id = account.account_id;
        assert_eq!(sent, expected);
        let grant = VisitPlayer {
            selector: 0,
            target_account_id: crate::game::dev_friends::RESOURCES_ID,
        };
        for count in 1..=2 {
            client
                .write_all(&ciphers.send(18485, &grant.to_bytes()).to_wire())
                .await
                .unwrap();
            let reply = read(&mut client).await;
            assert_eq!(reply.msg_type, 26017);
            let home = store.home(account.account_id).unwrap();
            for stat in [1900000, 1900001] {
                assert_eq!(
                    home.avatar_stats[&stat],
                    current.avatar_stats.get(&stat).copied().unwrap_or(0) + count * 10000
                );
            }
            assert_eq!(home.c, current.c);
            let mut sent = OwnHomeData::from_bytes(&ciphers.receive(&reply)).unwrap();
            let mut expected = home.message();
            for home in [&mut sent, &mut expected] {
                home.blobs[2]["TimeLists"].take();
                home.avatar_stats.remove(&1900070);
            }
            expected.clock = sent.clock;
            expected.account_id = account.account_id;
            expected.second_id = account.account_id;
            assert_eq!(sent, expected);
        }
        client.shutdown().await.unwrap();
        server.await.unwrap();
        let (_, _, plain) = cleanup(&path).await;
        let sent: Vec<u64> = plain
            .lines()
            .filter_map(|l| {
                let v: serde_json::Value = serde_json::from_str(l).unwrap();
                v["type"]
                    .as_u64()
                    .filter(|t| [26017, 25892, 29950].contains(t))
            })
            .collect();
        assert_eq!(sent, [26017, 26017, 26017, 26017]);
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }
    #[tokio::test]
    async fn tcp_login_post_login_and_capture() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let path = stem("login");
        let dumps = Dumps::create(&path, "test").await.unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let connection = Arc::new(ConnectionActivity::default()).open();
            serve(stream, dumps, &config(), &connection)
                .await
                .unwrap();
        });
        let test = TestClient::new(&config().secret);
        client
            .write_all(&TestClient::hello().to_wire())
            .await
            .unwrap();
        let hello = read(&mut client).await;
        client
            .write_all(&test.login(&hello).to_wire())
            .await
            .unwrap();
        let ok = read(&mut client).await;
        let (_, mut ciphers) = test.login_ok(&ok);
        client
            .write_all(&ciphers.send(10366, &[]).to_wire())
            .await
            .unwrap();
        let ready = read(&mut client).await;
        assert_eq!(ready.msg_type, 29997);
        assert!(ciphers.peek(&ready).is_empty());
        client
            .write_all(&ciphers.send(10099, &[]).to_wire())
            .await
            .unwrap();
        client.shutdown().await.unwrap();
        server.await.unwrap();

        let (_, s2c, plain) = cleanup(&path).await;
        let mut expected = hello.to_wire();
        expected.extend(ok.to_wire());
        expected.extend(ready.to_wire());
        assert_eq!(s2c, expected);
        let types: Vec<u64> = plain
            .lines()
            .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap()["type"].as_u64())
            .collect();
        assert_eq!(types, [10100, 20100, 10101, 29501, 10366, 29997, 10099]);
    }

    #[tokio::test]
    async fn hd_mobile_login_displaces_the_previous_game() {
        let (store, dir) = crate::storage::test_store("hd-mobile-takeover");
        store.set_hd_mobile(true);
        let cfg = Arc::new(Config { accounts: Some(store), ..config() });
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let mut tasks = Vec::new();
            for _ in 0..2 {
                let (stream, _) = listener.accept().await.unwrap();
                let cfg = cfg.clone();
                tasks.push(tokio::spawn(async move {
                    let activity = Arc::new(ConnectionActivity::default()).open();
                    serve(stream, Dumps::disabled(), &cfg, &activity).await
                }));
            }
            for task in tasks {
                task.await.unwrap().unwrap();
            }
        });
        let test = TestClient::new(&config().secret);
        let mut games = Vec::new();
        for _ in 0..2 {
            let mut socket = TcpStream::connect(addr).await.unwrap();
            socket.write_all(&TestClient::hello().to_wire()).await.unwrap();
            let hello = read(&mut socket).await;
            socket.write_all(&test.login(&hello).to_wire()).await.unwrap();
            let (account, ciphers) = test.login_ok(&read(&mut socket).await);
            assert_eq!(account.account_id, 1);
            games.push((socket, ciphers));
        }
        let (mut second, mut second_ciphers) = games.pop().unwrap();
        let (mut first, mut first_ciphers) = games.pop().unwrap();
        let notice = read(&mut first).await;
        assert_eq!(notice.msg_type, 25892);
        assert_eq!(first_ciphers.receive(&notice), [0, 0, 0, 1]);
        // The server then closes the first game; the second keeps working.
        let mut rest = [0; 16];
        let n = tokio::time::timeout(CLOSE_DELAY * 2, first.read(&mut rest)).await.unwrap().unwrap();
        assert_eq!(n, 0);
        second.write_all(&second_ciphers.send(10366, &[]).to_wire()).await.unwrap();
        assert_eq!(read(&mut second).await.msg_type, 29997);
        drop((first, second));
        server.await.unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn hd_mobile_keeps_the_id_and_token_a_client_arrived_with() {
        use crate::protocol::{messages::OwnHomeData, stream::Writer, Message};
        let (store, dir) = crate::storage::test_store("hd-mobile-identity");
        store.set_hd_mobile(true);
        let shared = store.login(&[0; 12]).unwrap();
        let known = (3u64 << 32) | 38;
        for (id, token, expected) in [
            (known, "client-token", (known, "client-token")),
            (0, "", (shared.id, shared.pass_token.as_str())),
        ] {
            let cfg = Config {
                accounts: Some(store.clone()),
                account_home: true,
                after_ready: Config::default_after_ready(),
                ..config()
            };
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut client = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
            let test = TestClient::new(&cfg.secret);
            let server = tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let connection = Arc::new(ConnectionActivity::default()).open();
                serve(stream, Dumps::disabled(), &cfg, &connection).await.unwrap();
            });
            client.write_all(&TestClient::hello().to_wire()).await.unwrap();
            let hello = read(&mut client).await;
            let mut body = Writer::new();
            body.long(id).string(token);
            client.write_all(&test.login_body(&hello, &body.into_bytes()).to_wire()).await.unwrap();
            let (ok, mut ciphers) = test.login_ok(&read(&mut client).await);
            assert_eq!((ok.account_id, ok.pass_token.as_str()), expected);
            client.write_all(&ciphers.send(10366, &[]).to_wire()).await.unwrap();
            let home = OwnHomeData::from_bytes(&ciphers.receive(&read(&mut client).await)).unwrap();
            assert_eq!((home.account_id, home.second_id), (expected.0, expected.0));
            drop(client);
            server.await.unwrap();
        }
        // The client's ID is only for show; nothing is stored under it.
        assert!(!store.contains(known).unwrap());
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn checksum_eject_closes_at_once_without_a_notice() {
        let (store, dir) = crate::storage::test_store("eject-delay");
        let cfg = Config {
            accounts: Some(store),
            account_home: true,
            replay_commands: true,
            eject_on_checksum_mismatch: true,
            after_ready: Config::default_after_ready(),
            ..config()
        };
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
        let test = TestClient::new(&cfg.secret);
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let connection = Arc::new(ConnectionActivity::default()).open();
            serve(stream, Dumps::disabled(), &cfg, &connection).await.unwrap();
        });
        client.write_all(&TestClient::hello().to_wire()).await.unwrap();
        let hello = read(&mut client).await;
        client.write_all(&test.login(&hello).to_wire()).await.unwrap();
        let (_, mut ciphers) = test.login_ok(&read(&mut client).await);
        client.write_all(&ciphers.send(10366, &[]).to_wire()).await.unwrap();
        ciphers.receive(&read(&mut client).await);
        // The test turn carries checksum 0, which no farm state produces.
        let turn = crate::replay::tests::turn(304, &[]);
        client.write_all(&ciphers.send(11292, &turn).to_wire()).await.unwrap();
        let mut rest = Vec::new();
        tokio::time::timeout(CLOSE_DELAY / 2, client.read_to_end(&mut rest)).await.unwrap().unwrap();
        assert!(rest.is_empty());
        server.await.unwrap();
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test]
    async fn captures_rotate_after_the_set_size() {
        let chunk = [7u8; 400_000];
        let path = stem("rotate");
        let mut dumps = Dumps::create(&path, "test").await.unwrap().rotate_after(1);
        dumps.event("start", json!({})).await.unwrap();
        // The third chunk reaches 1 MB; the fourth starts the next part.
        for _ in 0..4 {
            dumps.capture_c2s(&chunk).await.unwrap();
        }
        dumps.event("close", json!({})).await.unwrap();
        dumps.flush().await.unwrap();
        let (first, _, first_plain) = cleanup(&path).await;
        let mut second_path = path.into_os_string();
        second_path.push("-part2");
        let (second, _, second_plain) = cleanup(Path::new(&second_path)).await;
        assert_eq!((first.len(), second.len()), (1_200_000, 400_000));
        assert!(first_plain.contains("start") && !first_plain.contains("close"));
        assert!(second_plain.contains("close"));

        for disabled in [0, -1] {
            let path = stem("no-rotate");
            let mut dumps = Dumps::create(&path, "test").await.unwrap().rotate_after(disabled);
            for _ in 0..4 {
                dumps.capture_c2s(&chunk).await.unwrap();
            }
            dumps.flush().await.unwrap();
            assert_eq!(cleanup(&path).await.0.len(), 1_600_000);
        }
    }

    #[tokio::test]
    async fn capture_preserves_partial_and_nonframed_bytes() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let path = stem("capture");
        let dumps = Dumps::create(&path, "test").await.unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let connection = Arc::new(ConnectionActivity::default()).open();
            serve(stream, dumps, &config(), &connection)
                .await
                .unwrap();
        });
        // Synthetic bytes sent across separate writes, then D-Bus AUTH bytes
        // (which do not frame): neither framing failure nor EOF may discard
        // bytes. TCP may coalesce the writes into one read.
        let hello = b"synthetic hello bytes";
        client.write_all(&hello[..4]).await.unwrap();
        tokio::task::yield_now().await;
        client.write_all(&hello[4..]).await.unwrap();
        client.write_all(b"\0AUTH\r\n").await.unwrap();
        client.shutdown().await.unwrap();
        server.await.unwrap();
        let (c2s, ..) = cleanup(&path).await;
        let mut expected = hello.to_vec();
        expected.extend_from_slice(b"\0AUTH\r\n");
        assert_eq!(c2s, expected);
    }
}
