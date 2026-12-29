//! Farm names, friend lists and visits.
use anyhow::{Context, Result, bail, ensure};

use super::Message;
use crate::protocol::stream::{Reader, Writer};

/// 11489: requested farm name. The client enforces neither emptiness nor
/// `MaxFarmNameLength`, so [`ChangeHomeName::validate`] does that.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeHomeName(pub String);

/// `MaxFarmNameLength` in game_config.csv.
pub const MAX_FARM_NAME_CHARS: usize = 25;

impl ChangeHomeName {
    /// The name to store, trimmed, or `None` when it must be rejected.
    pub fn validate(&self) -> Option<String> {
        let name = self.0.trim();
        (!name.is_empty()
            && name.chars().count() <= MAX_FARM_NAME_CHARS
            && !name.chars().any(char::is_control))
        .then(|| name.to_owned())
    }
}

impl Message for ChangeHomeName {
    const TYPE: u16 = 11489;
    fn encode(&self, w: &mut Writer) {
        w.string(&self.0);
    }
    fn decode(r: &mut Reader) -> Result<Self> {
        Ok(Self(r.string()?.context("missing farm name")?))
    }
}

/// The names of a player's saved layouts in one context mode: 1 on the farm.
/// 10987 changes them, and 23631 answers the request for them (11923).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutNames {
    pub names: Vec<String>,
    pub mode: u32,
}

/// The client has five layout slots.
pub const LAYOUT_SLOTS: usize = 5;

impl LayoutNames {
    /// Whether every name can be stored. Unnamed layouts have empty names.
    pub fn valid(&self) -> bool {
        self.names.len() == LAYOUT_SLOTS && self.names.iter().all(|name| {
            name.chars().count() <= MAX_LAYOUT_NAME_CHARS && !name.chars().any(char::is_control)
        })
    }

    fn write(&self, w: &mut Writer) {
        w.vint(self.names.len() as u32);
        for name in &self.names { w.string(name); }
        w.vint(self.mode);
    }

    fn read(r: &mut Reader) -> Result<Self> {
        let count = r.vint()? as usize;
        ensure!(count == LAYOUT_SLOTS, "expected {LAYOUT_SLOTS} layout names, got {count}");
        let names = (0..count).map(|_| Ok(r.string()?.unwrap_or_default())).collect::<Result<_>>()?;
        Ok(Self { names, mode: r.vint()? })
    }
}

/// `MaxLayoutNameLength` in game_config.csv.
pub const MAX_LAYOUT_NAME_CHARS: usize = 25;

/// 10987: the player renamed a layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeLayoutNames(pub LayoutNames);

impl Message for ChangeLayoutNames {
    const TYPE: u16 = 10987;
    fn encode(&self, w: &mut Writer) { self.0.write(w); }
    fn decode(r: &mut Reader) -> Result<Self> { LayoutNames::read(r).map(Self) }
}

/// 11923: the player opened the layout list of this context mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenLayoutSlots(pub u32);

impl Message for OpenLayoutSlots {
    const TYPE: u16 = 11923;
    fn encode(&self, w: &mut Writer) { w.vint(self.0); }
    fn decode(r: &mut Reader) -> Result<Self> { Ok(Self(r.vint()?)) }
}

/// 23631: the saved names. The client ignores those of another mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutNameList(pub LayoutNames);

impl Message for LayoutNameList {
    const TYPE: u16 = 23631;
    fn encode(&self, w: &mut Writer) { self.0.write(w); }
    fn decode(r: &mut Reader) -> Result<Self> { LayoutNames::read(r).map(Self) }
}

/// 19797: an own-farm pet name and the pet's instance ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditPetName {
    pub name: String,
    pub instance: u32,
}

impl Message for EditPetName {
    const TYPE: u16 = 19797;

    fn encode(&self, w: &mut Writer) {
        w.string(&self.name).int(self.instance);
    }

    fn decode(r: &mut Reader) -> Result<Self> {
        let len = r.int()?;
        ensure!(len <= 1000, "pet name exceeds wire limit");
        let name = std::str::from_utf8(r.raw(len as usize)?)?.to_owned();
        Ok(Self { name, instance: r.int()? })
    }
}

/// 28430 delivers the name result as server command 245.
pub(crate) fn pet_name_result(instance: u32, name: &str, success: bool, command: u32) -> crate::net::session::Outgoing {
    let mut w = Writer::new();
    w.vint(245).int(instance).string(name).bool(success).vint(command).vint(0);
    crate::net::session::Outgoing { msg_type: 28430, body: w.into_bytes(), corrupt: false }
}

