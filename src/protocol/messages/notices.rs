//! Notices and server-initiated disconnects.
use anyhow::{Result, ensure};

use super::Message;
use crate::protocol::stream::{Reader, Writer};

/// 20415: maintenance countdown in seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MaintenanceWarning(pub u32);

impl Message for MaintenanceWarning {
    const TYPE: u16 = 20415;
    fn encode(&self, w: &mut Writer) {
        w.int(self.0);
    }
    fn decode(r: &mut Reader) -> Result<Self> {
        let seconds = r.int()?;
        ensure!(
            seconds <= i32::MAX as u32,
            "maintenance seconds exceed int32"
        );
        Ok(Self(seconds))
    }
}

/// 22220: only kinds 0 and 1 have been observed to be safe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatSilenceNotice {
    None,
    Silenced,
}

impl Message for ChatSilenceNotice {
    const TYPE: u16 = 22220;
    fn encode(&self, w: &mut Writer) {
        w.vint(u32::from(*self == Self::Silenced));
    }
    fn decode(r: &mut Reader) -> Result<Self> {
        match r.vint()? {
            0 => Ok(Self::None),
            1 => Ok(Self::Silenced),
            kind => anyhow::bail!("unsupported chat silence notice kind {kind}"),
        }
    }
}

/// 20103 (decoder `0x213844`, object 0x54 bytes, handler `0x550839`).
/// The handler forces world phase 3 and dispatches on `kind`: 1–18 have
/// dedicated arms (jump table at `0x861de8`); 3–6 and out-of-range kinds call
/// the generic error dialog `0x6a7be2(game, 4, text(kind))`. `message`
/// (`+0x40`) is the string the handler takes for kinds 8–10.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusNotice {
    pub kind: u32,
    /// `+0x3c`; role unknown.
    pub text: Option<String>,
    /// `+0x40`.
    pub message: Option<String>,
    /// Optional trailing block (read only while bytes remain).
    pub extra_int: u32,
    pub flag: bool,
    pub extra_text: Option<String>,
    /// Two VInts read unconditionally at the end (`+0x4c`, `+0x50`).
    pub tail: [u32; 2],
}

impl StatusNotice {
    pub fn new(kind: u32, message: &str) -> Self {
        Self {
            kind,
            text: None,
            message: Some(message.into()),
            extra_int: 0,
            flag: false,
            extra_text: None,
            tail: [0, 0],
        }
    }
}

impl Message for StatusNotice {
    const TYPE: u16 = 20103;
    fn encode(&self, w: &mut Writer) {
        let opt = |w: &mut Writer, s: &Option<String>| match s {
            Some(s) => {
                w.string(s);
            }
            None => {
                w.int(u32::MAX);
            }
        };
        w.int(self.kind);
        opt(w, &self.text);
        opt(w, &self.message);
        w.int(self.extra_int).bool(self.flag);
        opt(w, &self.extra_text);
        w.vint(self.tail[0]).vint(self.tail[1]);
    }
    fn decode(r: &mut Reader) -> Result<Self> {
        let kind = r.int()?;
        let text = r.string()?;
        let message = r.string()?;
        let extra_int = if r.is_empty() { 0 } else { r.int()? };
        let flag = !r.is_empty() && r.bool()?;
        let extra_text = if r.is_empty() { None } else { r.string()? };
        Ok(Self {
            kind,
            text,
            message,
            extra_int,
            flag,
            extra_text,
            tail: [r.vint()?, r.vint()?],
        })
    }
}

/// 25892: server-initiated disconnect. Decoder `0x2bd160` reads one BE32
/// reason into `msg+0x34` and nothing else, based on x86 library analysis.
/// Live: reason 1 shows "Connection lost — Another device is connecting to
/// this farm." (popup 13); reason 0 and an empty body show nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OtherDeviceConnected {
    pub reason: u32,
}

impl Message for OtherDeviceConnected {
    const TYPE: u16 = 25892;
    fn encode(&self, w: &mut Writer) {
        w.int(self.reason);
    }
    fn decode(r: &mut Reader) -> Result<Self> {
        Ok(Self { reason: r.int()? })
    }
}
