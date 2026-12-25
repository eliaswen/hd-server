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
mod boat;
pub(crate) mod boosters;
mod checksum;
mod extended;
mod fruit_trees;
pub(crate) use extended::market;
pub(crate) mod greg_shop;
mod mystery;
mod helpers;
pub(crate) mod help;
mod offers;
pub(crate) mod orders;
mod production;
mod rng;
mod timers;
mod visitors;
mod world_rng;

type Row = BTreeMap<String, String>;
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

fn tables() -> &'static BTreeMap<String, Vec<Row>> {
    static DATA: OnceLock<BTreeMap<String, Vec<Row>>> = OnceLock::new();
    DATA.get_or_init(|| {
        serde_json::from_str(&crate::data::resource_data::load("replay-tables.json")).unwrap()
    })
}
fn number(row: &Row, key: &str) -> Result<u32> {
    match row.get(key).map(|v| v.trim()).filter(|s| !s.is_empty()) {
        Some(s) => s.parse().with_context(|| format!("invalid {key}: {s}")),
        None => Ok(0),
    }
}
pub(crate) fn neighborhood_join_delay(level: u32) -> Result<(u64, u64)> {
    let rows = tables().get("neighborhood_join_delays").context("neighborhood join delays missing")?;
    let row = rows.iter().find(|r| r.get("Level").and_then(|s| s.parse::<u32>().ok()) == Some(level))
        .context("neighborhood join delay level missing")?;
    Ok((u64::from(number(row, "JoinDelayMinutes")?), u64::from(number(row, "LevelStayTimeMinutes")?)))
}
fn type_tables() -> &'static BTreeMap<u32, String> {
    static DATA: OnceLock<BTreeMap<u32, String>> = OnceLock::new();
    DATA.get_or_init(|| {
        serde_json::from_str(&crate::data::resource_data::load("replay-type-tables.json")).unwrap()
    })
}
fn replay_config() -> &'static BTreeMap<String, u32> {
    static CONFIG: OnceLock<BTreeMap<String, u32>> = OnceLock::new();
    CONFIG.get_or_init(|| {
        serde_json::from_str(&crate::data::resource_data::load("replay-config.json")).unwrap()
    })
}
pub(crate) fn feature_enabled(name: &str, home: &HomeData) -> Result<bool> {
    feature_unlocked(name, &home.avatar_stats)
}
fn feature_unlocked(name: &str, stats: &BTreeMap<u32, u32>) -> Result<bool> {
    let rows = tables().get("features").context("features table missing")?;
    let row = rows.iter().find(|r| r.get("Name").is_some_and(|n| n == name)).context("feature missing")?;
    let balance = |id| stats.get(&id).copied().unwrap_or(0);
    Ok(row.get("Enabled").is_some_and(|v| v.eq_ignore_ascii_case("true"))
        && balance(1900002).max(1) >= number(row, "UnlockLevel")?
        && balance(1900105) >= number(row, "ReputationUnlockLevel")?
        && balance(1900004) >= number(row, "AchievementUnlockPoints")?)
}
fn storable_decoration(id: u32) -> bool {
    matches!(id / 100000, 3 | 48 | 170)
}
/// Placing such a decoration (command 4) takes it from storage for free.
fn has_stored_decoration(id: u32, home: &HomeData) -> Result<bool> {
    Ok(storable_decoration(id)
        && home.avatar_stats.get(&id).copied().unwrap_or(0) > 0
        && feature_enabled("DecoStorage", home)?)
}
fn duration(row: &Row) -> Result<u32> {
    number(row, "TimeMin")?
        .checked_mul(60)
        .and_then(|s| s.checked_add(number(row, "TimeSec").ok()?))
        .context("production duration overflow")
}
fn purchase_price(row: &Row, count: u32) -> Result<u32> {
    let every = number(row, "DoPriceIncreaseEveryNObject")?;
    let tiers = count.checked_div(every).unwrap_or(0);
    let increase = tiers
        .checked_mul(number(row, "PriceIncrease")?)
        .context("tiered price overflow")?;
    number(row, "Price")?
        .checked_add(increase)
        .context("price overflow")
}
fn remove(stats: &mut BTreeMap<u32, u32>, id: u32, amount: u32) -> Result<()> {
    let held = stats.get(&id).copied().unwrap_or(0);
    ensure!(
        held >= amount,
        "insufficient inventory for data ID {id}: need {amount}, have {held}"
    );
    stats.insert(id, held - amount);
    Ok(())
}
fn spend_diamonds(stats: &mut BTreeMap<u32, u32>, amount: u32) -> Result<()> {
    use crate::game::home::{merge_free_diamonds, DIAMONDS};
    merge_free_diamonds(stats);
    let held = stats.get(&DIAMONDS).copied().unwrap_or(0);
    ensure!(held >= amount, "insufficient diamonds");
    stats.insert(DIAMONDS, held - amount);
    Ok(())
}
fn instant_cost(home: &HomeData, data: u32, timer: &Value) -> Result<u32> {
    let config = replay_config();
    if home.avatar_stats.get(&1900002).copied().unwrap_or(1)
        < config["FREE_DIAMOND_SPEED_UP_BEFORE_LEVEL"]
    {
        return Ok(0);
    }
    let row = definition(data)?;
    let total = u64::from(duration(row)?.max(1));
    let ticks = timers::remaining(timer);
    // The client truncates whole seconds, but preserves one while time remains.
    let remaining = (ticks.checked_mul(66).context("timer duration overflow")? / 1000)
        .max(u64::from(ticks > 0));
    let cost = (u64::from(number(row, "InstantComplete")?) * remaining)
        .div_ceil(total)
        .max(1);
    u32::try_from(cost).context("diamond cost overflow")
}
impl Replay {
    /// Command 24 (analytics "Instant complete"): diamond speed-up of a growing
    /// crop. Handler 0x16432a zeroes the field's TicksLeft. The cost uses the
    /// shared InstantComplete formula; its use for crops is inferred.
    fn instant_crop(&mut self, home: &mut HomeData, field: i32) -> Result<()> {
        let i = self.position(field)?;
        let o = &self.objects[i];
        ensure!(o.instance / 100000 == 4, "crop speed-up requires a field");
        let id = o.value["ID"].as_u64().unwrap_or(0) as u32;
        ensure!(
            id != 400000 && !o.harvested,
            "crop speed-up requires a growing crop"
        );
        if timers::remaining(&o.value["Timer"]) == 0 {
            self.warnings.push(format!(
                "crop speed-up on field {field} that the server already counts as ripe; no diamonds charged"
            ));
            return Ok(());
        }
        let cost = instant_cost(home, id, &o.value["Timer"])?;
        spend_diamonds(&mut home.avatar_stats, cost)?;
        if let Some(value) = self.objects[i].value.as_object_mut() {
            value.remove("Timer");
        }
        Ok(())
    }
}
fn named_data_rows(table: &[Row]) -> impl Iterator<Item = &Row> {
    table.iter().filter(|row| row.get("Name").is_some_and(|name| !name.is_empty()))
}

/// Namespaced resource identifiers used in human-editable saves. Ambiguous
/// names retain their numeric IDs so loading a save never guesses a data row.
pub(crate) fn saved_data_names() -> &'static (BTreeMap<u32, String>, BTreeMap<String, u32>) {
    static NAMES: OnceLock<(BTreeMap<u32, String>, BTreeMap<String, u32>)> = OnceLock::new();
    NAMES.get_or_init(|| {
        let mut types = type_tables().clone();
        types.insert(48, "deco_fences".to_owned());
        types.insert(170, "deco_ditches".to_owned());
        let mut by_id = BTreeMap::new();
        let mut by_name = BTreeMap::new();
        let mut ambiguous = BTreeSet::new();
        for (kind, table) in types {
            if let Some(table_rows) = tables().get(&table) {
                for (index, row) in named_data_rows(table_rows).enumerate() {
                    let id = kind * 100_000 + index as u32;
                    let name = format!("{table}/{}", row["Name"]);
                    if by_name.insert(name.clone(), id).is_some() {
                        ambiguous.insert(name.clone());
                    }
                    by_id.insert(id, name);
                }
            }
        }
        for (name, &id) in extended::ids() {
            let name = format!("money/{name}");
            by_name.insert(name.clone(), id);
            by_id.entry(id).or_insert(name);
        }
        by_id.retain(|_, name| !ambiguous.contains(name));
        by_name.retain(|name, _| !ambiguous.contains(name));
        (by_id, by_name)
    })
}

