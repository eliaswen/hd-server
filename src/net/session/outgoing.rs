//! Server messages in plaintext, and the text form used by command-line rules.
use anyhow::{Context, Result, ensure};

use crate::protocol::{
    Message,
    messages::{
        AccountSummary, ChatSilenceNotice, EntityBatch, FruitTreeReviveStarted, FruitTreeRevived,
        HomeSync, MaintenanceWarning, OptionalIdsReply, OtherDeviceConnected, OwnHomeData,
        OwnStandSold, PingReply, RoadsidePurchaseResult, RoadsideStandRefill, RoadsideStandSold,
        SessionReady, StatusNotice,
    },
};

/// A plaintext server message to send during or after the login handshake.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outgoing {
    pub msg_type: u16,
    pub body: Vec<u8>,
    /// Debugging aid: flip a tag bit so the client must reject the frame.
    pub corrupt: bool,
}

impl Outgoing {
    pub fn new<M: Message>(message: &M) -> Self {
        Self {
            msg_type: M::TYPE,
            body: message.to_bytes(),
            corrupt: false,
        }
    }

    /// Parses `TYPE`, `TYPE:HEXBODY`, `TYPE@FILE` (plaintext body from a
    /// file), a minimal typed message by name
    /// (`session-ready`, `ping-reply`, `home-sync`, `entity-batch`,
    /// `optional-ids-reply`, `account-summary`, `own-home`), `notice:KIND:TEXT`
    /// (20103), `disconnect:REASON` (25892), `maintenance:SECONDS` (20415),
    /// `chat-silence` (22220), or `AREA@HOME_JSON` for a fishing/town snapshot.
    /// A trailing `!` corrupts the auth tag.
    pub fn parse(spec: &str) -> Result<Self> {
        let (spec, corrupt) = match spec.strip_suffix('!') {
            Some(rest) => (rest, true),
            None => (spec, false),
        };
        let named = match spec {
            "session-ready" => Some(Self::new(&SessionReady::default())),
            "ping-reply" => Some(Self::new(&PingReply::default())),
            "home-sync" => Some(Self::new(&HomeSync::default())),
            "own-home" => Some(Self::new(&OwnHomeData::default())),
            "entity-batch" => Some(Self::new(&EntityBatch::default())),
            "optional-ids-reply" => Some(Self::new(&OptionalIdsReply)),
            "account-summary" => Some(Self::new(&AccountSummary)),
            _ => None,
        };
        if let Some(out) = named {
            return Ok(Self { corrupt, ..out });
        }
        if spec == "chat-silence" {
            return Ok(Self {
                corrupt,
                ..Self::new(&ChatSilenceNotice::Silenced)
            });
        }
        if let Some(seconds) = spec.strip_prefix("maintenance:") {
            let message = MaintenanceWarning(seconds.parse().context("maintenance seconds")?);
            let out = Self::new(&message);
            out.validate_body()?;
            return Ok(Self { corrupt, ..out });
        }
        if let Some((area, path)) = spec.split_once('@') {
            if let Some(area) = AreaSnapshot::from_name(area) {
                let home = crate::game::home::HomeData::load(std::path::Path::new(path))?;
                return Ok(Self {
                    corrupt,
                    ..area.snapshot(home)
                });
            }
        }
        if let Some(reason) = spec.strip_prefix("disconnect:") {
            let message = OtherDeviceConnected {
                reason: reason.parse().context("disconnect reason")?,
            };
            return Ok(Self {
                corrupt,
                ..Self::new(&message)
            });
        }
        if let Some(rest) = spec.strip_prefix("notice:") {
            let (kind, text) = rest.split_once(':').unwrap_or((rest, ""));
            let notice = StatusNotice::new(kind.parse().context("notice kind")?, text);
            return Ok(Self {
                corrupt,
                ..Self::new(&notice)
            });
        }
        if let Some((ty, path)) = spec.split_once('@') {
            let msg_type: u16 = ty.trim().parse().context("message type")?;
            let body = std::fs::read(path).with_context(|| format!("reading body {path}"))?;
            let out = Self {
                msg_type,
                body,
                corrupt,
            };
            out.validate_body()?;
            return Ok(out);
        }
        let (ty, hex) = spec.split_once(':').unwrap_or((spec, ""));
        let msg_type: u16 = ty.trim().parse().context("message type")?;
        ensure!(hex.len() % 2 == 0, "hex body must have an even length");
        let body = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16))
            .collect::<Result<_, _>>()
            .context("hex body")?;
        let out = Self {
            msg_type,
            body,
            corrupt,
        };
        out.validate_body()?;
        Ok(out)
    }

    fn validate_body(&self) -> Result<()> {
        match self.msg_type {
            ChatSilenceNotice::TYPE => {
                ChatSilenceNotice::from_bytes(&self.body)?;
            }
            MaintenanceWarning::TYPE => {
                MaintenanceWarning::from_bytes(&self.body)?;
            }
            OwnStandSold::TYPE => { OwnStandSold::from_bytes(&self.body)?; }
            RoadsideStandSold::TYPE => { RoadsideStandSold::from_bytes(&self.body)?; }
            RoadsideStandRefill::TYPE => { RoadsideStandRefill::from_bytes(&self.body)?; }
            RoadsidePurchaseResult::TYPE => { RoadsidePurchaseResult::from_bytes(&self.body)?; }
            FruitTreeRevived::TYPE => {
                FruitTreeRevived::from_bytes(&self.body)?;
            }
            FruitTreeReviveStarted::TYPE => {
                FruitTreeReviveStarted::from_bytes(&self.body)?;
            }
            _ => {}
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub(super) enum AreaSnapshot {
    OwnFishing = 22852,
    OtherFishing = 28185,
    OwnTown = 26650,
    OtherTown = 26359,
    AiTown = 28557,
}

impl AreaSnapshot {
    fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "own-fishing" => Self::OwnFishing,
            "other-fishing" => Self::OtherFishing,
            "own-town" => Self::OwnTown,
            "other-town" => Self::OtherTown,
            "ai-town" => Self::AiTown,
            _ => return None,
        })
    }

    pub(super) fn snapshot(self, home: crate::game::home::HomeData) -> Outgoing {
        // The area's blobs come from the provided file. The message ID selects
        // the scene and the corresponding own/other avatar decoder.
        let body = match self {
            Self::OtherFishing | Self::OtherTown => crate::protocol::messages::OtherHomeData {
                owner: OwnHomeData { clock: home.clock, ..Default::default() },
                visitor: OwnHomeData::default(),
                blobs: home.blobs(),
            }
            .to_bytes(),
            Self::AiTown => crate::protocol::messages::AiTownData {
                home: home.message(),
            }
            .to_bytes(),
            Self::OwnFishing | Self::OwnTown => home.message().to_bytes(),
        };
        Outgoing {
            msg_type: self as u16,
            body,
            corrupt: false,
        }
    }
}
