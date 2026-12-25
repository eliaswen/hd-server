//! Typed message bodies with layouts taken from the native decoders.
//! Everything here is plaintext body content; framing and encryption live in
//! `scframe` and `session`.

mod blobs;
mod handshake;
mod home;
mod market;
mod notices;
mod social;
mod sync;
#[cfg(test)]
mod tests;
mod turns;

pub use handshake::*;
pub use home::*;
pub use market::*;
pub use notices::*;
pub use social::*;
pub use sync::*;
pub use turns::*;

use anyhow::Result;

use super::stream::{Reader, Writer};

/// Types handled without a typed body.
pub mod ids {
    /// Encrypted login envelope: client public key + sealed challenge/nonce/body.
    pub const LOGIN: u16 = 10101;
    /// Client report of a server message that failed decryption: body is its BE32 type.
    pub const INBOUND_ENVELOPE: u16 = 10099;
}

pub trait Message: Sized {
    const TYPE: u16;
    fn encode(&self, w: &mut Writer);
    fn decode(r: &mut Reader) -> Result<Self>;

    fn to_bytes(&self) -> Vec<u8> {
        let mut w = Writer::new();
        self.encode(&mut w);
        w.into_bytes()
    }
    fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let mut r = Reader::new(bytes);
        let message = Self::decode(&mut r)?;
        r.finish()?;
        Ok(message)
    }
}

/// A message with no body (base decoder `0x615010`, or a wrapper decoder that
/// reads nothing, such as 29997's `0x6efdd0`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Fieldless<const ID: u16>;

impl<const ID: u16> Message for Fieldless<ID> {
    const TYPE: u16 = ID;
    fn encode(&self, _: &mut Writer) {}
    fn decode(_: &mut Reader) -> Result<Self> {
        Ok(Self)
    }
}

/// Client → server after LoginOk; empty body (ctor `0xdc646`).
/// : mode 1 (own farm) entered, not a request requiring a fresh snapshot.
pub type PostLoginReady = Fieldless<10366>;

/// : empty friend-list request, unrelated to the current farm mode.
pub type FriendListRequest = Fieldless<19838>;

/// Server → client; wrapper decoder reads nothing, handler sets the game
/// singleton's ready flag (`0x5522c8` → `0x1bb36c(singleton, 0)`).
pub type SessionReady = Fieldless<29997>;
