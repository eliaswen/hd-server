//! Development replay: skip unsupported/failed effects and keep replaying.
//! Instance serials belong to a loaded simulation, never to the account on disk.
use crate::{
    game::home::HomeData,
    protocol::messages::{EndClientTurn, TurnCommand},
};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::OnceLock,
};
pub(crate) mod achievements;
mod balance;
mod boat;
pub(crate) mod boosters;
mod checksum;
mod clock;
mod crops;
pub(crate) mod derby;
mod derby_rewards;
mod execute;
mod extended;
mod farm_objects;
pub(crate) mod fruit_trees;
pub(crate) mod greg_shop;
pub(crate) mod help;
pub(crate) mod helpers;
pub(crate) mod gifts;
pub(crate) mod lake;
pub(crate) mod town;
mod layouts;
mod mastery;
mod mystery;
mod note;
mod offers;
pub(crate) mod orders;
mod placement;
mod pets;
mod production;
pub(crate) mod request_board;
mod rng;
mod tables;
#[cfg(test)]
pub(crate) mod tests;
mod timers;
mod turn;
mod verification;
mod visitors;
mod world_rng;

/// Layout names by context mode, in the server metadata of a home.
pub(crate) const LAYOUT_NAMES: &str = "LayoutNames";

use balance::*;
pub(crate) use note::{NoteKind, ReplayNote};
use note::Unsupported;
pub use balance::award_xp;
pub(crate) use balance::spend;
pub use clock::{elapsed_home, finish_timers, now_ms};
pub(crate) use extended::market;
pub(crate) use verification::LakeChecksum;
use tables::*;
pub(crate) use tables::{feature_enabled, neighborhood_join_delay, neighborhood_language, saved_data_names, valid_neighborhood_badge};

/// Parse every cached replay table now (see `Server::start`).
pub(crate) fn preload() {
    tables();
    type_tables();
    replay_config();
    extended::preload();
    orders::preload();
    visitors::preload();
}

/// Startup draws of the board-game stand to try. The client's count depends on
/// how many weighted rewards it picks. Try 11 and 12 first, including its
/// final draw, with a wider range for other startup schedules.
const BOARD_DRAWS: [u32; 11] = [11, 12, 10, 13, 9, 14, 8, 15, 16, 17, 18];

#[derive(Clone, Debug)]
struct Object {
    instance: u32,
    value: Value,
    harvested: bool,
    state: Value,
}

/// Result of checking a turn's checksum.
#[derive(Clone, Copy, Debug)]
pub(crate) enum ChecksumCheck {
    Matched {
        checksum: u32,
        state: i32,
        draws: u64,
        total_draws: u64,
        synchronized: bool,
        startup: Option<u32>,
    },
    /// A reachable state explains the checksum under the visitor-free model.
    Recovered { checksum: u32, estimate: u32, predicted: i32, state: i32, draws: u32, total_draws: u64 },
    /// No reachable state fits the checksum; prediction continues.
    Unsolved { estimate: u32, predicted: i32, reason: &'static str },
}

#[derive(Clone, Debug)]
pub struct Replay {
    pub(crate) in_neighborhood: bool,
    pub(crate) board_posts: Vec<(u32, u32)>,
    pub(crate) derby_events: Vec<crate::game::derby::Event>,
    pub(crate) derby_claims: Vec<derby::Claim>,
    pub(crate) reserved_stands: BTreeSet<usize>,
    pub(crate) away_mode: u32,
    greg_visit: Option<greg_shop::Visit>,
    lake: Option<lake::Run>,
    town: Option<town::Run>,
    mystery: mystery::Mystery,
    extra: Value,
    warnings: Vec<(NoteKind, String)>,
    order_board_unlocked: bool,
    predefined_orders: u32,
    special_order_slots: BTreeSet<usize>,
    // Tool-offer timer as sent, until the first turn takes it over.
    delivered_offer_timer: Option<u32>,
    // Open layout editor. It ends with the session.
    editor: Option<layouts::Editor>,
    layout_steps: Vec<layouts::Step>,
    objects: Vec<Object>,
    next: BTreeMap<u32, u32>,
    seen: BTreeSet<Vec<u8>>,
    last_turn: Option<u32>,
    // Several startup schedules remain possible until a checksum selects one.
    worlds: Vec<world_rng::World>,
    // Low word of the avatar ID, which selects the bonus-drop weights.
    avatar_id: u64,
    // Bonus drops predicted this turn, until its checksum confirms them.
    turn_drops: Vec<u32>,
    pet_names: BTreeMap<u32, (u32, String)>,
    rng_synchronized: bool,
    // Keep an independent confirmed anchor: prediction may overshoot the
    // client's actual draw count, or a previous turn may be unsolvable.
    confirmed_rng: rng::LogicRandom,
    rng_tick: u32,
    clock_tick: u32,
    clock_fraction: u64,
    helper_work: [u32; 2],
    // Land tools bought with diamonds since the farm was loaded, in order.
    land_tools: Vec<checksum::LandTools>,
    // Farm clock at tick 0, as sent to the client.
    clock: u32,
}

impl Replay {
    pub fn new(home: &HomeData) -> Result<Self> {
        Self::with_visitor_policy(home, false)
    }

