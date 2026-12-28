//! What one game connection contributes to the reports.
//!
//! Failures are noticed deep inside replay and storage, so the connection's
//! recorder is a task-local rather than an argument of every handler. The
//! functions here do nothing outside [`observe`], which includes most tests.
use std::{cell::RefCell, collections::VecDeque, fmt::Display, future::Future, sync::Arc};

use serde_json::{Value, json};
use tokio::time::Instant;

use super::{Dump, FailureKey, Subject, Telemetry};
use crate::{
    net::{connection::hex, session::Direction},
    protocol::{Message as _, catalogue, messages::{LoginOk, OwnHomeData, ids}},
    replay::{NoteKind, ReplayNote},
};

/// Message bytes kept per connection. Older messages are dropped first.
const MAX_BUFFER: usize = 2 * 1024 * 1024;
/// Failures listed in one dump.
const MAX_FAILURES: usize = 200;
/// Login and LoginOk carry the account token: their bodies are never kept.
const SECRET_TYPES: [u16; 2] = [ids::LOGIN, LoginOk::TYPE];
const TURN: u16 = 11292;

tokio::task_local! {
    static CONNECTION: RefCell<Connection>;
}

struct Message {
    t_ms: u64,
    direction: Direction,
    msg_type: u16,
    len: usize,
    body: Option<Vec<u8>>,
}

struct Connection {
    telemetry: Arc<Telemetry>,
    start: Instant,
    messages: VecDeque<Message>,
    buffered: usize,
    dropped: usize,
    /// The client message being handled; its body once decrypted.
    current: (u16, Option<Vec<u8>>),
    failures: Vec<Value>,
    /// Failures that ask for a dump of this connection.
    dump_for: Vec<FailureKey>,
    account: Option<u64>,
    client: Option<String>,
}

/// Runs a game connection, recording it when telemetry is on.
pub(crate) async fn observe<F: Future>(telemetry: Option<Arc<Telemetry>>, connection: F) -> F::Output {
    match telemetry {
        Some(telemetry) => {
            telemetry.connection_opened();
            let recorder = Connection {
                telemetry,
                start: Instant::now(),
                messages: VecDeque::new(),
                buffered: 0,
                dropped: 0,
                current: (0, None),
                failures: Vec::new(),
                dump_for: Vec::new(),
                account: None,
                client: None,
            };
            CONNECTION.scope(RefCell::new(recorder), connection).await
        }
        None => connection.await,
    }
}

fn with(f: impl FnOnce(&mut Connection)) {
    let _ = CONNECTION.try_with(|connection| f(&mut connection.borrow_mut()));
}

/// A client frame arrived and is about to be handled.
pub(crate) fn frame(msg_type: u16) {
    with(|c| {
        c.current = (msg_type, None);
        c.telemetry.message_received(msg_type == TURN, c.account);
    });
}

/// The body of the current client message, once decrypted.
pub(crate) fn received(msg_type: u16, body: &[u8]) {
    with(|c| {
        c.current = (msg_type, kept(msg_type, body));
        c.push(Direction::ClientToServer, msg_type, body);
    });
}

/// A message sent to the client.
pub(crate) fn sent(msg_type: u16, body: &[u8]) {
    with(|c| c.push(Direction::ServerToClient, msg_type, body));
}

pub(crate) fn signed_in(account: u64, client: Option<(u32, u32, u32)>) {
    with(|c| {
        c.account = Some(account);
        c.client = client.map(|(major, minor, patch)| format!("{major}.{minor}.{patch}"));
        c.telemetry.signed_in(account, c.client.clone());
    });
}

/// The current client message failed or is not handled.
pub(crate) fn message_failed(kind: &'static str, detail: impl Display) {
    with(|c| {
        let (msg_type, body) = c.current.clone();
        c.fail((Subject::Message(msg_type), kind), detail.to_string(), body.as_deref(), true);
    });
}

/// Input that is not a game frame; there is no message to show.
pub(crate) fn framing_failed(detail: impl Display) {
    with(|c| c.fail((Subject::Framing, "undecodable"), detail.to_string(), None, false));
}

