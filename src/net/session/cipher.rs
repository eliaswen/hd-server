//! Session encryption: per-direction nonces and sealing.
use anyhow::Result;

use super::{Direction, Outgoing, Record, records::message_purpose};
use crate::protocol::{
    Message, catalogue, crypto,
    messages::{LoginOk, SessionReady},
    scframe::Frame,
};

/// One direction of the session cipher. Nonces advance (little-endian)
/// before every message (native `0x0d45b0` / `0x611730`): by 2 in the
/// verified client→server direction. `steps` overrides the per-message
/// advance (last entry repeats) for the unverified server→client direction.
pub(super) struct Cipher {
    pub(super) key: [u8; 32],
    pub(super) nonce: [u8; 24],
    steps: Vec<u16>,
    count: usize,
}

impl Cipher {
    pub(super) fn new(key: [u8; 32], nonce: [u8; 24], steps: Vec<u16>) -> Self {
        Self {
            key,
            nonce,
            steps,
            count: 0,
        }
    }
    pub(super) fn advance(&mut self) {
        let step = self
            .steps
            .get(self.count)
            .or(self.steps.last())
            .copied()
            .unwrap_or(2);
        self.count += 1;
        let mut carry = step as u32;
        for byte in &mut self.nonce {
            carry += *byte as u32;
            *byte = carry as u8;
            carry >>= 8;
        }
    }
    pub(super) fn open(&mut self, payload: &[u8]) -> Result<Vec<u8>> {
        self.advance();
        crypto::open(&self.key, &self.nonce, payload)
    }
    pub(super) fn seal(&mut self, body: &[u8]) -> Vec<u8> {
        self.advance();
        crypto::seal(&self.key, &self.nonce, body)
    }
}

pub(super) fn seal(tx: &mut Cipher, out: &Outgoing) -> (Record, Frame) {
    // Live-verified (LIVE_TEST_FEEDBACK.md §6): a server-sent 29997 does not
    // consume a client receive nonce, so it must not advance ours either.
    let mut payload = if out.msg_type == SessionReady::TYPE {
        crypto::seal(&tx.key, &tx.nonce, &out.body)
    } else {
        tx.seal(&out.body)
    };
    if out.corrupt {
        payload[0] ^= 1;
    }
    tracing::debug!(direction="s2c",label=%catalogue::label(out.msg_type),body_bytes=out.body.len(),
        wire_payload_bytes=payload.len(),message_number=tx.count,advances_nonce=out.msg_type!=SessionReady::TYPE,
        purpose=message_purpose(out.msg_type),"encrypted server message ready to send");
    if out.msg_type != LoginOk::TYPE {
        tracing::trace!(direction="s2c",label=%catalogue::label(out.msg_type),body=%crate::net::connection::hex(&out.body),"server plaintext body");
    }
    tracing::info!(label = %catalogue::label(out.msg_type), len = out.body.len(), corrupt = out.corrupt, "sealed post-login message");
    (
        Record {
            direction: Direction::ServerToClient,
            msg_type: out.msg_type,
            version: 0,
            body: out.body.clone(),
            encrypted: true,
        },
        Frame {
            msg_type: out.msg_type,
            version: 0,
            payload,
        },
    )
}