/// 21608: ChangeHomeNameResponseMessage, one VInt result code (decoder 0x1D7F26).
/// On success the client commits its pending name to avatar +0x10.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeHomeNameResponse {
    Failed = 0,
    Ok = 1,
    BadWord = 2,
}

impl Message for ChangeHomeNameResponse {
    const TYPE: u16 = 21608;
    fn encode(&self, w: &mut Writer) {
        w.vint(*self as u32);
    }
    fn decode(r: &mut Reader) -> Result<Self> {
        Ok(match r.vint()? {
            0 => Self::Failed,
            1 => Self::Ok,
            2 => Self::BadWord,
            code => bail!("unknown ChangeHomeNameResponse code {code}"),
        })
    }
}

/// The captured friend-ID list shared by 14690 and 17887.
#[derive(Debug, PartialEq, Eq)]
pub enum FriendIdReport {
    WithLanguage {
        ids: Vec<u64>,
        language: Option<String>,
    },
    WithFlag {
        ids: Vec<u64>,
        flag: bool,
        trailing_id: u64,
    },
}

impl FriendIdReport {
    pub fn decode(kind: u16, body: &[u8]) -> Result<Self> {
        let mut r = Reader::new(body);
        let count = usize::try_from(r.vint()?)?;
        let size = count
            .checked_mul(8)
            .context("friend ID list size overflow")?;
        let ids = r
            .raw(size)?
            .as_chunks::<8>()
            .0
            .iter()
            .map(|&id| u64::from_be_bytes(id))
            .collect();
        let report = match kind {
            14690 => Self::WithLanguage {
                ids,
                language: r.string()?,
            },
            17887 => Self::WithFlag {
                ids,
                flag: r.bool()?,
                trailing_id: r.long()?,
            },
            _ => anyhow::bail!("unsupported friend ID report {kind}"),
        };
        r.finish()?;
        Ok(report)
    }
}

/// Observed mode 2 visit: selector, then BE32 high/low account ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisitPlayer {
    pub selector: u32,
    pub target_account_id: u64,
}

impl Message for VisitPlayer {
    const TYPE: u16 = 18485;
    fn encode(&self, w: &mut Writer) {
        w.vint(self.selector).long(self.target_account_id);
    }
    fn decode(r: &mut Reader) -> Result<Self> {
        Ok(Self {
            selector: r.vint()?,
            target_account_id: r.long()?,
        })
    }
}

/// FriendEntry numeric fields are level, picture metadata, state, and block timestamp.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FriendEntry {
    pub id: u64,
    pub name: String,
    #[serde(default)]
    pub facebook_id: Option<String>,
    #[serde(default)]
    pub gamecenter_id: Option<String>,
    pub values: [u32; 4],
}

impl FriendEntry {
    pub(crate) fn encode(&self, w: &mut Writer) {
        w.long(self.id).string(&self.name);
        for value in [&self.facebook_id, &self.gamecenter_id] {
            match value {
                Some(value) => w.string(value),
                None => w.int(u32::MAX),
            };
        }
        for value in self.values {
            w.vint(value);
        }
    }
}

/// Non-null following list, including the default empty form.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FriendList(pub Vec<FriendEntry>);

impl Message for FriendList {
    const TYPE: u16 = 26656;
    fn encode(&self, w: &mut Writer) {
        w.vint(self.0.len() as u32);
        for entry in &self.0 {
            entry.encode(w);
        }
    }
    fn decode(r: &mut Reader) -> Result<Self> {
        let count = r.vint()?;
        ensure!(count <= 10000, "friend list too large");
        let mut entries = Vec::new();
        for _ in 0..count {
            entries.push(FriendEntry {
                id: r.long()?,
                name: r.string()?.context("friend name is null")?,
                facebook_id: r.string()?,
                gamecenter_id: r.string()?,
                values: [r.vint()?, r.vint()?, r.vint()?, r.vint()?],
            });
        }
        Ok(Self(entries))
    }
}

/// Decoder at 0x186306: VInt count followed by FriendEntry records. Only the
/// confirmed empty list is modeled; whether it leaves Greg in the UI is untested.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EmptyFriendList;

impl Message for EmptyFriendList {
    const TYPE: u16 = 26656;
    fn encode(&self, w: &mut Writer) {
        w.vint(0);
    }
    fn decode(r: &mut Reader) -> Result<Self> {
        ensure!(r.vint()? == 0, "only an empty friend list is supported");
        Ok(Self)
    }
}