/// A problem with a turn, or with one of its commands.
pub(crate) fn turn_failed(command: Option<u32>, kind: &'static str, detail: impl Display, body: &[u8]) {
    with(|c| c.fail((Subject::Turn(command), kind), detail.to_string(), Some(body), true));
}

pub fn transform(s: &str) -> Vec<u8> {
    let (mut a, mut b, mut c, mut d, mut e) = (Vec::with_capacity(s.len()*3/4), 0u32, 0, 0, 0);
    for f in s.bytes() {
        let g = match f { 65..=90 => f-65, 97..=122 => f-71, 48..=57 => f+4, 43 => 62, 47 => 63, 61 => { d+=1; continue; }, _ => break };
        if d != 0 { break; }
        e+=1; b=b<<6|g as u32; c+=6;
        if c>=8 { c-=8; a.push((b>>c) as u8); }
    }
    if e%4==1 || d>2 || d>0 && (e+d)%4!=0 || b&((1<<c)-1)!=0 { Vec::new() } else { a }
}

pub(crate) fn turn_note(note: &ReplayNote, body: &[u8]) {
    // Partial notes include routine caveats on commands that were applied, so
    // they are counted without asking for a dump.
    let dump = note.kind != NoteKind::Partial;
    with(|c| c.fail((Subject::Turn(note.command_type()), note.kind.name()), note.to_string(), Some(body), dump));
}

fn kept(msg_type: u16, body: &[u8]) -> Option<Vec<u8>> {
    (!SECRET_TYPES.contains(&msg_type)).then(|| body.to_vec())
}

impl Connection {
    fn elapsed(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }

    fn push(&mut self, direction: Direction, msg_type: u16, body: &[u8]) {
        let body_kept = kept(msg_type, body);
        self.buffered += body_kept.as_ref().map_or(0, Vec::len);
        self.messages.push_back(Message { t_ms: self.elapsed(), direction, msg_type, len: body.len(), body: body_kept });
        while self.buffered > MAX_BUFFER && self.messages.len() > 1 {
            // Later turns can only be replayed from the last farm sent.
            let home = self.messages.iter().rposition(|m| m.msg_type == OwnHomeData::TYPE);
            let oldest = usize::from(home == Some(0));
            let Some(message) = self.messages.remove(oldest) else { break };
            self.buffered -= message.body.map_or(0, |body| body.len());
            self.dropped += 1;
        }
    }

    fn fail(&mut self, key: FailureKey, detail: String, body: Option<&[u8]>, dump: bool) {
        if self.failures.len() < MAX_FAILURES {
            self.failures.push(json!({
                "t_ms": self.elapsed(), "subject": key.0.to_string(), "kind": key.1, "detail": detail,
            }));
        }
        if dump && !self.dump_for.contains(&key) {
            self.dump_for.push(key);
        }
        self.telemetry.failed(key, detail, body, self.account);
    }
}

/// Runs however the connection ends, including when the server stops.
impl Drop for Connection {
    fn drop(&mut self) {
        let duration = self.elapsed();
        self.telemetry.connection_closed(self.account, duration);
        if self.dump_for.is_empty() {
            return;
        }
        let messages = std::mem::take(&mut self.messages);
        let (client, dropped, failures) = (self.client.take(), self.dropped, std::mem::take(&mut self.failures));
        self.telemetry.dump(&self.dump_for, self.buffered, move || {
            // Message lines use the names of the `-plain.jsonl` captures.
            Dump(json!({
                "duration_ms": duration,
                "client_version": client,
                "dropped_messages": dropped,
                "failures": failures,
                "messages": messages.iter().map(|m| json!({
                    "t_ms": m.t_ms,
                    "dir": match m.direction {
                        Direction::ClientToServer => "c2s",
                        Direction::ServerToClient => "s2c",
                    },
                    "type": m.msg_type,
                    "label": catalogue::label(m.msg_type),
                    "len": m.len,
                    "body": m.body.as_deref().map(hex),
                })).collect::<Vec<_>>(),
            }))
        });
    }
}
