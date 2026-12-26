//! Saved game state shared by the persistence backends.
//!
//! The game adapter separates inventory, map objects, and replay bookkeeping
//! from the transient home used to simulate turns and construct snapshots.
use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::game::{
    home::{CASH, DIAMONDS, FREE_CASH, HomeData},
    progression::{EXP_LEVEL, EXP_POINTS},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Balance {
    Coins,
    Diamonds,
    /// Legacy name for the coin balance used by roadside proceeds.
    RoadsideCoins,
}

impl Balance {
    pub(super) fn id(self) -> u32 {
        match self {
            Self::Coins | Self::RoadsideCoins => CASH,
            Self::Diamonds => DIAMONDS,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Counter {
    Balance(Balance),
    Inventory(u32),
}

pub(super) fn inventory_item(id: u32) -> bool {
    matches!(
        id / 100_000,
        3 | 4 | 15 | 16 | 22..=30 | 38 | 48 | 60 | 61 | 64..=66 | 69 | 75 | 82 | 84 |
        101 | 109 | 117..=119 | 121 | 129 | 145 | 150 | 152 | 153 | 166..=170 | 176 | 177 | 202
    )
}

pub(super) fn adjusted_quantity(current: u32, delta: i64) -> Result<u32> {
    let next = i64::from(current)
        .checked_add(delta)
        .context("quantity overflow")?;
    ensure!(
        (0..=i64::from(i32::MAX)).contains(&next),
        "quantity must fit a nonnegative int32"
    );
    Ok(next as u32)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Player {
    pub name: Option<String>,
    pub stats: BTreeMap<u32, u32>,
    pub inventory: BTreeMap<u32, u32>,
    pub helpers: [BTreeMap<u32, u32>; 2],
}

impl Player {
    pub fn progress(&self) -> PlayerProgress {
        PlayerProgress::from_stats(&self.stats)
    }

    pub fn adjust(&mut self, changes: &[(Counter, i64)]) -> Result<Vec<u32>> {
        changes
            .iter()
            .map(|&(counter, delta)| {
                let quantity = match counter {
                    Counter::Balance(balance) => self.stats.entry(balance.id()).or_default(),
                    Counter::Inventory(item) => self.inventory.entry(item).or_default(),
                };
                *quantity = adjusted_quantity(*quantity, delta)?;
                Ok(*quantity)
            })
            .collect()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PlayerProgress {
    pub level: u32,
    pub experience: u32,
    pub coins: u32,
    pub diamonds: u32,
    pub roadside_coins: u32,
}

impl PlayerProgress {
    pub(super) fn from_stats(stats: &BTreeMap<u32, u32>) -> Self {
        Self {
            level: *stats.get(&EXP_LEVEL).unwrap_or(&1),
            experience: *stats.get(&EXP_POINTS).unwrap_or(&0),
            coins: *stats.get(&CASH).unwrap_or(&0),
            diamonds: *stats.get(&DIAMONDS).unwrap_or(&0),
            roadside_coins: *stats.get(&FREE_CASH).unwrap_or(&0),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Farm {
    pub player: Player,
    pub roadside: Vec<Stand>,
    pub farm_settings: Map<String, Value>,
    pub seasonal_state: Map<String, Value>,
    pub map: FarmMap,
    pub replay: ReplayState,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Stand {
    pub item: u32,
    pub quantity: u32,
    pub price: u32,
    pub buyer: Option<u64>,
    pub advertised: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct ReplayState {
    pub command_replay: bool,
    pub table_unlocks: bool,
    pub order_board_unlocked: bool,
    pub completed_predefined_orders: Vec<u8>,
    pub active_special_order_slots: BTreeSet<usize>,
    pub completed_tutorial_rows: Vec<u8>,
    pub farm_clock_ms: Option<u64>,
    pub roadside_clock_ms: Option<u64>,
    pub legacy_construction_costs: BTreeMap<u32, u32>,
    pub extensions: Value,
}

impl Default for ReplayState {
    fn default() -> Self {
        Self {
            command_replay: false,
            table_unlocks: false,
            order_board_unlocked: false,
            completed_predefined_orders: Vec::new(),
            active_special_order_slots: BTreeSet::new(),
            completed_tutorial_rows: Vec::new(),
            farm_clock_ms: None,
            roadside_clock_ms: None,
            legacy_construction_costs: BTreeMap::new(),
            extensions: Value::Object(Map::new()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct FarmMap {
    // When the source has an object list, its original key remains as a
    // placeholder. This preserves its position in ordered snapshot JSON.
    pub width_tiles: Option<u32>,
    pub height_tiles: Option<u32>,
    pub object_version: Option<u32>,
    pub properties: Map<String, Value>,
    pub objects: Option<Vec<FarmObject>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct FarmObject {
    pub kind: Option<u32>,
    pub x: Option<i32>,
    pub y: Option<i32>,
    // Known properties retain their key positions. Unknown or invalid legacy
    // properties stay in the extension, including non-object legacy entries.
    pub properties: Value,
}

fn extract<T: TryFrom<i64>>(value: Option<&mut Value>) -> Option<T> {
    let value = value?;
    let typed = T::try_from(value.as_i64()?).ok()?;
    *value = Value::Null;
    Some(typed)
}

impl FarmObject {
    pub fn from_snapshot(mut properties: Value) -> Self {
        let kind = extract(properties.get_mut("ID"));
        let x = extract(properties.get_mut("X"));
        let y = extract(properties.get_mut("Y"));
        Self {
            kind,
            x,
            y,
            properties,
        }
    }

    pub fn into_snapshot(self) -> Value {
        let mut properties = self.properties;
        for (key, value) in [
            ("ID", self.kind.map(Value::from)),
            ("X", self.x.map(Value::from)),
            ("Y", self.y.map(Value::from)),
        ] {
            if let Some(value) = value {
                properties[key] = value;
            }
        }
        properties
    }
}

fn object(value: Value, label: &str) -> Result<Map<String, Value>> {
    match value {
        Value::Object(map) => Ok(map),
        _ => anyhow::bail!("{label} must be a JSON object"),
    }
}

fn rows(words: &[u32]) -> Vec<u8> {
    (0..words.len() * 32)
        .filter(|&bit| words[bit / 32] & (1 << (bit % 32)) != 0)
        .map(|bit| bit as u8)
        .collect()
}

fn words<const N: usize>(rows: &[u8], label: &str) -> Result<[u32; N]> {
    let mut result = [0; N];
    for bit in rows.iter().copied().map(usize::from) {
        let word = result
            .get_mut(bit / 32)
            .with_context(|| format!("{label} row {bit} is out of range (0..{})", N * 32 - 1))?;
        let mask = 1 << (bit % 32);
        ensure!(*word & mask == 0, "duplicate {label} row {bit}");
        *word |= mask;
    }
    Ok(result)
}

impl Farm {
    pub fn from_home(mut home: HomeData) -> Result<Self> {
        crate::game::home::merge_free_cash(&mut home.avatar_stats);
        let (inventory, stats) = home
            .avatar_stats
            .into_iter()
            .partition(|&(id, _)| inventory_item(id));
        let mut properties = object(home.c, "farm map")?;
        let width_tiles = extract(properties.get_mut("TileMapWidth"));
        let height_tiles = extract(properties.get_mut("TileMapHeight"));
        let object_version = extract(properties.get_mut("ObjectVersion"));
        let objects = properties.get_mut("Objects").and_then(|value| {
            if !value.is_array() {
                return None;
            }
            let Value::Array(objects) = value.take() else {
                unreachable!()
            };
            Some(objects.into_iter().map(FarmObject::from_snapshot).collect())
        });
        Ok(Self {
            player: Player {
                name: home.farm_name,
                stats,
                inventory,
                helpers: home.helper_inventory,
            },
            roadside: home
                .roadside_stands
                .into_iter()
                .map(|stand| Stand {
                    item: stand.item,
                    quantity: stand.quantity,
                    price: stand.price,
                    buyer: stand.buyer,
                    advertised: stand.advertised,
                })
                .collect(),
            farm_settings: object(home.a, "farm settings")?,
            seasonal_state: object(home.b, "seasonal state")?,
            map: FarmMap {
                width_tiles,
                height_tiles,
                object_version,
                properties,
                objects,
            },
            replay: ReplayState {
                command_replay: home.command_replay,
                table_unlocks: home.table_unlocks,
                order_board_unlocked: home.order_board_unlocked,
                completed_predefined_orders: rows(&[home.predefined_orders]),
                active_special_order_slots: home.special_order_slots,
                completed_tutorial_rows: rows(&home.tutorial_words),
                farm_clock_ms: home.timer_saved_at_ms,
                roadside_clock_ms: home.roadside_saved_at_ms,
                legacy_construction_costs: home.construction_speed_up_costs,
                extensions: home.replay_state,
            },
        })
    }

    pub fn into_home(self) -> Result<HomeData> {
        let mut map = self.map.properties;
        for (key, value) in [
            ("TileMapWidth", self.map.width_tiles),
            ("TileMapHeight", self.map.height_tiles),
            ("ObjectVersion", self.map.object_version),
        ] {
            if let Some(value) = value {
                map.insert(key.to_owned(), Value::from(value));
            }
        }
        if let Some(objects) = self.map.objects {
            map.insert(
                "Objects".to_owned(),
                Value::Array(objects.into_iter().map(FarmObject::into_snapshot).collect()),
            );
        }
        ensure!(
            self.player.stats.keys().all(|&id| !inventory_item(id)),
            "inventory item in player statistics"
        );
        ensure!(
            self.player.inventory.keys().copied().all(inventory_item),
            "statistic in farm inventory"
        );
        let mut avatar_stats = self.player.stats;
        avatar_stats.extend(self.player.inventory);
        let replay = self.replay;
        Ok(HomeData {
            farm_name: self.player.name,
            replay_state: replay.extensions,
            order_board_unlocked: replay.order_board_unlocked,
            predefined_orders: words::<1>(&replay.completed_predefined_orders, "predefined order")?
                [0],
            special_order_slots: replay.active_special_order_slots,
            timer_saved_at_ms: replay.farm_clock_ms,
            construction_speed_up_costs: replay.legacy_construction_costs,
            command_replay: replay.command_replay,
            table_unlocks: replay.table_unlocks,
            avatar_stats,
            helper_inventory: self.player.helpers,
            roadside_stands: self
                .roadside
                .into_iter()
                .map(|stand| crate::protocol::messages::RoadsideStand {
                    item: stand.item,
                    quantity: stand.quantity,
                    price: stand.price,
                    buyer: stand.buyer,
                    advertised: stand.advertised,
                })
                .collect(),
            roadside_saved_at_ms: replay.roadside_clock_ms,
            tutorial_words: words(&replay.completed_tutorial_rows, "tutorial")?,
            clock: 0,
            a: Value::Object(self.farm_settings),
            b: Value::Object(self.seasonal_state),
            c: Value::Object(map),
        })
    }
}

/// Diagnostic history is intentionally opaque to game rules and backends.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub(super) struct TurnRecord(pub Value);
