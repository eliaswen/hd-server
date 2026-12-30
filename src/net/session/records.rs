//! Plaintext message records for the transcript and the debug log.
use super::Step;
use crate::protocol::{Message, catalogue, scframe::Frame};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    ClientToServer,
    ServerToClient,
}

/// One message as seen in plaintext, for the transcript.
#[derive(Debug, Clone)]
pub struct Record {
    pub direction: Direction,
    pub msg_type: u16,
    pub version: u16,
    /// Plaintext body (for encrypted login frames, the decrypted envelope).
    pub body: Vec<u8>,
    pub encrypted: bool,
}

pub(super) fn message_purpose(kind: u16) -> &'static str {
    match kind {
        10100 => "client version/fingerprint negotiation",
        10101 => "encrypted login and credential adoption/reconnect",
        20100 => "server challenge for encrypted login",
        29501 => "login accepted with account credentials and session setup",
        10366 => "mode 1 entered: on own farm; no snapshot reply required by this code path",
        26017 => "authoritative account snapshot: avatar stats, bitsets and home JSON",
        11292 => "client simulation tick, checksum and queued gameplay commands",
        16368 => "avatar/home identity report; no default reply",
        13198 => {
            "mode 3 entered: visiting a farm; reply with configured Greg data; selector meaning unknown"
        }
        28383 => "Greg AI-home snapshot",
        19838 => "friend-list request; does not change farm mode or own-farm replay",
        26656 => {
            "friend-list reply; empty list marks friend data received; Greg visibility untested"
        }
        18485 => {
            "mode 2 entered: visiting target account; optional development friend action; no home response"
        }
        11833 => "mode 8 entered: Greg's town; reply with Greg's town data if available",
        28557 => "Greg AI-town snapshot",
        19214 => "mode 6: open the account's town",
        14581 => "mode 7: visit another player's town",
        26650 => "own town snapshot",
        26359 => "other-player town snapshot",
        17534 | 16986 => "fishing area transition",
        29950 => "other-player home snapshot",
        10099 => "client reports failure to decrypt a server message",
        19336 => "request answered by configured 22151 reply",
        13447 => "home-sync request answered by configured 22151/23549 replies",
        22151 => "configured home-request prerequisite reply",
        23549 => "configured home synchronization reply",
        _ => "protocol message; handler or configured reply rule determines its effect",
    }
}

pub(super) fn record_in(frame: &Frame, body: Vec<u8>, encrypted: bool) -> Record {
    tracing::debug!(direction="c2s",label=%catalogue::label(frame.msg_type),version=frame.version,encrypted,
        wire_payload_bytes=frame.payload.len(),body_bytes=body.len(),purpose=message_purpose(frame.msg_type),"received client message");
    if frame.msg_type != 10101 {
        tracing::trace!(direction="c2s",label=%catalogue::label(frame.msg_type),body=%crate::net::connection::hex(&body),"client plaintext body");
    }
    crate::telemetry::received(frame.msg_type, &body);
    Record {
        direction: Direction::ClientToServer,
        msg_type: frame.msg_type,
        version: frame.version,
        body,
        encrypted,
    }
}

pub(super) fn push_clear<M: Message>(step: &mut Step, message: &M) {
    let body = message.to_bytes();
    tracing::debug!(direction="s2c",label=%catalogue::label(M::TYPE),body_bytes=body.len(),purpose=message_purpose(M::TYPE),"prepared cleartext server reply");
    step.records.push(Record {
        direction: Direction::ServerToClient,
        msg_type: M::TYPE,
        version: 0,
        body: body.clone(),
        encrypted: false,
    });
    step.replies.push(Frame {
        msg_type: M::TYPE,
        version: 0,
        payload: body,
    });
}