    pub(crate) fn with_visitor_policy(home: &HomeData, disable_generated_visitors: bool) -> Result<Self> {
        Self::load_area(home, disable_generated_visitors, 1)
    }

    pub(crate) fn for_player_visit(home: &HomeData) -> Result<Self> {
        Self::load_area(home, true, 2)
    }

    fn load_area(home: &HomeData, disable_generated_visitors: bool, mode: u32) -> Result<Self> {
        let lake = mode == 4;
        let town = mode == 6;
        let document = match mode {
            4 => &home.replay_state[lake::DOCUMENT],
            6 => &home.replay_state[town::DOCUMENT],
            _ => &home.c,
        };
        let values = document
            .get("Objects")
            .and_then(Value::as_array)
            .context("home has no Objects array")?;
        let mut replay = Self {
            in_neighborhood: false,
            board_posts: Vec::new(),
            derby_events: Vec::new(),
            derby_claims: Vec::new(),
            reserved_stands: BTreeSet::new(),
            away_mode: mode,
            greg_visit: None,
            lake: lake.then(Default::default),
            town: town.then(|| town::Run::new(home.clock)),
            mystery: mystery::Mystery::load(home, town),
            extra: home.replay_state.clone(),
            warnings: Vec::new(),
            order_board_unlocked: home.order_board_unlocked,
            predefined_orders: home.predefined_orders,
            special_order_slots: home.special_order_slots.clone(),
            delivered_offer_timer: (mode == 1).then(|| offers::time_left(home)).flatten(),
            editor: None,
            layout_steps: Vec::new(),
            objects: Vec::new(),
            next: BTreeMap::new(),
            seen: BTreeSet::new(),
            last_turn: None,
            worlds: Vec::new(),
            avatar_id: 0,
            turn_drops: Vec::new(),
            pet_names: BTreeMap::new(),
            rng_synchronized: true,
            confirmed_rng: rng::LogicRandom::new(home.clock as i32),
            rng_tick: 0,
            clock_tick: 0,
            clock_fraction: 0,
            helper_work: [0; 2],
            land_tools: Vec::new(),
            clock: home.clock,
        };
        // Older saves kept Tom's commands here; he is a farm object now.
        if let Some(extra) = replay.extra.as_object_mut() { extra.remove("Tom"); }
        for (index, value) in values.iter().enumerate() {
            replay.create(value.clone())?;
            // The client announces the star once and drops the mark.
            if let Some(object) = replay.objects.last_mut().unwrap().value.as_object_mut() { object.remove("MasteryUpgraded"); }
            if lake || town { continue; }
            if let Some(state) = home.replay_state["ObjectStates"].get(index) {
                replay.objects.last_mut().unwrap().state = state.clone();
            }
            let object = replay.objects.last_mut().unwrap();
            fruit_trees::normalize_saved(&mut object.value, &mut object.state);
        }
        if lake || town { return Ok(replay); }
        for board_draws in BOARD_DRAWS {
            let level = home.avatar_stats.get(&1900002).copied().unwrap_or(1);
            let mut world = world_rng::World::load(&replay.objects, home.clock, board_draws, level, &replay.extra["Bits"], mode == 1);
            world.create_tom(&home.avatar_stats, false);
            if disable_generated_visitors { world.disable_generated_visitors(); }
            replay.worlds.push(world);
        }
        Ok(replay)
    }

    pub(crate) fn for_account(mut self, id: u64) -> Self {
        self.avatar_id = id;
        self
    }