fn definition(id: u32) -> Result<&'static Row> {
    let kind = id / 100000;
    // Older exported type maps omit these decoration classes even though
    // their tables are present.
    let table = match kind {
        48 => "deco_fences",
        170 => "deco_ditches",
        _ => type_tables()
            .get(&kind)
            .map(String::as_str)
            .context("no replay definition for data type")?,
    };
    named_data_rows(tables().get(table).context("replay definition table missing")?)
        .nth((id % 100000) as usize)
        .context("data row out of range")
}
fn level_row(level: u32) -> Result<&'static Row> {
    tables()["exp_levels"]
        .iter()
        .find(|r| r["Level"].parse::<u32>().ok() == Some(level))
        .context("level missing from table")
}
// Dedicated rows override the smallest fitting generic footprint.
fn construction_site(building: &Row) -> Result<u32> {
    let width = number(building, "TileWidth")?;
    let height = number(building, "TileHeight")?;
    let mut best = None;
    for (index, row) in tables()["construction_buildings"]
        .iter()
        .filter(|r| r.get("Name").is_some_and(|s| !s.is_empty()))
        .enumerate()
    {
        let id = 2100000 + index as u32;
        if let Some(target) = row.get("OnlyForBuilding").filter(|s| !s.is_empty()) {
            if building.get("Name") == Some(target) {
                return Ok(id);
            }
            continue;
        }
        let w = number(row, "TileWidth")?;
        let h = number(row, "TileHeight")?;
        if w >= width && h >= height {
            let spare = u64::from(w) * u64::from(h) - u64::from(width) * u64::from(height);
            if best.is_none_or(|(area, _)| spare < area) {
                best = Some((spare, id));
            }
        }
    }
    best.map(|(_, id)| id)
        .context("no construction site fits building")
}
fn add(stats: &mut BTreeMap<u32, u32>, id: u32, amount: u32) -> Result<()> {
    // Existing reward paths use the plain balance. Roadside collection credits
    // its documented FreeCash stat directly.
    let id = crate::game::home::balance_id(id);
    let next = stats
        .get(&id)
        .copied()
        .unwrap_or(0)
        .checked_add(amount)
        .context("stat overflow")?;
    ensure!(next <= i32::MAX as u32, "stat overflow");
    stats.insert(id, next);
    Ok(())
}
fn grant(stats: &mut BTreeMap<u32, u32>, id: u32, amount: u32) -> Result<()> {
    add(stats, id, amount)?;
    Ok(())
}
pub(crate) fn spend(stats: &mut BTreeMap<u32, u32>, amount: u32) -> Result<()> {
    use crate::game::home::{CASH, FREE_CASH, cash_debit};
    let cash = stats.get(&CASH).copied().unwrap_or(0);
    let free = stats.get(&FREE_CASH).copied().unwrap_or(0);
    let (from_cash, from_roadside) = cash_debit(cash, free, amount)?;
    stats.insert(CASH, cash - from_cash);
    if from_roadside > 0 {
        stats.insert(FREE_CASH, free - from_roadside);
    }
    Ok(())
}
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u128::from(u64::MAX)) as u64
}
fn normalize_saved_trees(home: &mut HomeData) {
    if let Some(objects) = home.c.get_mut("Objects").and_then(Value::as_array_mut) {
        let mut states = home.replay_state.get_mut("ObjectStates")
            .and_then(Value::as_array_mut).into_iter().flatten();
        for object in objects {
            let mut empty = json!({});
            fruit_trees::normalize_saved(object, states.next().unwrap_or(&mut empty));
        }
    }
}
/// Prepare a copy at delivery time. Stored homes are not silently rewritten
/// on login; the next replayed turn saves the newly advanced timer snapshot.
pub fn elapsed_home(mut home: HomeData, now: u64) -> HomeData {
    home.clock = u32::try_from(now / 1000).unwrap_or(0);
    market::catch_up(&mut home, now);
    normalize_saved_trees(&mut home);
    if let Some(saved) = home.timer_saved_at_ms {
        let ticks = now.saturating_sub(saved) / 66;
        orders::advance_travel(&mut home.replay_state, ticks.saturating_mul(66 * 30));
        let travel = home.replay_state["TruckTravel"].as_u64().unwrap_or(0);
        if let Some(objects) = home.c.get_mut("Objects").and_then(Value::as_array_mut) {
            let states = home.replay_state["ObjectStates"].as_array_mut();
            let mut states = states.into_iter().flatten();
            for object in objects.iter_mut() {
                timers::advance_object(object, ticks);
                orders::apply_travel(object, travel);
                if let Some(state) = states.next() {
                    timers::advance_state(state, ticks);
                }
            }
            world_rng::tom::catch_up(objects, ticks);
        }
        if let Err(error) = boat::offline(&mut home, ticks) { tracing::warn!(%error, "boat catch-up failed"); }
        achievements::age_timed(&mut home, ticks);
        boosters::age_manager(&mut home, ticks);
        offers::age_offline(&mut home, ticks);
        home.timer_saved_at_ms = Some(saved.saturating_add(ticks * 66));
    }
    home
}

/// Development action: run every server-simulated object timer to completion
/// (crops, animals, construction, production queues, order slots, fruit-tree
/// growth and private object timers). Visitor spawning is not touched.
pub fn finish_timers(home: &mut HomeData) {
    normalize_saved_trees(home);
    market::advance(home, u64::MAX, true);
    orders::advance_travel(&mut home.replay_state, u64::MAX);
    if let Some(objects) = home.c.get_mut("Objects").and_then(Value::as_array_mut) {
        let states = home.replay_state["ObjectStates"].as_array_mut();
        let mut states = states.into_iter().flatten();
        for object in objects.iter_mut() {
            orders::apply_travel(object, 0);
            timers::advance_object(object, u64::MAX);
            if let Some(state) = states.next() {
                timers::advance_state(state, u64::MAX);
            }
        }
        world_rng::tom::finish(objects);
        world_rng::wheel::finish(objects);
    }
}

/// Base XP rollover and level rewards. Threshold bonuses remain unmodeled
/// but must not prevent the documented base XP or its ordinary rewards.
fn award_home_xp(home: &mut HomeData, amount: u32) -> Result<()> {
    let extra = boosters::bonus(amount, boosters::percentage(home, "MoreXP", None)?);
    award_xp(&mut home.avatar_stats, amount.checked_add(extra).context("boosted XP overflow")?)
}

