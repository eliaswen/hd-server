//! Home snapshots: the own farm, Greg's farm and visited players.
use std::collections::BTreeMap;

use anyhow::{Result, ensure};
use serde_json::{Value, json};

use super::{Message, RoadsideStand, blobs::*};
use crate::protocol::stream::{Reader, Writer};

// These offsets describe the observed client layout. Variable-length
// preceding fields or vector elements would move subsequent fields.
// First map boundary measured at 0x61e34c for the original minimal message.
pub(super) const OWN_HOME_STATS_OFFSET: usize = 365;

const OWN_HOME_LETTERS: usize = 370;

pub(super) const OWN_HOME_AVATAR_VECTOR_OFFSET: usize = 372;

const OWN_HOME_TRUCK_HELP: usize = OWN_HOME_AVATAR_VECTOR_OFFSET + 5;

// Layout helpers derive bitset positions from the fixed phase-B arrays instead
// of treating 26017 bytes as a hand-maintained blob.
const OWN_HOME_AVATAR_START: usize = 24;

/// BE32 length of the avatar's farm-name string (avatar +0x10, read at
/// 0x446ab8). The prefix models it as a 4-byte null-or-empty placeholder; a
/// real name is spliced in on the wire. Null (`ffffffff`) keeps the NameFarm
/// tutorial step (3600017) pending; any non-null string completes it.
const OWN_HOME_NAME_OFFSET: usize = 4;

pub(super) fn own_home_bitset_offset(kind: u32) -> usize {
    let mut offset = OWN_HOME_AVATAR_START;
    for (t, _, _, _, count) in crate::game::starter::layout() {
        if *t == kind {
            return offset;
        }
        offset += count * 4;
    }
    panic!("type missing from avatar layout: {kind}");
}

/// Byte offset of the required presence flag in the otherwise opaque prefix.
const OWN_HOME_PRESENCE_OFFSET: usize = 395;

pub(super) const OWN_HOME_PREFIX: [u8; 411] = {
    let mut prefix = [0; 411];
    prefix[OWN_HOME_PRESENCE_OFFSET] = 1;
    prefix
};

/// 26017: own-home data. The 411-byte prefix and A/B = {}, C = the minimal
/// 85 x 71 empty tile map were verified to load a farm on the real client.
/// In this empty-vector layout the prefix contains a VInt clock, a 408-byte avatar
/// and a 2-byte optional element. The first sparse stats map is modeled; other
/// prefix fields remain opaque. The original byte 395 presence bit is retained
/// in the suffix, which moves as the map grows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnHomeData {
    /// Farm clock in seconds (0x54f5b0 to 0x1317de). The client derives days
    /// and hours from it and seeds its world RNG with it.
    pub clock: u32,
    pub account_id: u64,
    pub second_id: u64,
    pub unlocked: BTreeMap<u32, Vec<u32>>,
    /// First sparse map in avatar+0x1c: count followed by VInt ID/value pairs.
    /// Sorted IDs make output deterministic; unrelated entries are retained.
    pub avatar_stats: BTreeMap<u32, u32>,
    /// Farm helper item maps 1 and 2, following the ordinary inventory.
    pub helper_inventory: [BTreeMap<u32, u32>; 2],
    pub roadside_stands: Vec<RoadsideStand>,
    pub neighborhood: Option<crate::protocol::neighborhood::AvatarNeighborhood>,
    pub letters: Vec<crate::protocol::letters::Letter>,
    pub derby: Option<DerbyAvatar>,
    /// Row unlock bitmap for fields.csv data type 4.
    pub fields_unlocked: u32,
    /// Six fixed-width BE32 words for tutorial data type 36.
    pub tutorial_words: [u32; 6],
    /// Farm name; `None` is sent as a null string.
    pub farm_name: Option<String>,
    /// Boat value, scope, crate and optional helper.
    pub boat_help: Vec<(i32, u32, u32, Option<u64>)>,
    /// Optional helper, request ID, scope and trailing flag.
    pub truck_help: Vec<(Option<u64>, i32, u32, bool)>,
    pub blobs: [Value; 3],
}