    fn create(&mut self, mut value: Value) -> Result<u32> {
        let id = value["ID"]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .context("invalid object data ID")?;
        let class = id / 100000;
        let serial = self.next.entry(class).or_default();
        ensure!(*serial < 100000, "instance serial exhausted");
        let instance = class
            .checked_mul(100000)
            .and_then(|n| n.checked_add(*serial))
            .context("instance overflow")?;
        *serial += 1;
        tracing::trace!(
            instance_id = instance,
            data_id = id,
            next_serial = *serial,
            "allocated object instance in candidate simulation"
        );
        // Farm positions of fixed buildings do not apply to the town.
        if self.town.is_none() { crate::game::special_objects::normalize(&mut value); }
        // Missing or zero mine seeds are initialized from the login clock.
        if id == 6300001 && value["RandomSeed"].as_i64().unwrap_or(0) == 0 {
            value["RandomSeed"] = json!(self.clock as i32);
        }
        self.objects.push(Object {
            instance,
            value,
            harvested: false,
            state: json!({}),
        });
        Ok(instance)
    }

    fn position(&self, id: i32) -> Result<usize> {
        self.objects
            .iter()
            .position(|o| o.instance == id as u32)
            .with_context(|| format!("instance {id} not found"))
    }

    fn replace(&mut self, idx: usize, id: u32) -> Result<()> {
        let mut value = self.objects.remove(idx).value;
        let obj = value.as_object_mut().context("invalid farm object")?;
        obj.retain(|k, _| ["X", "Y", "Mirrored"].contains(&k.as_str()));
        obj.insert("ID".into(), json!(id));
        self.create(value)?;
        Ok(())
    }

    /// The client's clock in seconds.
    fn now(&self) -> u32 { world_rng::clock_at(self.clock, self.clock_tick) }

    /// Copies the session simulation into the farm objects.
    fn sync_world(&mut self) {
        let Some(world) = self.worlds.first() else { return };
        world.pets.save(&mut self.objects);
        let tom = world.tom.as_ref().map(world_rng::tom::Tom::save);
        let wheel = world.wheel.as_ref().map(world_rng::wheel::Wheel::save);
        let mailbox = world.mailbox.as_ref().map(world_rng::mailbox::Mailbox::save);
        for value in tom.into_iter().flatten().chain(wheel).chain(mailbox) {
            if let Some(object) = self.objects.iter_mut().find(|o| o.value["ID"] == value["ID"]) {
                object.value = value;
            } else if let Err(error) = self.create(value) {
                tracing::warn!(%error, "simulated object could not be added to the farm");
            }
        }
    }

    fn save_objects(&mut self, home: &mut HomeData) {
        self.sync_world();
        // Market updates are authoritative in the persisted home, including
        // asynchronous 12215 sales between turns and offline catch-up.
        let shop = market::shop(home).cloned();
        let mut extra = self.extra.clone();
        for key in [gifts::INBOX, gifts::OUTBOX, gifts::SEQUENCE, request_board::RECEIPTS,
                    request_board::COOLDOWNS[0], request_board::COOLDOWNS[1], "DerbyHelpCommands",
                    lake::DOCUMENT, lake::SAVED_AT, town::DOCUMENT, town::SAVED_AT, LAYOUT_NAMES] {
            if let Some(value) = home.replay_state.get(key) {
                extra[key] = value.clone();
            } else if let Some(metadata) = extra.as_object_mut() {
                metadata.remove(key);
            }
        }
        home.replay_state = extra;
        if self
            .objects
            .iter()
            .any(|o| o.state.as_object().is_some_and(|m| !m.is_empty()))
        {
            home.replay_state["ObjectStates"] =
                json!(self.objects.iter().map(|o| &o.state).collect::<Vec<_>>());
        } else if let Some(m) = home.replay_state.as_object_mut() {
            m.remove("ObjectStates");
        }
        home.c["Objects"] = json!(self
            .objects
            .iter()
            .map(|o| {
                let mut value = if o.value["ID"] == market::SHOP_ID && let Some(shop) = &shop {
                    shop.clone()
                } else {
                    o.value.clone()
                };
                // A reconnect between harvest and clear must not award the crop
                // twice. Snapshot a credited crop as an empty field; keep its old
                // instance live until command 23 performs the allocation.
                if o.harvested {
                    value["ID"] = json!(400000);
                }
                crate::game::special_objects::normalize(&mut value);
                value
            })
            .collect::<Vec<_>>());
    }
}