pub fn award_xp(stats: &mut BTreeMap<u32, u32>, amount: u32) -> Result<()> {
    let mut next = stats.clone();
    let mut level = next.get(&1900002).copied().unwrap_or(1);
    let mut xp = next
        .get(&1900003)
        .copied()
        .unwrap_or(0)
        .checked_add(amount)
        .context("XP overflow")?;
    if amount == 0 {
        return Ok(());
    }
    loop {
        let row = level_row(level)?;
        if number(row, "LevelThresholds")? != 0 {
            tracing::debug!(
                level,
                "applying base XP; threshold reward bonuses remain unmodeled"
            );
        }
        let requirement = number(row, "ExpToNextLevel")?;
        ensure!(requirement > 0, "invalid XP requirement");
        if xp < requirement {
            break;
        }
        ensure!(level < 700, "maximum level reached");
        xp -= requirement;
        level += 1;
        let rows = &tables()["exp_levels"];
        let start = rows
            .iter()
            .position(|r| r["Level"].parse::<u32>().ok() == Some(level))
            .context("missing next level")?;
        for (i, reward) in rows[start..].iter().enumerate() {
            if i > 0 && !reward["Level"].is_empty() {
                break;
            }
            if !reward["GoodReward"].is_empty() {
                let (id, _) = crate::game::starter::resolve(&reward["GoodReward"])?;
                if [17, 185].contains(&(id / 100000)) {
                    tracing::warn!(
                        level,
                        id,
                        "special level reward storage unknown; base XP and level rollover continue"
                    );
                    continue;
                }
                grant(&mut next, id, number(reward, "GoodAmount")?)?;
            }
        }
    }
    // FBScore is the verified score channel; the FarmScore JSON parent is unknown.
    add(&mut next, achievements::FB_SCORE, amount)?;
    next.insert(1900002, level);
    next.insert(1900003, xp);
    crate::game::progression::validate_stats(&next)?;
    *stats = next;
    Ok(())
}
fn stat_changes(before: &BTreeMap<u32, u32>, after: &BTreeMap<u32, u32>) -> Vec<(u32, u32, u32)> {
    before
        .keys()
        .chain(after.keys())
        .copied()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter_map(|id| {
            let old = before.get(&id).copied().unwrap_or(0);
            let new = after.get(&id).copied().unwrap_or(0);
            (old != new).then_some((id, old, new))
        })
        .collect()
}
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
    pub(crate) reserved_stands: BTreeSet<usize>,
    pub(crate) away_mode: u32,
    greg_visit: Option<greg_shop::Visit>,
    mystery: mystery::Mystery,
    extra: Value,
    warnings: Vec<String>,
    order_board_unlocked: bool,
    predefined_orders: u32,
    special_order_slots: BTreeSet<usize>,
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
    rng_synchronized: bool,
    // Keep an independent confirmed anchor: prediction may overshoot the
    // client's actual draw count, or a previous turn may be unsolvable.
    confirmed_rng: rng::LogicRandom,
    rng_tick: u32,
    clock_tick: u32,
    clock_fraction: u64,
    helper_work: [u32; 2],
    // Farm clock at tick 0, as sent to the client.
    clock: u32,
}
impl Replay {
    pub fn new(home: &HomeData) -> Result<Self> {
        Self::with_visitor_policy(home, false)
    }
    pub(crate) fn with_visitor_policy(home: &HomeData, disable_generated_visitors: bool) -> Result<Self> {
        let values = home
            .c
            .get("Objects")
            .and_then(Value::as_array)
            .context("home has no Objects array")?;
        let mut replay = Self {
            in_neighborhood: false,
            reserved_stands: BTreeSet::new(),
            away_mode: 1,
            greg_visit: None,
            mystery: mystery::Mystery::load(home),
            extra: home.replay_state.clone(),
            warnings: Vec::new(),
            order_board_unlocked: home.order_board_unlocked,
            predefined_orders: home.predefined_orders,
            special_order_slots: home.special_order_slots.clone(),
            objects: Vec::new(),
            next: BTreeMap::new(),
            seen: BTreeSet::new(),
            last_turn: None,
            worlds: Vec::new(),
            avatar_id: 0,
            turn_drops: Vec::new(),
            rng_synchronized: true,
            confirmed_rng: rng::LogicRandom::new(home.clock as i32),
            rng_tick: 0,
            clock_tick: 0,
            clock_fraction: 0,
            helper_work: [0; 2],
            clock: home.clock,
        };
        // Older saves kept Tom's commands here; he is a farm object now.
        if let Some(extra) = replay.extra.as_object_mut() { extra.remove("Tom"); }
        for (index, value) in values.iter().enumerate() {
            replay.create(value.clone())?;
            if let Some(state) = home.replay_state["ObjectStates"].get(index) {
                replay.objects.last_mut().unwrap().state = state.clone();
            }
            let object = replay.objects.last_mut().unwrap();
            fruit_trees::normalize_saved(&mut object.value, &mut object.state);
        }
        for board_draws in BOARD_DRAWS {
            let level = home.avatar_stats.get(&1900002).copied().unwrap_or(1);
            let mut world = world_rng::World::load(&replay.objects, home.clock, board_draws, level, &replay.extra["Bits"]);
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
    /// Compare the prediction before attempting recovery. The corrected word
    /// applies only to future ticks; animation state is retained as-is.
    pub(crate) fn check_checksum(&mut self, home: &HomeData, tick: u32, client: u32) -> Result<Option<ChecksumCheck>> {
        if self.greg_visit.is_some() {
            return Ok(None);
        }
        self.advance_world_to(tick);
        let predicted = self.worlds[0].rng.state;
        let visitors = self.worlds[0].checksum(&self.objects);
        let estimate = checksum::estimate_for(home, self.clock, tick, predicted, &visitors, self.avatar_id)?;
        if tick < self.clock_tick || tick < self.rng_tick {
            self.rng_synchronized = false;
            return Ok(Some(ChecksumCheck::Unsolved { estimate, predicted, reason: "stale turn tick" }));
        }
        let elapsed = tick.saturating_sub(self.rng_tick);
        let mut matches = Vec::new();
        for (i, world) in self.worlds.iter().enumerate() {
            if checksum::estimate_for(home, self.clock, tick, world.rng.state, &world.checksum(&self.objects), self.avatar_id)? == client {
                matches.push(i);
            }
        }
        if !matches.is_empty() {
            let previous_count = self.worlds.len();
            let state = self.worlds[matches[0]].rng;
            let mut index = 0;
            self.worlds.retain(|_| {
                let keep = matches.contains(&index);
                index += 1;
                keep
            });
            let startup = (previous_count > 1 && self.worlds.len() == 1)
                .then(|| self.worlds[0].board_draws);
            let draws = state.draws.saturating_sub(self.confirmed_rng.draws);
            // An early turn can match several schedules. Keep the prior
            // anchor if the matching checksum admits different RNG words.
            if self.worlds.iter().all(|world| world.rng.state == state.state) {
                self.confirmed_rng = state;
                self.rng_tick = tick;
            }
            return Ok(Some(ChecksumCheck::Matched {
                checksum: client, state: state.state, draws, total_draws: state.draws,
                synchronized: self.rng_synchronized, startup,
            }));
        }
        self.rng_synchronized = false;
        let Some((rng, draws)) = checksum::recover_for(home, self.clock, tick, client, self.confirmed_rng, elapsed, &visitors, self.avatar_id)? else {
            return Ok(Some(ChecksumCheck::Unsolved { estimate, predicted, reason: "no reachable RNG state" }));
        };
        // If startup could not be calibrated, continue with the first
        // remaining schedule (the common 13 board draws).
        self.worlds.truncate(1);
        self.worlds[0].rng = rng;
        self.confirmed_rng = rng;
        self.rng_tick = tick;
        Ok(Some(ChecksumCheck::Recovered {
            checksum: checksum::estimate_for(home, self.clock, tick, rng.state, &visitors, self.avatar_id)?,
            estimate, predicted, state: rng.state, draws, total_draws: rng.draws,
        }))
    }
    fn advance_world_to(&mut self, tick: u32) {
        for world in &mut self.worlds {
            if !world.advance_to(tick) {
                self.rng_synchronized = false;
            }
        }
    }
    fn advance_to(&mut self, tick: u32) -> u64 {
        if tick <= self.clock_tick {
            return 0;
        }
        self.advance_world_to(tick);
        orders::advance_travel(&mut self.extra, u64::from(tick - self.clock_tick) * 1000);
        let odd_units = u64::from(tick / 2 - self.clock_tick / 2);
        // Keep the established fractional clock for the older farm objects.
        let numerator = u64::from(tick - self.clock_tick) * 1000 + self.clock_fraction;
        let elapsed = numerator / (30 * 66);
        self.clock_fraction = numerator % (30 * 66);
        self.clock_tick = tick;
        for object in &mut self.objects {
            orders::apply_travel(&mut object.value, self.extra["TruckTravel"].as_u64().unwrap_or(0));
            timers::advance_object_with_odd(&mut object.value, elapsed, odd_units);
            timers::advance_state(&mut object.state, elapsed);
        }
        elapsed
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
        crate::game::special_objects::normalize(&mut value);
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
    /// Copies the simulated Tom, his box and the wheel into the farm objects.
    fn sync_world(&mut self) {
        let Some(world) = self.worlds.first() else { return };
        let tom = world.tom.as_ref().map(world_rng::tom::Tom::save);
        let wheel = world.wheel.as_ref().map(world_rng::wheel::Wheel::save);
        for value in tom.into_iter().flatten().chain(wheel) {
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
        home.replay_state = self.extra.clone();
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
    /// Work on candidates; the account store commits this session state only
    /// after its matching home replacement is durable.
    pub(crate) fn advance_visit(&mut self, tick: u32) {
        self.advance_to(tick);
    }

    pub(crate) fn visit_checksum(&mut self, home: &HomeData, tick: u32, client: u32) -> Result<Option<u32>> {
        let objects = world_rng::visit_checksum(&self.objects);
        let mut predicted = None;
        let mut matching = Vec::new();
        for (index, world) in self.worlds.iter().enumerate() {
            let checksum = checksum::estimate_visit(home, self.clock, tick, world.rng.state, &objects, self.avatar_id)?;
            predicted.get_or_insert(checksum);
            if checksum == client { matching.push(index); }
        }
        if !matching.is_empty() {
            let mut index = 0;
            self.worlds.retain(|_| {
                let keep = matching.contains(&index);
                index += 1;
                keep
            });
            Ok(Some(client))
        } else {
            Ok(predicted)
        }
    }

    pub fn apply(&mut self, home: &mut HomeData, turn: &EndClientTurn, body: &[u8]) -> Vec<String> {
        self.apply_own(home, turn, body, false)
    }
    pub(crate) fn apply_market_turn(&mut self, home: &mut HomeData, turn: &EndClientTurn, body: &[u8]) -> Vec<String> {
        self.apply_own(home, turn, body, true)
    }
    fn apply_own(&mut self, home: &mut HomeData, turn: &EndClientTurn, body: &[u8], market_only: bool) -> Vec<String> {
        if self.greg_visit.is_some() {
            return self.apply_greg(home, turn, body);
        }
        if self.seen.contains(body) {
            tracing::debug!(
                turn_tick = turn.a,
                "duplicate turn ignored; no commands applied twice"
            );
            return vec!["duplicate turn ignored".into()];
        }
        self.sync_help(home);
        achievements::refresh(home);
        for world in &mut self.worlds {
            world.update_home(&home.avatar_stats, &self.extra["Bits"]);
        }
        let mut notes = Vec::new();
        // Development policy: arrival order wins. No divergence or tick check
        // is allowed to disable this simulation's replay context.
        if self.last_turn.is_some_and(|last| turn.a <= last) {
            tracing::debug!(turn_tick=turn.a,last_tick=?self.last_turn,"non-increasing turn tick; continuing replay in arrival order");
        }
        for (command_index, command) in turn.decoded.iter().enumerate() {
            if let Some(tick) = command.tick() {
                achievements::advance_timed(home, self.clock_tick, tick);
                let elapsed = self.advance_farm(home, tick, &mut notes);
                if elapsed > 0 {
                    market::advance(home, elapsed, false);
                }
            }
            if market_only && !matches!(command.command_type(), 30..=32 | 36 | 37 | 52 | 212..=216) {
                notes.push(format!("command_index={command_index} type={}: unsupported in own away area", command.command_type()));
                continue;
            }
            // Saved animals that have left the farm in every world are gone.
            let worlds = &self.worlds;
            self.objects.retain(|o| o.instance / 100000 != 45 || worlds.iter().any(|world| world.has_ambient(o.instance)));
            let from_storage = match command {
                TurnCommand::Schema { command_type: 4, fields, .. } => fields.first().and_then(Value::as_u64)
                    .and_then(|id| u32::try_from(id).ok())
                    .is_some_and(|id| has_stored_decoration(id, home).unwrap_or(false)),
                _ => false,
            };
            let mut candidate = self.clone();
            let mut next_home = home.clone();
            let result = if market_only {
                match command {
                    TurnCommand::Schema { command_type: kind @ 212..=216, fields, .. } => {
                        candidate.booster_command(&mut next_home, *kind, fields, candidate.away_mode)
                    }
                    TurnCommand::Schema { command_type, fields, .. } => candidate.extended_command(&mut next_home, *command_type, fields).map(|_| ()),
                    _ => Err(anyhow::anyhow!("market command fields unavailable")),
                }
            } else {
                candidate.execute(&mut next_home, command)
            };
            match result {
                Ok(()) => {
                    for world in &mut candidate.worlds {
                        if !market_only {
                            world.update_objects(&self.objects, &candidate.objects, command, from_storage);
                        }
                        world.update_home(&next_home.avatar_stats, &candidate.extra["Bits"]);
                    }
                    for warning in candidate.warnings.drain(..) {
                        notes.push(format!("command_index={command_index} type={} ({}): {warning}; known effects applied, replay continues",command.command_type(),command.meaning()));
                    }
                    tracing::debug!(turn_tick=turn.a,command_index,command_type=command.command_type(),meaning=command.meaning(),
                        stats_changes=?stat_changes(&home.avatar_stats,&next_home.avatar_stats),
                        objects_before=self.objects.len(),objects_after=candidate.objects.len(),
                        "replayed command into candidate home; account store will commit the snapshot");
                    *self = candidate;
                    achievements::refresh(&mut next_home);
                    *home = next_home;
                }
                Err(error) => {
                    // The client has run this command even if the server
                    // rejects it, so its animations and draws still count.
                    if !market_only {
                        for world in &mut self.worlds {
                            world.update_objects(&self.objects, &self.objects, command, from_storage);
                        }
                    }
                    let reason = format!(
                        "command_index={command_index} type={} ({}): {error:#}",
                        command.command_type(),
                        command.meaning()
                    );
                    tracing::debug!(turn_tick=turn.a,command_index,command_type=command.command_type(),%reason,"command effects rolled back; skipping only this command and continuing replay");
                    notes.push(reason);
                }
            }
        }
        if turn.decoded.len() != turn.n as usize || !turn.raw_remainder.is_empty() {
            notes.push("unknown/truncated command or optional tail retained raw; replay continues on the next packet".into());
        }
        achievements::advance_timed(home, self.clock_tick, turn.a);
        let elapsed = self.advance_farm(home, turn.a, &mut notes);
        market::advance(home, elapsed, false);
        // A timer-only turn can make an empty order slot ready too.
        if !market_only {
            let mut board_candidate = self.clone();
            let mut board_home = home.clone();
            match board_candidate.fill_orders(&mut board_home) {
                Ok(()) => {
                    notes.append(&mut board_candidate.warnings);
                    *self = board_candidate;
                    *home = board_home;
                }
                Err(error) => notes.push(format!("order board generation skipped: {error:#}")),
            }
        }
        self.save_objects(home);
        if home.roadside_saved_at_ms.is_some() {
            home.roadside_saved_at_ms = Some(now_ms());
        }
        if self.extra["TruckTravel"].as_u64().unwrap_or(0) > 0
            || home.timer_saved_at_ms.is_some()
            || home.avatar_stats.contains_key(&1900070)
            || boosters::has_active(home)
            || achievements::has_timed_events(home)
            || self
                .objects
                .iter()
                .any(|o| timers::has_running(&o.value) || timers::remaining(&o.state["Timer"]) > 0)
        {
            home.timer_saved_at_ms = Some(now_ms());
        }
        self.seen.insert(body.to_vec());
        if self.seen.len() > 256 {
            self.seen.pop_first();
        }
        self.last_turn = Some(turn.a);
        notes
    }
    fn execute(&mut self, home: &mut HomeData, command: &TurnCommand) -> Result<()> {
        match command {
            TurnCommand::Harvest { object_id, .. } => {
                let i = self.position(*object_id)?;
                let o = &self.objects[i];
                ensure!(o.instance / 100000 == 4, "harvest requires a field");
                if o.harvested {
                    return Ok(());
                }
                let id = o.value["ID"].as_u64().unwrap() as u32;
                ensure!(id != 400000, "cannot harvest empty field");
                let left = timers::remaining(&o.value["Timer"]);
                if left > 0 {
                    // Client and server clocks can drift; the client is authoritative
                    // for the harvest itself, so credit it and only report the gap.
                    self.warnings.push(format!(
                        "harvested field {object_id} with {left} server ticks of growth left"
                    ));
                }
                let row = definition(id)?;
                add(&mut home.avatar_stats, id, number(row, "Harvest")?)?;
                award_home_xp(home, number(row, "ExpCollect")?)?;
                self.objects[i].harvested = true;
                achievements::count_timed(home, achievements::Timed::Harvest);
            }
            // The crop is credited on command 21; the client counts the harvest
            // towards a bonus drop here (0x6f922d).
            TurnCommand::FollowUp22 { object_id, .. } => {
                if self.position(*object_id).is_ok_and(|i| self.objects[i].harvested) {
                    self.drop_counter(home, "CounterFieldCollect", 1)?;
                }
            }
            TurnCommand::FollowUp23 { object_id, .. } => {
                let i = self.position(*object_id)?;
                ensure!(
                    self.objects[i].instance / 100000 == 4 && self.objects[i].harvested,
                    "clear requires credited harvest"
                );
                self.replace(i, 400000)?;
            }
            TurnCommand::Plant {
                object_id, data_id, ..
            } => {
                let i = self.position(*object_id)?;
                ensure!(
                    self.objects[i].value["ID"] == 400000,
                    "plant requires EmptyField"
                );
                let id = u32::try_from(*data_id)?;
                ensure!(id / 100000 == 4 && id != 400000, "invalid crop");
                let row = definition(id)?;
                let level = home.avatar_stats.get(&1900002).copied().unwrap_or(1);
                ensure!(
                    number(row, "UnlockLevel")? <= level,
                    "crop locked at current level"
                );
                let quantity = home.avatar_stats.get(&id).copied().unwrap_or(0);
                ensure!(quantity > 0, "no crop in silo for planting");
                home.avatar_stats.insert(id, quantity - 1);
                self.replace(i, id)?;
                // Growth: TimeMin*60 + TimeSec seconds (0x4e31fe), as remaining
                // 66 ms ticks. The client loads TicksLeft verbatim (0x44bfe4), so
                // the timer advances here and in elapsed_home. The optional
                // duration modifier the client applies is not modeled.
                let field = self.objects.last_mut().context("planted field missing")?;
                let seconds = boosters::start_timer(&mut field.value, home, "FasterCrops", &row["Name"], duration(row)?)?;
                let timer = timers::new(seconds);
                if timer.is_object() {
                    field.value["Timer"] = timer;
                }
            }
            TurnCommand::Schema {
                command_type,
                fields,
                ..
            } => {
                let int = |i: usize| -> Result<i32> {
                    fields
                        .get(i)
                        .and_then(Value::as_i64)
                        .and_then(|n| i32::try_from(n).ok())
                        .context("expected command integer")
                };
                match command_type {
                    93 => {
                        ensure!(feature_enabled("DecoStorage", home)?, "DecoStorage feature disabled");
                        let index = self.position(int(0)?)?;
                        let id = self.objects[index].value["ID"]
                            .as_u64()
                            .and_then(|id| u32::try_from(id).ok())
                            .context("invalid decoration data ID")?;
                        ensure!(storable_decoration(id), "object cannot be stored as a decoration");
                        add(&mut home.avatar_stats, id, 1)?;
                        self.objects.remove(index);
                    }
                    26 => self.mark_orders_seen(home, int(0)?)?,
                    27 => self.trash_order(home, int(0)?)?,
                    28 => self.complete_order(home, int(0)?)?,
                    29 => self.speed_up_order(home, int(0)?)?,
                    33 => self.acknowledge_order_unlock(home, int(0)?)?,
                    40 => self.complete_visitor(home, int(0)?)?,
                    // : pay and clear the persisted truck reward stash once.
                    41 => self.collect_order_reward(home)?,
                    205 | 206 | 208 | 209 => self.helper_command(home, *command_type, fields)?,
                    212..=216 => self.booster_command(home, *command_type, fields, 1)?,
                    261 | 263 => {}, // The server already persisted the notified help state.
                    53 => {
                        let i = self.position(int(0)?)?;
                        let object = self.objects[i]
                            .value
                            .as_object_mut()
                            .context("invalid farm object")?;
                        match object.get("Mirrored") {
                            None | Some(Value::Bool(false)) => {
                                object.insert("Mirrored".into(), json!(true));
                            }
                            Some(Value::Bool(true)) => {
                                object.remove("Mirrored");
                            }
                            _ => anyhow::bail!("invalid object mirrored flag"),
                        }
                    }
                    3 => {
                        // Captured move confirmed by the player: instance,
                        // fixed-point delta X/Y, flag, old X/Y, data ID, tick.
                        // The flag's meaning is unconfirmed; retain orientation.
                        if fields.get(3) == Some(&json!(true)) {
                            self.unknown("move from saved layout/storage recognized; layout-object lookup is untraced, ordinary move attempted only if instance exists");
                            if self.position(int(0)?).is_err() {
                                return Ok(());
                            }
                        }
                        let i = self.position(int(0)?)?;
                        let anchored = self.objects[i].value["X"].as_i64().unwrap_or(0)
                            == i64::from(int(4)?)
                            && self.objects[i].value["Y"].as_i64().unwrap_or(0)
                                == i64::from(int(5)?);
                        if !anchored {
                            self.unknown("move anchor differs from stored position; using  absolute fixed-point coordinates");
                        }
                        for (axis, field) in [("X", 1), ("Y", 2)] {
                            let delta = int(field)?;
                            ensure!(delta % 512 == 0, "move is not tile-aligned");
                            let old = self.objects[i].value[axis].as_i64().unwrap_or(0);
                            self.objects[i].value[axis] = json!(if anchored {
                                old + i64::from(delta / 512)
                            } else {
                                i64::from(delta.div_euclid(512))
                            });
                        }
                    }
                    9 => self.feed_animal(home, int(0)?)?,
                    10 => self.start_production(home, int(0)?, int(1)?)?,
                    12 => self.instant_production(home, int(0)?, int(1)?)?,
                    13 => self.collect_production(home, int(0)?)?,
                    14 => self.collect_animal(home, int(0)?)?,
                    15 => self.instant_animal(home, int(0)?)?,
                    16 => self.instant_construction(home, int(0)?)?,
                    21 => {}
                    24 => self.instant_crop(home, int(0)?)?,
                    25 => {
                        let i = self.position(int(0)?)?;
                        let id = u32::try_from(
                            self.objects[i].value["ID"]
                                .as_u64()
                                .context("paint object ID missing")?,
                        )?;
                        let row = definition(id)?;
                        // Client 0x1c4a6f -> 0x4bd5c6 reads BuildingFixExp;
                        // base loader 0x2fb813..0x2fb85a defaults to game_config.
                        let xp = if row.contains_key("BuildingFixExp") {
                            number(row, "BuildingFixExp")?
                        } else {
                            replay_config()["BuildingFixExp"]
                        };
                        let part = usize::try_from(int(1)?)?;
                        let parts = self.objects[i]
                            .value
                            .get_mut("BrokenParts")
                            .and_then(Value::as_array_mut)
                            .context("building has no broken parts")?;
                        let value = parts.get_mut(part).context("paint part out of range")?;
                        if value == &json!(false) {
                            return Ok(());
                        }
                        ensure!(value == &json!(true), "invalid broken part state");
                        *value = json!(false);
                        award_home_xp(home, xp)?;
                    }
                    17 => {
                        let i = self.position(int(0)?)?;
                        ensure!(
                            self.objects[i].instance / 100000 == 21,
                            "claim requires construction site"
                        );
                        ensure!(
                            timers::remaining(&self.objects[i].value["ConstructionTimer"]) == 0,
                            "construction is not finished"
                        );
                        let target = self.objects[i].value["TargetData"]
                            .as_u64()
                            .context("construction has no target")?;
                        let target = u32::try_from(target)?;
                        // Construction XP comes from the target row for every class.
                        let xp = number(definition(target)?, "ExpToBuild")?;
                        self.replace(i, target)?;
                        match target / 100000 {
                            6 => extended::bump(home, "BuildingsConstructedCount", 1)?,
                            134 => extended::bump(home, "ServiceBuildingCount", 1)?,
                            _ => {}
                        }
                        award_home_xp(home, xp)?;
                    }
                    4 if matches!(int(0)?, 6300001 | 12400001) => {
                        ensure!(fields.get(5) == Some(&json!(false)), "TempShopObject feature disabled (client error 0xb)");
                        let mirrored = fields.get(4).and_then(Value::as_bool)
                            .context("placement mirrored flag missing or invalid")?;
                        self.repair_fixed_building(home, u32::try_from(int(0)?)?, int(1)?, int(2)?, int(3)?, mirrored)?;
                    }
                    4 | 5 => {
                        if *command_type == 4 {
                            let temporary = fields
                                .get(5)
                                .and_then(Value::as_bool)
                                .context("temporary shop object flag missing or invalid")?;
                            ensure!(
                                !temporary,
                                "TempShopObject feature disabled (client error 0xb)"
                            );
                        }
                        let id = u32::try_from(int(0)?)?;
                        let row = definition(id)?;
                        let level = home.avatar_stats.get(&1900002).copied().unwrap_or(1);
                        let decoration = storable_decoration(id);
                        let from_storage = *command_type == 4 && has_stored_decoration(id, home)?;
                        ensure!(
                            from_storage || number(row, "UnlockLevel")? <= level,
                            "purchase locked at current level"
                        );
                        let count = self
                            .objects
                            .iter()
                            .filter(|o| o.value["ID"] == id || o.value["TargetData"] == id)
                            .count() as u32;
                        let mut obj = json!({"ID":id});
                        if *command_type == 4 {
                            ensure!(int(1)? == -1, "replacement placement unsupported");
                            ensure!(
                                int(2)? % 512 == 0 && int(3)? % 512 == 0,
                                "object position is not tile-aligned"
                            );
                            ensure!(
                                decoration || [4, 6, 11, 62, 79].contains(&(id / 100000)),
                                "object purchase category unsupported"
                            );
                            if id / 100000 == 62 {
                                let fruit = tables()["fruits"]
                                    .iter()
                                    .find(|fruit| {
                                        fruit.get("ProcessingBuilding") == row.get("Name")
                                    })
                                    .context("fruit tree has no crop definition")?;
                                ensure!(
                                    number(fruit, "UnlockLevel")? <= level,
                                    "fruit tree locked at current level"
                                );
                            }
                            if let Some(column) =
                                row.get("MaxHabitatsColumnName").filter(|s| !s.is_empty())
                            {
                                ensure!(
                                    count < number(level_row(level)?, column)?,
                                    "building limit reached"
                                );
                            }
                            if id == 400000 {
                                let count = self
                                    .objects
                                    .iter()
                                    .filter(|o| o.instance / 100000 == 4)
                                    .count();
                                ensure!(
                                    count < number(level_row(level)?, "MaxFields")? as usize,
                                    "field limit reached"
                                );
                            }
                            ensure!(
                                (0..85 * 512).contains(&int(2)?)
                                    && (0..71 * 512).contains(&int(3)?),
                                "placement outside starter map"
                            );
                            obj["X"] = json!(int(2)? / 512);
                            obj["Y"] = json!(int(3)? / 512);
                            // Command 4's first packed boolean is the object's
                            // mirrored orientation (confirmed by client research).
                            let mirrored = fields
                                .get(4)
                                .and_then(Value::as_bool)
                                .context("placement mirrored flag missing or invalid")?;
                            if mirrored {
                                obj["Mirrored"] = json!(true);
                            }
                            // Duration from the building CSV is an  hypothesis.
                            let seconds = if id / 100000 == 62 { 0 } else { duration(row)? };
                            if seconds > 0 {
                                obj["ID"] = json!(construction_site(row)?);
                                obj["TargetData"] = json!(id);
                                obj["ConstructionTimer"] = timers::new(seconds);
                            }
                        } else {
                            ensure!(id / 100000 == 13, "command 5 requires animal data");
                            let habitat = self.position(int(3)?)?;
                            ensure!(
                                self.objects[habitat].instance / 100000 == 11,
                                "animal habitat not found"
                            );
                            ensure!(
                                fields.get(4) == Some(&json!(false)),
                                "animal purchase flag unsupported"
                            );
                            let habitat_data = definition(
                                self.objects[habitat].value["ID"].as_u64().unwrap() as u32,
                            )?;
                            ensure!(
                                habitat_data["Animal"] == row["Name"],
                                "animal does not match habitat"
                            );
                            let habitat_index = self.objects[..habitat]
                                .iter()
                                .filter(|o| o.instance / 100000 == 11)
                                .count();
                            // Live world-position reads confirm saved animal
                            // tiles are offsets: the client adds the habitat origin.
                            for (axis, field, size) in
                                [("X", 1, "TileWidth"), ("Y", 2, "TileHeight")]
                            {
                                let origin =
                                    self.objects[habitat].value[axis].as_i64().unwrap_or(0);
                                let extent = i64::from(number(habitat_data, size)?);
                                ensure!(extent > 0, "animal habitat has no footprint");
                                let tile = i64::from(int(field)?.div_euclid(512));
                                obj[axis] = json!((tile - origin).clamp(0, extent - 1));
                            }
                            let residents = self
                                .objects
                                .iter()
                                .filter(|o| {
                                    o.instance / 100000 == 13
                                        && o.value["AnimalHabitatIndex"] == habitat_index
                                })
                                .count();
                            ensure!(
                                residents < number(habitat_data, "Capacity")? as usize,
                                "habitat full"
                            );
                            obj["AnimalHabitatIndex"] = json!(habitat_index);
                            obj["Fed"] = json!(false);
                        }
                        if from_storage {
                            remove(&mut home.avatar_stats, id, 1)?;
                        } else {
                            if let Some(voucher) = row.get("Vouchers").filter(|name| !name.is_empty()) {
                                let (id, _) = crate::game::starter::resolve(voucher)?;
                                remove(&mut home.avatar_stats, id, number(row, "VoucherCount")?)?;
                            }
                            let price = purchase_price(row, count)?;
                            spend(&mut home.avatar_stats, price)?;
                            if decoration {
                                extended::bump(home, "MoneySpentOnDecorations", price)?;
                            }
                            if id / 100000 != 4 && row.contains_key("DiamondPrice") {
                                spend_diamonds(&mut home.avatar_stats, number(row, "DiamondPrice")?)?;
                            }
                        }
                        let instance = self.create(obj)?;
                        if id / 100000 == 62 {
                            let i = self.position(i32::try_from(instance)?)?;
                            fruit_trees::plant(&mut self.objects[i].value)?;
                            boosters::start_tree_timer(&mut self.objects[i].value, home)?;
                        }
                        // : only decorations grant BuyExp on purchase;
                        // processing buildings grant ExpToBuild at claim instead.
                        if *command_type == 4 && decoration && !from_storage && level < 700 {
                            award_home_xp(home, number(row, "BuyExp")?)?;
                        }
                    }
                    _ => {
                        if !self.extended_command(home, *command_type, fields)? {
                            self.unknown(format!(
                                "command {command_type} has no established effect specification"
                            ));
                        }
                    }
                }
            }
            // Tutorial visitors and declined deals only change the simulation;
            // see `World::update_objects`.
            _ => {}
        }
        self.fill_orders(home)?;
        self.save_objects(home);
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::protocol::{messages::OwnHomeData, stream::Writer, Message};
    pub(crate) fn without_offer_stats(stats: &BTreeMap<u32, u32>) -> BTreeMap<u32, u32> {
        stats.iter().filter(|(id, _)| !(1900069..=1900071).contains(*id)).map(|(&id, &value)| (id, value)).collect()
    }

    fn assert_same_except_offer_age(mut home: HomeData, mut expected: HomeData) {
        home.avatar_stats = without_offer_stats(&home.avatar_stats);
        expected.avatar_stats = without_offer_stats(&expected.avatar_stats);
        home.timer_saved_at_ms = None;
        expected.timer_saved_at_ms = None;
        assert_eq!(home, expected);
    }

    pub(crate) fn turn(a: u32, commands: &[Vec<u32>]) -> Vec<u8> {
        let mut w = Writer::new();
        w.vint(a).vint(0).vint(commands.len() as u32);
        for command in commands {
            for v in command {
                w.vint(*v);
            }
        }
        w.into_bytes()
    }
    fn apply(
        state: &mut Replay,
        home: &mut HomeData,
        a: u32,
        commands: &[Vec<u32>],
    ) -> Vec<String> {
        let bytes = turn(a, commands);
        let t = EndClientTurn::parse(&bytes).unwrap();
        assert_eq!(t.decoded.len(), commands.len());
        state.apply(home, &t, &bytes)
    }
    #[test]
    fn harvest_clear_plant_reconnect_and_level_up() {
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.insert(1900003, 25);
        let mut state = Replay::new(&home).unwrap();
        let commands = (400000..400006)
            .flat_map(|id| [vec![2, id, 1], vec![22, id, 1], vec![23, id, 1]])
            .collect::<Vec<_>>();
        assert!(apply(&mut state, &mut home, 304, &commands).is_empty());
        assert_eq!(home.avatar_stats[&400001], 12);
        assert_eq!(home.avatar_stats[&1900002], 2);
        assert_eq!(home.avatar_stats[&1900003], 4);
        assert_eq!(home.avatar_stats[&400002], 4);
        assert_eq!(home.avatar_stats[&1900000], 435);
        assert_eq!(
            state
                .objects
                .iter()
                .filter(|o| o.instance / 100000 == 4)
                .map(|o| o.instance)
                .collect::<Vec<_>>(),
            (400006..400012).collect::<Vec<_>>()
        );
        let commands = (400006..400012)
            .map(|id| vec![1, id, 400001, 305])
            .collect::<Vec<_>>();
        assert!(apply(&mut state, &mut home, 607, &commands).is_empty());
        assert_eq!(home.avatar_stats[&400001], 6);
        assert!(
            home.c["Objects"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|o| o["ID"] == 400001)
                .count()
                == 6
        );
        let message = home.message();
        assert_eq!(message.fields_unlocked, 7);
        assert_eq!(
            OwnHomeData::from_bytes(&message.to_bytes()).unwrap(),
            message
        );
        let json = serde_json::to_vec(&home).unwrap();
        let reopened: HomeData = serde_json::from_slice(&json).unwrap();
        // Wheat takes 2 minutes; let it ripen offline before harvesting.
        let saved = reopened.timer_saved_at_ms.unwrap();
        let mut reopened = elapsed_home(reopened, saved + 120_000);
        let mut reconnect = Replay::new(&reopened).unwrap();
        assert!(apply(
            &mut reconnect,
            &mut reopened,
            304,
            &[vec![2, 400000, 1], vec![23, 400000, 1]]
        )
        .is_empty());
        assert_eq!(reopened.avatar_stats[&400001], 8);
        assert_eq!(reopened.avatar_stats[&1900003], 5);
    }
    fn planted_wheat(home: &HomeData) -> Value {
        let crops: Vec<_> = home.c["Objects"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|o| o["ID"] == 400001)
            .collect();
        assert_eq!(crops.len(), 1);
        crops[0].clone()
    }
    fn farm_with_planted_wheat(level: u32) -> (HomeData, Replay) {
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.insert(1900002, level);
        home.avatar_stats.insert(1900001, 10);
        home.avatar_stats.insert(400001, 5);
        let mut state = Replay::new(&home).unwrap();
        // Clearing starter field 400000 allocates empty field 400006.
        let clear = [vec![2, 400000, 1], vec![22, 400000, 1], vec![23, 400000, 1]];
        assert!(apply(&mut state, &mut home, 1, &clear).is_empty());
        home.c["Objects"]
            .as_array_mut()
            .unwrap()
            .retain(|o| o["ID"] != 400001);
        state = Replay::new(&home).unwrap();
        let empty = state
            .objects
            .iter()
            .rev()
            .find(|o| o.value["ID"] == 400000)
            .unwrap()
            .instance;
        assert!(apply(&mut state, &mut home, 2, &[vec![1, empty, 400001, 2]]).is_empty());
        (home, state)
    }
    #[test]
    fn planting_starts_growth_timer_that_turns_and_offline_time_advance() {
        let (mut home, mut state) = farm_with_planted_wheat(1);
        // Wheat: TimeMin 2 = 120 s = trunc(120000/66) ticks.
        assert_eq!(
            planted_wheat(&home)["Timer"],
            json!({"StartSeconds":120,"TicksLeft":1818})
        );
        // 60 s of 30 Hz turn ticks = 909 timer ticks.
        assert!(apply(&mut state, &mut home, 1802, &[]).is_empty());
        assert_eq!(planted_wheat(&home)["Timer"]["TicksLeft"], 909);
        let saved = home.timer_saved_at_ms.unwrap();
        let later = elapsed_home(home.clone(), saved + 30_000);
        assert_eq!(
            planted_wheat(&later)["Timer"]["TicksLeft"],
            909 - 30_000 / 66
        );
        let ripe = elapsed_home(home, saved + 120_000);
        assert!(!ripe.c["Objects"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["ID"] == 400001 && timers::remaining(&o["Timer"]) > 0));
    }
    #[test]
    fn finish_timers_completes_crops_animals_and_production() {
        let (mut home, _) = farm_with_planted_wheat(3);
        home.avatar_stats
            .extend([(400001, 20), (400002, 10), (1900015, 0)]);
        let objects = home.c["Objects"].as_array_mut().unwrap();
        for o in objects.iter_mut() {
            if o["ID"] == 2100003 {
                o["ID"] = json!(1100000);
                o.as_object_mut().unwrap().remove("TargetData");
            }
        }
        objects.extend([
            json!({"ID":1300000,"X":14,"Y":22,"AnimalHabitatIndex":0,"Fed":false}),
            json!({"ID":600000,"X":25,"Y":25}),
            json!({"ID":600001,"X":28,"Y":25}),
        ]);
        let mut state = Replay::new(&home).unwrap();
        // Feed chicken 1300000; start chicken feed (1600000) in feed mill 600001.
        let start = [vec![9, 1300000, 3], vec![10, 1600000, 600001, 3]];
        let notes = apply(&mut state, &mut home, 3, &start);
        assert!(notes.is_empty(), "{notes:?}");
        let running = |home: &HomeData| {
            home.c["Objects"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|o| timers::has_running(o))
                .count()
        };
        assert_eq!(running(&home), 3);
        finish_timers(&mut home);
        assert_eq!(running(&home), 0);
        assert!(timers::remaining(&planted_wheat(&home)["Timer"]) == 0);
        // The skipped state replays cleanly: harvest and collect without warnings.
        let mut state = Replay::new(&home).unwrap();
        let field = state
            .objects
            .iter()
            .find(|o| o.value["ID"] == 400001)
            .unwrap()
            .instance;
        let collect = [vec![2, field, 4], vec![14, 1300000, 4], vec![13, 600001, 4]];
        assert!(apply(&mut state, &mut home, 4, &collect).is_empty());
    }
    #[test]
    fn crop_speed_up_costs_diamonds_from_level_three() {
        for (level, diamonds) in [(2, 10), (3, 9)] {
            let (mut home, mut state) = farm_with_planted_wheat(level);
            let field = state
                .objects
                .iter()
                .find(|o| o.value["ID"] == 400001)
                .unwrap()
                .instance;
            // Half grown: ceil(InstantComplete 1 * 60 s / 120 s) = 1 diamond.
            assert!(apply(&mut state, &mut home, 1802, &[vec![24, field, 1802]]).is_empty());
            assert_eq!(home.avatar_stats[&1900001], diamonds);
            assert!(planted_wheat(&home).get("Timer").is_none());
            assert!(apply(&mut state, &mut home, 1803, &[vec![2, field, 1803]]).is_empty());
            // 5 + 2 from clearing the starter field - 1 planted + 2 harvested.
            assert_eq!(home.avatar_stats[&400001], 8);
        }
    }
    #[test]
    fn crop_speed_up_without_diamonds_is_rejected() {
        let (mut home, mut state) = farm_with_planted_wheat(3);
        home.avatar_stats.insert(1900001, 0);
        let field = state
            .objects
            .iter()
            .find(|o| o.value["ID"] == 400001)
            .unwrap()
            .instance;
        let notes = apply(&mut state, &mut home, 1802, &[vec![24, field, 1802]]);
        assert!(notes[0].contains("insufficient diamonds"));
        assert!(timers::remaining(&planted_wheat(&home)["Timer"]) > 0);
    }
    #[test]
    fn early_harvest_is_credited_with_a_warning() {
        let (mut home, mut state) = farm_with_planted_wheat(1);
        let field = state
            .objects
            .iter()
            .find(|o| o.value["ID"] == 400001)
            .unwrap()
            .instance;
        let notes = apply(&mut state, &mut home, 100, &[vec![2, field, 100]]);
        assert!(notes[0].contains("growth left"), "{notes:?}");
        // 5 + 2 from clearing the starter field - 1 planted + 2 harvested.
        assert_eq!(home.avatar_stats[&400001], 8);
    }
    #[test]
    fn harvest_is_credited_once_even_across_interrupted_clear() {
        let mut home = crate::game::starter::new_home().unwrap();
        let mut state = Replay::new(&home).unwrap();
        let commands = [vec![2, 400000, 1], vec![22, 400000, 1], vec![2, 400000, 1]];
        assert!(apply(&mut state, &mut home, 304, &commands).is_empty());
        assert_eq!(home.avatar_stats[&400001], 2);
        assert_eq!(home.avatar_stats[&1900003], 1);
        let after = home.clone();
        assert_eq!(
            apply(&mut state, &mut home, 304, &commands),
            ["duplicate turn ignored"]
        );
        assert_eq!(home, after);
        let mut reconnect = Replay::new(&home).unwrap();
        assert!(apply(&mut reconnect, &mut home, 304, &[vec![2, 400000, 1]])
            .iter()
            .any(|s| s.contains("empty field")));
        assert_eq!(home.avatar_stats[&400001], 2);
    }
    #[test]
    fn first_tutorial_painting_and_collects_reach_level_two() {
        let mut home = crate::game::starter::new_home().unwrap();
        let mut state = Replay::new(&home).unwrap();
        let mut commands: Vec<Vec<u32>> = (400000..400006).map(|id| vec![2, id, 1]).collect();
        for (building, count) in [(1000000, 6), (1400000, 6), (1800000, 4)] {
            for part in 0..count {
                commands.push(vec![25, building, part, 2]);
            }
        }
        assert!(apply(&mut state, &mut home, 3, &commands).is_empty());
        assert_eq!(home.avatar_stats[&1900002], 1);
        assert_eq!(home.avatar_stats[&1900003], 22); // 6 harvest + 16 paint.
                                                     // Already painted parts cannot grant XP again on another turn.
        assert!(apply(&mut state, &mut home, 4, &[vec![25, 1000000, 0, 4]]).is_empty());
        assert_eq!(home.avatar_stats[&1900003], 22);
        for _ in 0..3 {
            state.create(json!({"ID":1300000,"X":1,"Y":1,"AnimalHabitatIndex":0,"Fed":true,"Timer":null})).unwrap();
        }
        assert!(apply(
            &mut state,
            &mut home,
            5,
            &[
                vec![14, 1300000, 5],
                vec![14, 1300001, 5],
                vec![14, 1300002, 5]
            ]
        )
        .is_empty());
        assert_eq!(home.avatar_stats[&1900002], 2);
        assert_eq!(home.avatar_stats[&1900003], 1); // 28 total minus 27.
        assert_eq!(home.avatar_stats[&1900000], 435);
        assert_eq!(home.avatar_stats[&400002], 4);
        let message = home.message();
        assert_eq!(
            OwnHomeData::from_bytes(&message.to_bytes()).unwrap(),
            message
        );
    }
    #[test]
    fn xp_rewards_continuations_multiple_levels_and_threshold_base_xp() {
        let mut stats = BTreeMap::new();
        award_xp(&mut stats, 48).unwrap();
        assert_eq!(stats[&1900002], 4);
        assert_eq!(stats[&1900003], 0);
        assert_eq!(stats[&400002], 4);
        assert_eq!(stats[&1900001], 2);
        assert_eq!(stats[&1900000], 185);
        let mut stats = BTreeMap::from([(1900002, 15), (1900003, 0)]);
        award_xp(&mut stats, 2881).unwrap();
        assert_eq!(stats[&1900002], 16);
        assert_eq!(stats[&1900003], 1);
        let sheep_food = crate::game::starter::resolve("Sheep Food").unwrap().0;
        assert_eq!(stats[&sheep_food], 3);
    }
    #[test]
    fn _claim_awards_xp_once_and_rolls_over_with_rewards() {
        for (target, xp) in [(600000, 3), (600001, 4)] {
            let mut home = crate::game::starter::new_home().unwrap();
            home.c["Objects"] = json!([{"ID":2100001,"TargetData":target,"X":20,"Y":25}]);
            home.avatar_stats.insert(1900002, 1);
            home.avatar_stats.insert(1900003, 26);
            let before_cash = home.avatar_stats[&1900000];
            let mut state = Replay::new(&home).unwrap();
            assert!(apply(&mut state, &mut home, 1, &[vec![16, 2100000, 1]]).is_empty());
            assert_eq!(home.avatar_stats[&1900003], 26); // Speed-up grants nothing.
            assert!(apply(&mut state, &mut home, 2, &[vec![17, 2100000, 2]]).is_empty());
            assert_eq!(home.avatar_stats[&1900002], 2);
            assert_eq!(home.avatar_stats[&1900003], xp - 1);
            assert_eq!(home.avatar_stats[&1900000], before_cash + 85);
            assert_eq!(home.avatar_stats[&400002], 4);
            assert_eq!(home.avatar_stats[&1900029], 1);
            let after = home.clone();
            assert!(!apply(&mut state, &mut home, 3, &[vec![17, 2100000, 3]]).is_empty());
            assert_same_except_offer_age(home.clone(), after);
            let message = home.message();
            assert_eq!(
                OwnHomeData::from_bytes(&message.to_bytes()).unwrap(),
                message
            );
        }
    }
    #[test]
    fn _decoration_purchase_buyexp_and_level_cap() {
        for level in [8, 700] {
            let mut home = crate::game::starter::new_home().unwrap();
            home.c["Objects"] = json!([]);
            home.avatar_stats.insert(1900000, 1000);
            home.avatar_stats.insert(1900002, level);
            home.avatar_stats.insert(1900003, 0);
            let mut state = Replay::new(&home).unwrap();
            state
                .execute(
                    &mut home,
                    &schema_command(
                        4,
                        vec![
                            json!(300000),
                            json!(-1),
                            json!(512),
                            json!(512),
                            json!(false),
                            json!(false),
                            json!(0),
                        ],
                    ),
                )
                .unwrap();
            assert_eq!(
                home.avatar_stats[&1900003],
                if level == 700 { 0 } else { 3 }
            );
            assert_eq!(home.avatar_stats[&1900000], 976);
            assert_eq!(home.avatar_stats[&1900023], 24);
        }
    }
    pub(super) fn schema_command(kind: u32, fields: Vec<Value>) -> TurnCommand {
        TurnCommand::Schema {
            command_type: kind,
            fields,
            raw: vec![],
        }
    }
    #[test]
    fn flip_object_is_saved_and_toggles_after_reload() {
        let mut home = crate::game::starter::new_home().unwrap();
        let mut state = Replay::new(&home).unwrap();
        let instance = state.objects[0].instance;
        let original = state.objects[0].value.clone();
        assert!(apply(&mut state, &mut home, 304, &[vec![53, instance, 1]]).is_empty());
        assert_eq!(home.c["Objects"][0]["Mirrored"], true);
        let saved = serde_json::to_vec(&home).unwrap();
        let mut home: HomeData = serde_json::from_slice(&saved).unwrap();
        let mut state = Replay::new(&home).unwrap();
        assert!(apply(&mut state, &mut home, 607, &[vec![53, instance, 2]]).is_empty());
        assert_eq!(home.c["Objects"][0], original);
        let before = home.clone();
        assert!(!apply(&mut state, &mut home, 910, &[vec![53, 99999999, 3]]).is_empty());
        assert_same_except_offer_age(home, before);
    }
    #[test]
    fn construction_selector_and_bakery_purchase_finish_claim() {
        for (name, site) in [
            ("Bakery", 2100001),
            ("Hammermill", 2100001),
            ("Dairy", 2100000),
            ("ChickenHabitat", 2100003),
        ] {
            let row = tables()
                .values()
                .flatten()
                .find(|r| r.get("Name").is_some_and(|n| n == name))
                .unwrap();
            assert_eq!(construction_site(row).unwrap(), site, "{name}");
        }
        for instant in [false, true] {
            let mut home = crate::game::starter::new_home().unwrap();
            // Match the captured world: the starter tent has already been claimed.
            for object in home.c["Objects"].as_array_mut().unwrap() {
                if object["ID"] == 2100003 {
                    *object = json!({"ID":1100000,"X":12,"Y":21});
                }
            }
            home.avatar_stats.insert(1900000, 1000);
            home.avatar_stats.insert(1900001, 10);
            home.avatar_stats.insert(1900002, 3);
            let mut state = Replay::new(&home).unwrap();
            let command = schema_command(
                4,
                vec![
                    json!(600000),
                    json!(-1),
                    json!(20 * 512),
                    json!(25 * 512),
                    json!(true),
                    json!(false),
                    json!(0),
                ],
            );
            state.execute(&mut home, &command).unwrap();
            assert_eq!(home.avatar_stats.get(&1900003).copied().unwrap_or(0), 0);
            let site = state
                .objects
                .iter()
                .find(|o| o.instance == 2100000)
                .unwrap();
            assert_eq!(
                site.value,
                json!({"ID":2100001,"X":20,"Y":25,"Mirrored":true,"TargetData":600000,"ConstructionTimer":{"StartSeconds":10,"TicksLeft":151}})
            );
            if instant {
                assert!(apply(&mut state, &mut home, 0, &[vec![16, 2100000, 0]]).is_empty());
            } else {
                assert!(apply(&mut state, &mut home, 330, &[]).is_empty());
            }
            assert!(apply(&mut state, &mut home, 330, &[vec![17, 2100000, 330]]).is_empty());
            assert_eq!(home.avatar_stats[&1900001], if instant { 9 } else { 10 });
            assert_eq!(home.avatar_stats[&1900003], 3);
            assert_eq!(
                home.c["Objects"].as_array().unwrap().last().unwrap(),
                &json!({"ID":600000,"X":20,"Y":25,"Mirrored":true})
            );
        }
    }
    #[test]
    fn captured_move_preserves_instance_and_persists_position() {
        let mut home = crate::game::starter::new_home().unwrap();
        let mut state = Replay::new(&home).unwrap();
        let instance = state
            .create(json!({"ID":400002,"X":21,"Y":23,"Mirrored":true}))
            .unwrap();
        assert_eq!(instance, 400006);
        let bytes = vec![
            0x8e, 0x0e, 0xc2, 0xfc, 0x90, 0xd2, 0x03, 0x01, 0x03, 0x86, 0xea, 0x30, 0x00, 0xc0,
            0x78, 0x00, 0x15, 0x17, 0x82, 0xea, 0x30, 0xbf, 0x0a,
        ];
        let turn = EndClientTurn::parse(&bytes).unwrap();
        let stats = home.avatar_stats.clone();
        let next = state.next.clone();
        assert!(state.apply(&mut home, &turn, &bytes).is_empty());
        assert_eq!(
            state.objects[state.position(instance as i32).unwrap()].value,
            json!({"ID":400002,"X":21,"Y":22,"Mirrored":true})
        );
        assert_eq!(state.next, next);
        assert_eq!(without_offer_stats(&home.avatar_stats), stats);
        let saved = serde_json::to_vec(&home).unwrap();
        let restored: HomeData = serde_json::from_slice(&saved).unwrap();
        assert_eq!(
            restored.c["Objects"].as_array().unwrap().last().unwrap()["Y"],
            22
        );
    }
    #[test]
    fn animal_purchase_saves_relative_tiles_and_clamps_to_habitat() {
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.insert(1900000, 1000);
        home.avatar_stats.insert(1900002, 3);
        let mut state = Replay::new(&home).unwrap();
        state
            .execute(
                &mut home,
                &schema_command(17, vec![json!(2100000), json!(0)]),
            )
            .unwrap();
        let habitat = state.position(1100000).unwrap();
        assert_eq!(state.objects[habitat].value["X"], 13);
        assert_eq!(state.objects[habitat].value["Y"], 21);
        for (x, y, expected) in [
            (14 * 512 + 351, 22 * 512 + 218, (1, 1)),
            (14 * 512 + 375, 21 * 512 + 250, (1, 0)),
            (13 * 512 + 346, 22 * 512 + 400, (0, 1)),
            (-1, 100 * 512, (0, 2)),
        ] {
            state
                .execute(
                    &mut home,
                    &schema_command(
                        5,
                        vec![
                            json!(1300000),
                            json!(x),
                            json!(y),
                            json!(1100000),
                            json!(false),
                            json!(0),
                        ],
                    ),
                )
                .unwrap();
            let animal = state.objects.last().unwrap();
            assert_eq!(
                (
                    animal.value["X"].as_i64().unwrap(),
                    animal.value["Y"].as_i64().unwrap()
                ),
                expected
            );
            assert_eq!(animal.value["AnimalHabitatIndex"], 0);
        }
        let saved = serde_json::to_vec(&home).unwrap();
        let reloaded = Replay::new(&serde_json::from_slice::<HomeData>(&saved).unwrap()).unwrap();
        assert_eq!(
            reloaded.objects.last().unwrap().value,
            state.objects.last().unwrap().value
        );
    }
    #[test]
    fn paint_claim_purchase_and_rollback() {
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.insert(1900000, 1000);
        home.avatar_stats.insert(1900002, 3);
        let mut state = Replay::new(&home).unwrap();
        state
            .execute(
                &mut home,
                &schema_command(25, vec![json!(1000000), json!(2), json!(1)]),
            )
            .unwrap();
        assert_eq!(
            home.c["Objects"]
                .as_array()
                .unwrap()
                .iter()
                .find(|o| o["ID"] == 1000000)
                .unwrap()["BrokenParts"][2],
            false
        );
        state
            .execute(
                &mut home,
                &schema_command(17, vec![json!(2100000), json!(1)]),
            )
            .unwrap();
        assert!(!state.objects.iter().any(|o| o.value["ID"] == 2100003));
        state
            .execute(
                &mut home,
                &schema_command(
                    4,
                    vec![
                        json!(400000),
                        json!(-1),
                        json!(20 * 512),
                        json!(25 * 512),
                        json!(false),
                        json!(false),
                        json!(1),
                    ],
                ),
            )
            .unwrap();
        assert_eq!(home.avatar_stats[&1900000], 999);
        state
            .execute(
                &mut home,
                &schema_command(
                    5,
                    vec![
                        json!(1300000),
                        json!(12 * 512 + 256),
                        json!(21 * 512),
                        json!(1100000),
                        json!(false),
                        json!(2),
                    ],
                ),
            )
            .unwrap();
        let animal = state
            .objects
            .iter()
            .find(|o| o.instance == 1300000)
            .unwrap();
        assert_eq!(animal.value["AnimalHabitatIndex"], 0);
        assert_eq!(animal.value["X"], 0);
        assert_eq!(animal.value["Y"], 0);
        assert_eq!(home.avatar_stats[&1900000], 989);
        // Real command parsing includes two packed bools for purchase 4.
        let mut w = Writer::new();
        w.vint(304).vint(0).vint(1).vint(4).vint(400000);
        w.raw(&[0x7f])
            .vint(512 * 26)
            .vint(512 * 25)
            .raw(&[1]) // Mirrored=true, temporary shop object=false.
            .vint(1);
        let bytes = w.into_bytes();
        let t = EndClientTurn::parse(&bytes).unwrap();
        assert_eq!(t.decoded.len(), 1);
        assert!(state.apply(&mut home, &t, &bytes).is_empty());
        assert_eq!(home.avatar_stats[&1900000], 988);
        let placed = home.c["Objects"].as_array().unwrap().last().unwrap();
        assert_eq!(placed, &json!({"ID":400000,"X":26,"Y":25,"Mirrored":true}));
        // The saved home retains orientation when its replay world is loaded again.
        let saved = serde_json::to_vec(&home).unwrap();
        let restored: HomeData = serde_json::from_slice(&saved).unwrap();
        let reloaded = Replay::new(&restored).unwrap();
        assert_eq!(&reloaded.objects.last().unwrap().value, placed);
        let before = home.clone();
        assert!(!apply(&mut state, &mut home, 607, &[vec![1, 999999, 400001, 2]]).is_empty());
        assert_same_except_offer_age(home, before);
    }
    #[test]
    fn decoration_storage_round_trip_uses_stock_for_all_three_classes() {
        // Coin-priced, diamond-priced and voucher-priced decorations,
        // along with a fence and a ditch.
        for id in [300000, 300164, 300018, 4800000, 17000000] {
            let mut home = crate::game::starter::new_home().unwrap();
            home.avatar_stats.insert(1900002, 40);
            home.avatar_stats.insert(1900003, 0);
            home.avatar_stats.insert(1900000, 1000);
            home.avatar_stats.insert(1900001, 1000);
            let voucher = definition(id).unwrap().get("Vouchers").filter(|name| !name.is_empty());
            if let Some(voucher) = voucher {
                let (voucher_id, _) = crate::game::starter::resolve(voucher).unwrap();
                home.avatar_stats.insert(voucher_id, 10);
            }
            home.c["Objects"] = json!([
                {"ID":id,"X":10,"Y":25},
                {"ID":400000,"X":12,"Y":25},
                {"ID":id,"X":13,"Y":25}
            ]);
            let mut replay = Replay::new(&home).unwrap();
            assert!(apply(&mut replay, &mut home, 0, &[]).is_empty());
            let before = home.avatar_stats.clone();
            let instance = id / 100000 * 100000;
            assert!(apply(&mut replay, &mut home, 0, &[vec![93, instance, 0]]).is_empty());
            assert_eq!(home.avatar_stats[&id], 1);
            let mut expected = before.clone();
            expected.insert(id, 1);
            assert_eq!(home.avatar_stats, expected);
            // Tom and his box follow; this level has unlocked them.
            assert_eq!(json!(home.c["Objects"].as_array().unwrap()[..2]), json!([
                {"ID":400000,"X":12,"Y":25},
                {"ID":id,"X":13,"Y":25}
            ]));
            assert_eq!(replay.objects[1].instance, instance + 1);

            let saved: HomeData = serde_json::from_slice(&serde_json::to_vec(&home).unwrap()).unwrap();
            let message = saved.message();
            let decoded = OwnHomeData::from_bytes(&message.to_bytes()).unwrap();
            assert_eq!(decoded.avatar_stats[&id], 1);
            assert_eq!(decoded.helper_inventory, saved.helper_inventory);
            let mut reloaded = Replay::new(&saved).unwrap();
            assert_eq!(reloaded.objects[1].instance, instance);

            let placement = |tick: u32, x: u32, flags: u8| {
                let mut w = Writer::new();
                w.vint(tick).vint(0).vint(1).vint(4).vint(id);
                w.raw(&[0x7f]).vint(x * 512).vint(25 * 512).raw(&[flags]).vint(tick);
                w.into_bytes()
            };
            let invalid = placement(0, 85, 1);
            assert!(!replay.apply(&mut home, &EndClientTurn::parse(&invalid).unwrap(), &invalid).is_empty());
            assert_eq!(home.avatar_stats, expected);
            let bytes = placement(0, 26, 1);
            let turn = EndClientTurn::parse(&bytes).unwrap();
            assert!(replay.apply(&mut home, &turn, &bytes).is_empty());
            expected.insert(id, 0);
            assert_eq!(home.avatar_stats, expected);
            assert_eq!(replay.objects.last().unwrap().instance, instance + 2);
            assert_eq!(
                home.c["Objects"].as_array().unwrap().last().unwrap(),
                &json!({"ID":id,"X":26,"Y":25,"Mirrored":true})
            );
            let mut restored = saved;
            assert!(reloaded.apply(&mut restored, &turn, &bytes).is_empty());
            assert_eq!(restored.avatar_stats, expected);
            assert_eq!(restored.c, home.c);

            // With stock exhausted, the identical command is a paid purchase.
            let bytes = placement(1, 27, 0);
            let turn = EndClientTurn::parse(&bytes).unwrap();
            assert!(replay.apply(&mut home, &turn, &bytes).is_empty());
            let row = definition(id).unwrap();
            assert_eq!(home.avatar_stats[&id], 0);
            assert_eq!(home.avatar_stats[&1900000], before[&1900000] - purchase_price(row, 2).unwrap());
            assert_eq!(home.avatar_stats[&1900001], before[&1900001] - number(row, "DiamondPrice").unwrap());
            assert_eq!(home.avatar_stats[&1900003], before[&1900003] + number(row, "BuyExp").unwrap());
            assert_eq!(
                home.avatar_stats[&1900023],
                before.get(&1900023).copied().unwrap_or(0) + purchase_price(row, 2).unwrap()
            );
            if let Some(voucher) = voucher {
                let (voucher_id, _) = crate::game::starter::resolve(voucher).unwrap();
                assert_eq!(
                    home.avatar_stats[&voucher_id],
                    before[&voucher_id] - number(row, "VoucherCount").unwrap()
                );
            }
        }
    }

    #[test]
    fn decoration_storage_rejects_invalid_instances_without_creating_stock() {
        let mut home = crate::game::starter::new_home().unwrap();
        home.c["Objects"] = json!([
            {"ID":300164,"X":10,"Y":25},
            {"ID":400000,"X":12,"Y":25}
        ]);
        let mut replay = Replay::new(&home).unwrap();
        assert!(apply(&mut replay, &mut home, 0, &[]).is_empty());
        let before = home.clone();
        let notes = apply(&mut replay, &mut home, 0, &[vec![93, 400000, 0], vec![93, 300001, 0]]);
        assert_eq!(notes.len(), 2);
        assert!(notes[0].contains("cannot be stored"));
        assert!(notes[1].contains("not found"));
        assert_eq!(home, before);
        assert!(apply(&mut replay, &mut home, 0, &[vec![93, 300000, 0]]).is_empty());
        let after = home.clone();
        assert!(!apply(&mut replay, &mut home, 1, &[vec![93, 300000, 1]]).is_empty());
        assert_eq!(home, after);
    }

    #[test]
    fn temporary_shop_object_flag_rejects_placement_before_payment() {
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.insert(1900000, 1000);
        home.avatar_stats.insert(1900002, 3);
        let mut state = Replay::new(&home).unwrap();
        let before = home.clone();
        let placement = |flags| {
            let mut w = Writer::new();
            w.vint(0).vint(0).vint(1).vint(4).vint(400000);
            w.raw(&[0x7f])
                .vint(512 * 26)
                .vint(512 * 25)
                .raw(&[flags])
                .vint(0);
            w.into_bytes()
        };
        // Both combinations with the second packed boolean set are rejected.
        for flags in [2, 3] {
            let bytes = placement(flags);
            let notes = state.apply(&mut home, &EndClientTurn::parse(&bytes).unwrap(), &bytes);
            assert_eq!(notes.len(), 1);
            assert!(notes[0].contains("TempShopObject feature disabled (client error 0xb)"));
            assert_eq!(home, before);
        }
        let bytes = placement(0);
        assert!(state.apply(&mut home, &EndClientTurn::parse(&bytes).unwrap(), &bytes).is_empty());
        assert_eq!(home.avatar_stats[&1900000], 999);
        assert_eq!(
            home.c["Objects"].as_array().unwrap().last().unwrap(),
            &json!({"ID":400000,"X":26,"Y":25})
        );
    }
    #[test]
    fn errors_unknown_commands_and_old_ticks_never_suspend_replay() {
        let mut home = crate::game::starter::new_home().unwrap();
        let mut state = Replay::new(&home).unwrap();
        home.avatar_stats.insert(1900000, 777); // External stat edit is no blocker.
        let notes = apply(
            &mut state,
            &mut home,
            304,
            &[vec![9, 1300000, 1], vec![2, 400000, 1]],
        );
        assert_eq!(notes.len(), 1);
        assert!(notes[0].contains("type=9"));
        assert_eq!(home.avatar_stats[&400001], 2);
        assert_eq!(home.avatar_stats[&1900003], 1);
        assert_eq!(home.avatar_stats[&1900000], 777);
        // A failed supported command also skips only itself. Older header ticks
        // are diagnostic, not a reason to discard the next command.
        let notes = apply(
            &mut state,
            &mut home,
            200,
            &[vec![1, 999999, 400001, 2], vec![2, 400001, 2]],
        );
        assert_eq!(notes.len(), 1);
        assert_eq!(home.avatar_stats[&400001], 4);
        // Decode the known prefix, retain an unknown tail, then continue next packet.
        let bytes = turn(607, &[vec![2, 400002, 3], vec![305, 99, 3]]);
        let packet = EndClientTurn::parse(&bytes).unwrap();
        let notes = state.apply(&mut home, &packet, &bytes);
        assert!(!notes.is_empty());
        assert_eq!(home.avatar_stats[&400001], 6);
        assert!(apply(&mut state, &mut home, 910, &[vec![2, 400003, 4]]).is_empty());
        assert_eq!(home.avatar_stats[&400001], 8);
        assert_eq!(home.avatar_stats[&1900003], 4);
    }
}
