//! Persistent JSON representation; wire bytes stay in protocol::messages.
use crate::protocol::{Message, messages::{OwnHomeData, RoadsideStand}};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeMap, path::Path};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HomeData {
    /// Farm name, sent in the 26017 avatar; `None` (the default) is sent as null
    /// so the client runs the NameFarm tutorial step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub farm_name: Option<String>,
    /// Server replay metadata for documented effects whose client JSON keys are unknown.
    #[serde(
        default = "empty_replay_state",
        skip_serializing_if = "replay_state_empty"
    )]
    pub replay_state: Value,
    /// Command-33 acknowledgement. Server metadata: no client JSON state key is known.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub order_board_unlocked: bool,
    /// Type-33 predefined-order completion bits (not generic level unlocks).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub predefined_orders: u32,
    /// Server-only classification needed for active-special-order limits.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub special_order_slots: std::collections::BTreeSet<usize>,
    /// Server-only timer snapshot clock; omitted on legacy/non-timed homes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timer_saved_at_ms: Option<u64>,
    /// Legacy overrides retained for file compatibility; currently ignored.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub construction_speed_up_costs: BTreeMap<u32, u32>,
    /// New homes replay supported gameplay commands; old homes explicitly opt in.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub command_replay: bool,
    /// Opt-in table unlocks; absent on legacy homes to preserve their wire state.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub table_unlocks: bool,
    /// Optional server metadata for binary avatar stats; never a blob JSON key.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub avatar_stats: BTreeMap<u32, u32>,
    #[serde(default, skip_serializing_if = "helper_inventory_empty")]
    pub helper_inventory: [BTreeMap<u32, u32>; 2],
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roadside_stands: Vec<RoadsideStand>,
    /// Clock for roadside timers, which can be persisted independently of other farm timers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roadside_saved_at_ms: Option<u64>,
    /// Tutorial data type 36 completion bitmap; stored as six BE32 words.
    #[serde(default, skip_serializing_if = "tutorial_words_are_empty")]
    pub tutorial_words: [u32; 6],
    /// Unix time in seconds at delivery. The client counts its days from it
    /// and seeds its world RNG with it. Never saved.
    #[serde(skip)]
    pub clock: u32,
    pub a: Value,
    pub b: Value,
    pub c: Value,
}
fn empty_replay_state() -> Value {
    serde_json::json!({})
}
fn replay_state_empty(v: &Value) -> bool {
    v.as_object().is_none_or(|m| m.is_empty())
}
fn is_zero(value: &u32) -> bool {
    *value == 0
}
fn helper_inventory_empty(maps: &[BTreeMap<u32, u32>; 2]) -> bool {
    maps.iter().all(BTreeMap::is_empty)
}
fn tutorial_words_are_empty(words: &[u32; 6]) -> bool {
    words == &[0; 6]
}
impl Default for HomeData {
    fn default() -> Self {
        Self::from_blobs(OwnHomeData::default().blobs)
    }
}
/// Plain cash: the only gold balance the client HUD displays.
pub const CASH: u32 = 1900000;
/// Client free-coin statistic. Legacy server saves used it for separate proceeds.
pub const FREE_CASH: u32 = 1900131;
/// Plain diamonds: the diamond balance the client HUD displays.
pub const DIAMONDS: u32 = 1900001;
/// FreeDiamonds counter. The server folds it into [`DIAMONDS`]
/// so there is a single diamond balance (paid/free split is irrelevant here).
pub const FREE_DIAMONDS: u32 = 1900015;
/// Map a "free" currency counter to the single balance it is stored in.
pub fn balance_id(id: u32) -> u32 {
    match id {
        FREE_CASH => CASH,
        FREE_DIAMONDS => DIAMONDS,
        other => other,
    }
}
pub(crate) fn cash_debit(cash: u32, cost: u32) -> Result<u32> {
    cash.checked_sub(cost).context("insufficient cash")
}
/// Move legacy FreeCash and FreeDiamonds into their spendable balances.
pub fn merge_free_balances(stats: &mut BTreeMap<u32, u32>) {
    merge_free_cash(stats);
    merge_free_diamonds(stats);
}
pub(crate) fn merge_free_cash(stats: &mut BTreeMap<u32, u32>) {
    merge_balance(stats, FREE_CASH, CASH);
}
pub fn merge_free_diamonds(stats: &mut BTreeMap<u32, u32>) {
    merge_balance(stats, FREE_DIAMONDS, DIAMONDS);
}
fn merge_balance(stats: &mut BTreeMap<u32, u32>, free_id: u32, plain_id: u32) {
    if let Some(free) = stats.remove(&free_id) {
        let plain = stats.entry(plain_id).or_insert(0);
        *plain = (u64::from(*plain) + u64::from(free)).min(i32::MAX as u64) as u32;
    }
}
impl HomeData {
    pub fn from_blobs([a, b, c]: [Value; 3]) -> Self {
        Self {
            farm_name: None,
            replay_state: empty_replay_state(),
            order_board_unlocked: false,
            predefined_orders: 0,
            special_order_slots: Default::default(),
            timer_saved_at_ms: None,
            construction_speed_up_costs: BTreeMap::new(),
            command_replay: false,
            table_unlocks: false,
            avatar_stats: BTreeMap::new(),
            helper_inventory: Default::default(),
            roadside_stands: Vec::new(),
            roadside_saved_at_ms: None,
            tutorial_words: [0; 6],
            clock: 0,
            a,
            b,
            c,
        }
    }
    pub fn blobs(&self) -> [Value; 3] {
        [self.a.clone(), self.b.clone(), self.c.clone()]
    }
    pub fn load(path: &Path) -> Result<Self> {
        crate::storage::load_home(path)
    }
    pub(crate) fn migrate_legacy(&mut self) -> Result<()> {
        merge_free_balances(&mut self.avatar_stats);
        crate::replay::market::migrate(self)?;
        crate::replay::boosters::migrate(self)
    }
    pub fn validate(&self) -> Result<()> {
        crate::game::progression::validate_stats(&self.avatar_stats)?;
        for inventory in &self.helper_inventory {
            crate::game::progression::validate_stats(inventory)?;
        }
        crate::replay::market::validate(self)?;
        ensure!(
            self.construction_speed_up_costs
                .iter()
                .all(|(&id, &cost)| id <= i32::MAX as u32 && cost <= i32::MAX as u32),
            "construction speed-up costs must fit nonnegative int32"
        );
        ensure!(
            self.a.is_object() && self.b.is_object() && self.c.is_object(),
            "home a, b and c must be JSON objects"
        );
        for v in [&self.a, &self.b, &self.c] {
            ensure!(
                serde_json::to_vec(v)?.len() <= 1 << 20,
                "home JSON blob exceeds 1 MiB"
            );
        }
        let message = self.message();
        for (&kind, words) in &message.unlocked {
            let count = crate::game::starter::layout().iter().find(|row| row.0 == kind)
                .map(|row| row.4);
            ensure!(count == Some(words.len()), "invalid saved unlock word count for type {kind}");
        }
        let body = message.to_bytes();
        ensure!(
            body.len() <= crate::net::connection::MAX_PAYLOAD,
            "encoded home exceeds frame limit"
        );
        ensure!(
            OwnHomeData::from_bytes(&body)? == message,
            "home encoding did not round-trip"
        );
        Ok(())
    }
    pub fn message(&self) -> OwnHomeData {
        let level = self
            .avatar_stats
            .get(&crate::game::progression::EXP_LEVEL)
            .copied()
            .unwrap_or(1);
        let mut delivery = self.clone();
        crate::replay::achievements::refresh(&mut delivery);
        let mut message = OwnHomeData {
            clock: self.clock,
            account_id: 0,
            second_id: 0,
            unlocked: if self.table_unlocks {
                crate::game::starter::unlocks(level)
            } else {
                BTreeMap::new()
            },
            avatar_stats: delivery.avatar_stats,
            helper_inventory: self.helper_inventory.clone(),
            roadside_stands: self.roadside_stands.clone(),
            neighborhood: None,
            letters: crate::replay::gifts::inbox(self).into_iter().filter(|letter| letter.state != 0).collect(),
            derby: None,
            fields_unlocked: crate::game::progression::fields_unlocked(level),
            tutorial_words: self.tutorial_words,
            farm_name: self.farm_name.clone(),
            boat_help: self.replay_state["BoatHelp"].as_array().into_iter().flatten()
                .filter_map(|r| {
                    let boat = crate::replay::help::object(self, 5800000)?;
                    let remaining = boat["StayTime"].as_u64().unwrap_or(0)
                        .saturating_sub(boat["StateTimer"].as_u64().unwrap_or(0)) / 30;
                    let expiry = if boat["State"] == 4 { self.clock.saturating_add(remaining as u32) as i32 } else { -1 };
                    Some((expiry, r[1].as_u64()? as u32, r[0].as_u64()? as u32,
                        r.get(2).and_then(crate::replay::help::account_id)))
                }).collect(),
            truck_help: self.c["Objects"].as_array().into_iter().flatten().filter(|o| o["ID"] == 3200000)
                .flat_map(|o| o["Orders"].as_array().into_iter().flatten())
                .filter_map(|o| Some((crate::replay::help::account_id(&o["ReviverAvatarId"]), o["HID"].as_i64()? as i32, o["HRD"].as_u64().filter(|s| matches!(s,1|2))? as u32, false))).collect(),
            blobs: self.blobs(),
        };
        if self.predefined_orders != 0 {
            message.unlocked.insert(33, vec![self.predefined_orders]);
        }
        if let Some(bits) = self.replay_state["Bits"].as_object() {
            for (kind, words) in bits {
                if let (Ok(kind), Ok(words)) = (
                    kind.parse::<u32>(),
                    serde_json::from_value::<Vec<u32>>(words.clone()),
                ) {
                    if words.iter().any(|w| *w != 0) {
                        message.unlocked.insert(kind, words);
                    } else {
                        message.unlocked.remove(&kind);
                    }
                }
            }
        }
        message
    }
    /// The home an own-home message described, as the server reconstructs it
    /// for a benchmark: the avatar, blobs and unlock bits it carries. State
    /// only the account store keeps (timers, object states, gifts, area
    /// documents) starts empty.
    pub fn from_message(message: &OwnHomeData) -> Self {
        let level = message
            .avatar_stats
            .get(&crate::game::progression::EXP_LEVEL)
            .copied()
            .unwrap_or(1);
        let tables = crate::game::starter::unlocks(level);
        // A home with table unlocks carries every table kind; bits override some.
        let table_unlocks = tables
            .keys()
            .all(|kind| message.unlocked.contains_key(kind));
        let mut bits = serde_json::Map::new();
        let mut predefined_orders = 0;
        for (kind, words) in &message.unlocked {
            if tables.get(kind) == Some(words) {
                continue;
            }
            if *kind == 33 && words.len() == 1 {
                predefined_orders = words[0];
            } else {
                bits.insert(kind.to_string(), serde_json::json!(words));
            }
        }
        Self {
            farm_name: message.farm_name.clone(),
            replay_state: if bits.is_empty() {
                Value::Object(Default::default())
            } else {
                serde_json::json!({ "Bits": Value::Object(bits) })
            },
            predefined_orders,
            table_unlocks,
            command_replay: true,
            avatar_stats: message.avatar_stats.clone(),
            helper_inventory: message.helper_inventory.clone(),
            roadside_stands: message.roadside_stands.clone(),
            tutorial_words: message.tutorial_words,
            clock: message.clock,
            a: message.blobs[0].clone(),
            b: message.blobs[1].clone(),
            c: message.blobs[2].clone(),
            ..Self::default()
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn default_home_round_trip() {
        let home = HomeData::default();
        home.validate().unwrap();
        assert_eq!(
            OwnHomeData::from_bytes(&home.message().to_bytes()).unwrap(),
            home.message()
        );
        let json = serde_json::to_vec(&home).unwrap();
        assert_eq!(serde_json::from_slice::<HomeData>(&json).unwrap(), home);
        assert!(
            !serde_json::to_value(&home)
                .unwrap()
                .as_object()
                .unwrap()
                .contains_key("avatar_stats")
        );
    }

    #[test]
    fn stored_avatar_stats_round_trip_without_changing_blobs() {
        let home = HomeData {
            avatar_stats: BTreeMap::from([(1_900_000, 100), (1_900_002, 5), (1_900_003, 30)]),
            ..HomeData::default()
        };
        home.validate().unwrap();
        assert_eq!(
            serde_json::from_value::<HomeData>(serde_json::to_value(&home).unwrap()).unwrap(),
            home
        );
        assert_eq!(
            OwnHomeData::from_bytes(&home.message().to_bytes()).unwrap(),
            home.message()
        );
        let overridden = crate::game::progression::Overrides {
            level: None,
            xp: Some(7),
            tutorial_words: None,
        }
        .apply(home.message())
        .unwrap();
        assert_eq!(overridden.blobs, home.blobs());
        assert_eq!(overridden.avatar_stats[&1_900_000], 100);
        assert_eq!(overridden.avatar_stats[&1_900_002], 5);
        assert_eq!(home.avatar_stats[&1_900_003], 30);
    }
}