impl Default for OwnHomeData {
    fn default() -> Self {
        Self {
            clock: 0,
            account_id: 0,
            second_id: 0,
            unlocked: BTreeMap::new(),
            avatar_stats: BTreeMap::new(),
            helper_inventory: Default::default(),
            roadside_stands: Vec::new(),
            neighborhood: None,
            letters: Vec::new(),
            derby: None,
            fields_unlocked: 3,
            tutorial_words: [0; 6],
            farm_name: None,
            boat_help: Vec::new(),
            truck_help: Vec::new(),
            blobs: [
                json!({}),
                json!({}),
                json!({
                    "TileMapWidth": 85, "TileMapHeight": 71,
                    "ObjectVersion": 2, "Objects": [],
                }),
            ],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DerbyAvatar {
    pub current: Option<u64>,
    pub previous: Option<u64>,
    pub values: [i32; 14],
    pub extra: [i32; 4],
}

impl DerbyAvatar {
    pub(crate) fn new(league: i32) -> Self {
        Self {
            current: None, previous: None,
            values: [0, 0, 0, 0, 0, 0, 0, 0, 0, -1, -1, 0, -1, league],
            extra: [0; 4],
        }
    }

    fn encode(&self, w: &mut Writer, tail: &[u8]) {
        w.u8(tail[0]);
        if let Some(id) = self.current {
            w.bool(true).long(id).bool(self.previous.is_some());
        } else {
            w.u8(u8::from(self.previous.is_some()) << 1);
        }
        if let Some(id) = self.previous { w.long(id); }
        for value in self.values { w.signed_vint(value); }
        w.raw(&tail[16..27]);
        for value in self.extra { w.signed_vint(value); }
        w.raw(&tail[31..]);
    }

    fn decode(r: &mut Reader<'_>, tail: &[u8]) -> Result<Option<Self>> {
        ensure!(r.u8()? == tail[0], "unsupported avatar list");
        let flags = r.u8()?;
        let (current, previous) = if flags & 1 != 0 {
            let current = r.long()?;
            (Some(current), if r.bool()? { Some(r.long()?) } else { None })
        } else {
            (None, if flags & 2 != 0 { Some(r.long()?) } else { None })
        };
        let mut values = [0; 14];
        for value in &mut values { *value = r.signed_vint()?; }
        ensure!(r.raw(11)? == &tail[16..27], "unexpected avatar prefix event block");
        let mut extra = [0; 4];
        for value in &mut extra { *value = r.signed_vint()?; }
        ensure!(r.raw(tail.len() - 31)? == &tail[31..], "unexpected avatar prefix trailer");
        Ok((current.is_some() || previous.is_some() || values != [0; 14] || extra != [0; 4])
            .then_some(Self { current, previous, values, extra }))
    }
}

impl OwnHomeData {
    fn encode_avatar(&self, w: &mut Writer, player: bool) {
        let mut prefix = OWN_HOME_PREFIX;
        let mut offset = OWN_HOME_AVATAR_START;
        for (kind, _, _, _, count) in crate::game::starter::layout() {
            if let Some(words) = self.unlocked.get(kind) {
                assert_eq!(words.len(), *count);
                for (i, word) in words.iter().enumerate() {
                    prefix[offset + i * 4..offset + i * 4 + 4].copy_from_slice(&word.to_be_bytes());
                }
            }
            offset += count * 4;
        }
        prefix[own_home_bitset_offset(4)..own_home_bitset_offset(4) + 4]
            .copy_from_slice(&self.fields_unlocked.to_be_bytes());
        for (index, word) in self.tutorial_words.iter().enumerate() {
            let start = own_home_bitset_offset(36) + index * 4;
            prefix[start..start + 4].copy_from_slice(&word.to_be_bytes());
        }
        w.raw(&prefix[1..OWN_HOME_NAME_OFFSET]);
        match &self.farm_name {
            Some(name) => w.string(name),
            None => w.int(u32::MAX),
        };
        w.long(self.account_id).long(self.second_id);
        w.raw(&prefix[OWN_HOME_AVATAR_START..OWN_HOME_STATS_OFFSET]);
        write_avatar_stats(w, &self.avatar_stats);
        for inventory in &self.helper_inventory {
            write_avatar_stats(w, inventory);
        }
        w.vint(self.roadside_stands.len() as u32);
        for stand in &self.roadside_stands {
            stand.encode(w);
        }
        w.bool(self.neighborhood.is_some());
        if let Some(neighborhood) = &self.neighborhood { neighborhood.encode(w); }
        crate::protocol::letters::encode(w, &self.letters);
        w.raw(&prefix[OWN_HOME_LETTERS + 1..OWN_HOME_AVATAR_VECTOR_OFFSET])
            .vint(self.boat_help.len() as u32);
        for &(value, scope, index, helper) in &self.boat_help {
            w.signed_vint(value).vint(scope).vint(index).bool(helper.is_some());
            if let Some(id) = helper { w.long(id); }
        }
        // The following false flag shares the last absent-helper byte.
        if self.boat_help.last().is_none_or(|r| r.3.is_some()) { w.bool(false); }
        w.raw(&prefix[OWN_HOME_AVATAR_VECTOR_OFFSET+2..OWN_HOME_TRUCK_HELP]).vint(self.truck_help.len() as u32);
        for &(helper, hid, scope, flag) in &self.truck_help {
            w.bool(helper.is_some());
            if let Some(id) = helper { w.long(id); }
            w.signed_vint(hid).vint(scope).bool(flag);
        }
        if player {
            let tail = &prefix[OWN_HOME_TRUCK_HELP + 1..];
            if let Some(derby) = &self.derby {
                derby.encode(w, tail);
            } else {
                w.raw(tail);
            }
        } else {
            w.raw(&[0; OWN_HOME_PREFIX.len() - OWN_HOME_TRUCK_HELP - 3]);
        }
    }
    fn decode_avatar(r: &mut Reader, player: bool) -> Result<Self> {
        // One zero stands for the clock, so the offsets match the prefix.
        let mut prefix = vec![0];
        prefix.extend_from_slice(r.raw(OWN_HOME_NAME_OFFSET - 1)?);
        // Empty strings (all-zero fixtures) decode as None as well.
        let farm_name = r.string()?.filter(|name| !name.is_empty());
        let account_id = r.long()?;
        let second_id = r.long()?;
        prefix.resize(OWN_HOME_AVATAR_START, 0);
        prefix.extend_from_slice(r.raw(OWN_HOME_STATS_OFFSET - OWN_HOME_AVATAR_START)?);
        ensure!(
            prefix[..OWN_HOME_AVATAR_START] == OWN_HOME_PREFIX[..OWN_HOME_AVATAR_START]
                && prefix[364] == 0,
            "OwnHomeData prefix before unknown avatar vector differs from verified prefix"
        );
        let mut unlocked = BTreeMap::new();
        let mut offset = OWN_HOME_AVATAR_START;
        for (kind, _, _, _, count) in crate::game::starter::layout() {
            let words: Vec<u32> = prefix[offset..offset + count * 4]
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| u32::from_be_bytes(*b))
                .collect();
            if *kind != 4 && *kind != 36 && words.iter().any(|w| *w != 0) {
                unlocked.insert(*kind, words);
            }
            offset += count * 4;
        }
        let mut tutorial_words = [0u32; 6];
        for (index, word) in tutorial_words.iter_mut().enumerate() {
            let start = own_home_bitset_offset(36) + index * 4;
            *word = u32::from_be_bytes(prefix[start..start + 4].try_into().unwrap());
        }
        let fields_unlocked = u32::from_be_bytes(
            prefix[own_home_bitset_offset(4)..own_home_bitset_offset(4) + 4]
                .try_into()
                .unwrap(),
        );
        let avatar_stats = read_avatar_stats(r)?;
        let helper_inventory = [read_avatar_stats(r)?, read_avatar_stats(r)?];
        let count = r.vint()?;
        ensure!(count <= 500, "roadside stand count exceeds maximum");
        let roadside_stands = (0..count).map(|_| RoadsideStand::decode(r)).collect::<Result<Vec<_>>>()?;
        let neighborhood = if r.bool()? { Some(crate::protocol::neighborhood::AvatarNeighborhood::decode(r)?) } else { None };
        let letters = crate::protocol::letters::decode(r)?;
        ensure!(
            r.raw(OWN_HOME_AVATAR_VECTOR_OFFSET - OWN_HOME_LETTERS - 1)?
                == &OWN_HOME_PREFIX[OWN_HOME_LETTERS + 1..OWN_HOME_AVATAR_VECTOR_OFFSET],
            "OwnHomeData prefix after stats differs from verified prefix"
        );
        let count = r.vint()?;
        ensure!(count <= 500, "too many boat requests");
        let mut boat_help = Vec::new();
        for _ in 0..count {
            let entry = (r.signed_vint()?, r.vint()?, r.vint()?, if r.bool()? { Some(r.long()?) } else { None });
            boat_help.push(entry);
        }
        if boat_help.last().is_none_or(|r| r.3.is_some()) { ensure!(!r.bool()?, "unexpected avatar flag"); }
        ensure!(r.raw(3)? == [0;3], "unexpected avatar lists");
        let count = r.vint()?;
        ensure!(count <= 500, "too many truck requests");
        let mut truck_help = Vec::new();
        for _ in 0..count {
            let helper = if r.bool()? { Some(r.long()?) } else { None };
            truck_help.push((helper, r.signed_vint()?, r.vint()?, r.bool()?));
        }
        let tail = &OWN_HOME_PREFIX[OWN_HOME_TRUCK_HELP+1..];
        let derby = if player {
            DerbyAvatar::decode(r, tail)?
        } else {
            ensure!(r.raw(tail.len() - 2)?.iter().all(|&b| b == 0), "unexpected owner avatar trailer");
            None
        };
        Ok(Self {
            clock: 0,
            account_id,
            second_id,
            unlocked,
            avatar_stats,
            helper_inventory,
            roadside_stands,
            neighborhood,
            letters,
            derby,
            fields_unlocked,
            tutorial_words,
            farm_name,
            boat_help,
            truck_help,
            blobs: Self::default().blobs,
        })
    }
}

impl Message for OwnHomeData {
    const TYPE: u16 = 26017;
    fn encode(&self, w: &mut Writer) {
        w.vint(self.clock);
        self.encode_avatar(w, true);
        for blob in &self.blobs {
            write_json_blob(w, blob);
        }
    }

    fn decode(r: &mut Reader) -> Result<Self> {
        let clock = r.vint()?;
        let mut home = Self::decode_avatar(r, true)?;
        home.clock = clock;
        home.blobs = [read_json_blob(r)?, read_json_blob(r)?, read_json_blob(r)?];
        r.finish()?;
        Ok(home)
    }
}

/// 28383: Greg's farm documents with the visiting player's avatar.
/// The client constructs Greg's owner avatar itself. The wire layout is shared
/// with 26017; `home` contains the player's stats/unlocks/name and Greg's blobs.
/// Farm loading was live-verified; the player-avatar correction awaits a client test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiHomeData {
    pub home: OwnHomeData,
}

impl Message for AiHomeData {
    const TYPE: u16 = 28383;
    fn encode(&self, w: &mut Writer) {
        self.home.encode(w);
    }
    fn decode(r: &mut Reader) -> Result<Self> {
        Ok(Self {
            home: OwnHomeData::decode(r)?,
        })
    }
}

/// 28557: Greg's town documents with the visiting player's avatar, in the
/// 26017 layout. Built from static analysis; not tested on a client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiTownData {
    pub home: OwnHomeData,
}

