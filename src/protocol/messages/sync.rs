//! Small replies that release the client's home and world loading.
use anyhow::{Result, ensure};

use super::Message;
use crate::protocol::stream::{Reader, Writer};

/// 23549: home/world sync reply to the 13447 request (decoder `0x588992`,
/// handler `0x550d76` sets `world+0x230 = 2`; its install step requires
/// `world+0x234 == 2`, i.e. a prior 22151). Spec: `HOME_PROTOCOL.md` §2.
/// Only empty lists are encoded: the list-element layout differs between
/// GLM reports (2 VInts vs BE32,BE32,VInt), so it is not guessed here.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HomeSync {
    /// Trailing VInt (`+0x34`).
    pub trailing: u32,
}

impl Message for HomeSync {
    const TYPE: u16 = 23549;
    fn encode(&self, w: &mut Writer) {
        w.vint(0).vint(0).vint(0).vint(self.trailing);
    }
    fn decode(r: &mut Reader) -> Result<Self> {
        for _ in 0..3 {
            ensure!(r.vint()? == 0, "list decoding not implemented");
        }
        Ok(Self {
            trailing: r.vint()?,
        })
    }
}

/// 20062: reply to 17274 (sets `world+0x238 = 2`; harmless, optional).
/// `home-reply-22151-20062.md`: VInt, boxed pair (2 x BE32), VInt count.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OptionalIdsReply;

impl Message for OptionalIdsReply {
    const TYPE: u16 = 20062;
    fn encode(&self, w: &mut Writer) {
        w.vint(0).int(0).int(0).vint(0);
    }
    fn decode(r: &mut Reader) -> Result<Self> {
        r.vint()?;
        r.long()?;
        ensure!(r.vint()? == 0, "list decoding not implemented");
        Ok(Self)
    }
}

/// 29637: account/home summary via listener B (decoder `0x6e04c8`).
/// Only GLM's byte-exact all-zero minimal body (14 bytes,
/// `home-29637-spec.md` §2) is supported.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AccountSummary;

impl Message for AccountSummary {
    const TYPE: u16 = 29637;
    fn encode(&self, w: &mut Writer) {
        w.raw(&[0; 14]);
    }
    fn decode(r: &mut Reader) -> Result<Self> {
        ensure!(r.raw(14)? == [0; 14], "only the minimal body is supported");
        Ok(Self)
    }
}

/// 22151: reply to the fieldless 19336 request (decoder `0x658350`, handler
/// `0x54fc84` sets `world+0x234 = 2`). Wire: VInt count (list `+0x3c`),
/// VInt count (list `+0x40`), VInt `+0x38`, string `+0x34` (reader
/// `0x146220`, live-verified as int length + bytes). Lists stay empty.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PingReply {
    pub value: u32,
    pub text: Option<String>,
}

impl Message for PingReply {
    const TYPE: u16 = 22151;
    fn encode(&self, w: &mut Writer) {
        w.vint(0).vint(0).vint(self.value);
        match &self.text {
            Some(text) => w.string(text),
            None => w.int(u32::MAX),
        };
    }
    fn decode(r: &mut Reader) -> Result<Self> {
        ensure!(
            r.vint()? == 0 && r.vint()? == 0,
            "list decoding not implemented"
        );
        Ok(Self {
            value: r.vint()?,
            text: r.string()?,
        })
    }
}

/// 25491: farm/home entity batch via listener B (decoder `0x71382a`).
/// Three VInts then a VInt entity count; entities are not implemented, so
/// only the empty batch (`HOME_PROTOCOL.md` §3 minimal payload) is encoded.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EntityBatch {
    pub header: [u32; 3],
}

impl Message for EntityBatch {
    const TYPE: u16 = 25491;
    fn encode(&self, w: &mut Writer) {
        for v in self.header {
            w.vint(v);
        }
        w.vint(0);
    }
    fn decode(r: &mut Reader) -> Result<Self> {
        let header = [r.vint()?, r.vint()?, r.vint()?];
        ensure!(r.vint()? == 0, "entity decoding not implemented");
        Ok(Self { header })
    }
}
