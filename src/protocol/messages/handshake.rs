//! Client/server hello and the login response.
use anyhow::{Result, ensure};

use super::Message;
use crate::protocol::stream::{Reader, Writer};

/// 10100, cleartext. Layout from static analysis of the x86 game library and
/// live observations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientHello {
    pub protocol: u32,
    pub key_version: u32,
    pub major: u32,
    pub minor: u32,
    pub build: u32,
    /// SHA-1 over the per-file hashes in `assets/fingerprint.json` (its
    /// top-level `"sha"` field): identifies the client's asset set.
    pub fingerprint: String,
    /// Two trailing ints, both 2 in every capture; meaning unknown.
    pub unknown: [u32; 2],
}

impl ClientHello {
    pub const SUPPORTED: (u32, u32, u32, u32, u32) = (3, 14, 1, 43, 150);
    pub fn check_supported(&self) -> Result<()> {
        let got = (
            self.protocol,
            self.key_version,
            self.major,
            self.minor,
            self.build,
        );
        ensure!(
            got == Self::SUPPORTED,
            "unsupported ClientHello {got:?}; expected Hay Day 1.43.150 protocol 3/key 14"
        );
        Ok(())
    }
}

impl Message for ClientHello {
    const TYPE: u16 = 10100;
    fn encode(&self, w: &mut Writer) {
        w.int(self.protocol)
            .int(self.key_version)
            .int(self.major)
            .int(self.minor)
            .int(self.build)
            .string(&self.fingerprint)
            .int(self.unknown[0])
            .int(self.unknown[1]);
    }
    fn decode(r: &mut Reader) -> Result<Self> {
        Ok(Self {
            protocol: r.int()?,
            key_version: r.int()?,
            major: r.int()?,
            minor: r.int()?,
            build: r.int()?,
            fingerprint: r.string()?.unwrap_or_default(),
            unknown: [r.int()?, r.int()?],
        })
    }
}

/// 20100, cleartext. Decoder `0x0f1a70`: length-prefixed session challenge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerHello {
    pub challenge: [u8; 24],
}

impl Message for ServerHello {
    const TYPE: u16 = 20100;
    fn encode(&self, w: &mut Writer) {
        w.bytes(&self.challenge);
    }
    fn decode(r: &mut Reader) -> Result<Self> {
        let bytes = r.bytes()?.unwrap_or_default();
        Ok(Self {
            challenge: bytes
                .try_into()
                .map_err(|_| anyhow::anyhow!("challenge must be 24 bytes"))?,
        })
    }
}

/// How LoginOk ends after the field-17 vector (RECONCILIATION.md §3.3/§5).
/// The handler's only data-sized allocation reads the field-18 box
/// (`msg+0x78`, `0x55302e -> 0x1aa91c`), the suspected `bad_alloc` source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LoginOkTail {
    /// `int 0` + bits `00 00`: byte-identical to the first accepted body.
    #[default]
    Legacy,
    /// End after the vector count; the decoder's EOF guard skips 18–20.
    Trimmed,
    /// A real boxed blob `00000004 00000000`, no trailing bits.
    Boxed,
}

impl std::str::FromStr for LoginOkTail {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        Ok(match s {
            "legacy" => Self::Legacy,
            "trimmed" => Self::Trimmed,
            "boxed" => Self::Boxed,
            _ => anyhow::bail!("expected legacy, trimmed or boxed"),
        })
    }
}

/// 29501 body (decoder `0x2021fe`). Native layout per RECONCILIATION.md
/// §3.3: 4 VInt, bit, 2 x int64, 8 strings (the last two capped at 50
/// bytes), u32 (field 16), `vector<u32>` (field 17, VInt count; only empty
/// supported), optional boxed blob (18) and two optional bits (19–20).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginOk {
    /// Four leading VInts; `1, 43, 150, 0` is accepted (version-like).
    pub leading: [u32; 4],
    pub flag: bool,
    pub account_id: u64,
    pub home_id: u64,
    pub server_time: String,
    pub created_time: String,
    pub pass_token: String,
    /// Four strings between the token and country (social IDs etc.); unmapped.
    pub social: [String; 4],
    pub country: String,
    /// Field 16, a bare u32 (previously mis-modelled as an empty string).
    pub field16: u32,
    pub tail: LoginOkTail,
}

impl LoginOk {
    pub fn development(account_id: u64, pass_token: &str) -> Self {
        Self {
            leading: [1, 43, 150, 0],
            flag: false,
            account_id,
            home_id: account_id,
            server_time: chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
            created_time: "2026-11-20T00:00:00Z".into(),
            pass_token: pass_token.into(),
            social: Default::default(),
            country: "FR".into(),
            field16: 0,
            tail: LoginOkTail::Legacy,
        }
    }
}

impl Message for LoginOk {
    const TYPE: u16 = 29501;
    fn encode(&self, w: &mut Writer) {
        for v in self.leading {
            w.vint(v);
        }
        w.bool(self.flag)
            .long(self.account_id)
            .long(self.home_id)
            .string(&self.server_time)
            .string(&self.created_time)
            .string(&self.pass_token);
        for s in &self.social {
            w.string(s);
        }
        w.string(&self.country).int(self.field16);
        w.vint(0); // field 17: empty vector<u32>
        match self.tail {
            LoginOkTail::Legacy => {
                w.int(0).raw(&[0, 0]);
            }
            LoginOkTail::Trimmed => {}
            LoginOkTail::Boxed => {
                w.bytes(&[0; 4]);
            }
        }
    }
    fn decode(r: &mut Reader) -> Result<Self> {
        let s = |r: &mut Reader| -> Result<String> { Ok(r.string()?.unwrap_or_default()) };
        let leading = [r.vint()?, r.vint()?, r.vint()?, r.vint()?];
        let flag = r.bool()?;
        let account_id = r.long()?;
        let home_id = r.long()?;
        let server_time = s(r)?;
        let created_time = s(r)?;
        let pass_token = s(r)?;
        let social = [s(r)?, s(r)?, s(r)?, s(r)?];
        let country = s(r)?;
        let field16 = r.int()?;
        ensure!(r.vint()? == 0, "field-17 elements not supported");
        let tail = if r.is_empty() {
            LoginOkTail::Trimmed
        } else {
            match r.bytes()? {
                Some([]) => {
                    ensure!(r.raw(2)? == [0, 0], "unsupported trailing bits");
                    LoginOkTail::Legacy
                }
                Some(b) if b == [0; 4] => LoginOkTail::Boxed,
                _ => anyhow::bail!("unsupported field-18 blob"),
            }
        };
        Ok(Self {
            leading,
            flag,
            account_id,
            home_id,
            server_time,
            created_time,
            pass_token,
            social,
            country,
            field16,
            tail,
        })
    }
}