impl Message for AiTownData {
    const TYPE: u16 = 28557;
    fn encode(&self, w: &mut Writer) {
        self.home.encode(w);
    }
    fn decode(r: &mut Reader) -> Result<Self> {
        Ok(Self {
            home: OwnHomeData::decode(r)?,
        })
    }
}

/// 29950: owner avatar, farm clock, visitor avatar and farm documents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OtherHomeData {
    pub owner: OwnHomeData,
    pub visitor: OwnHomeData,
    pub blobs: [Value; 3],
}

impl Message for OtherHomeData {
    const TYPE: u16 = 29950;
    fn encode(&self, w: &mut Writer) {
        self.owner.encode_avatar(w, false);
        w.vint(self.owner.clock);
        self.visitor.encode_avatar(w, true);
        for blob in &self.blobs {
            if blob.is_null() {
                w.int(u32::MAX);
            } else {
                write_json_blob(w, blob);
            }
        }
    }
    fn decode(r: &mut Reader) -> Result<Self> {
        let mut owner = OwnHomeData::decode_avatar(r, false)?;
        owner.clock = r.vint()?;
        let visitor = OwnHomeData::decode_avatar(r, true)?;
        let optional = |r: &mut Reader| -> Result<Value> {
            r.bytes()?.map(decode_json_blob).transpose().map(|value| value.unwrap_or(Value::Null))
        };
        let blobs = [optional(r)?, optional(r)?, read_json_blob(r)?];
        r.finish()?;
        Ok(Self { owner, visitor, blobs })
    }
}
