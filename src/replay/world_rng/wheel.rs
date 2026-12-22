//! The wheel of fortune (class 74), a truck that visits the farm. Its prizes
//! and spins use a private random stream, which is saved with it. Only the
//! placement of the prizes on the wheel draws from the shared world RNG.
use super::{flag, integer, tables, LogicRandom, Row};
use crate::replay::type_tables;
use serde_json::{json, Value};
use std::sync::OnceLock;

const ID: u32 = 7400000;
/// World ticks the truck needs to drive in and out.
const ARRIVAL: u32 = 760;
const DEPARTURE: u32 = 270;
const JACKPOT: i32 = -1;
const SLOTS: usize = 12;
const DAY: u32 = 86_400;

/// The client's state numbers, as saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(in crate::replay) enum State {
    Parked = 1,
    Leaving = 2,
    Arriving = 3,
    /// Off the farm until the next daily reset.
    Away = 4,
    /// Unlocked during play; waits for command 33.
    Locked = 5,
    /// Parked with its window closed; leaves after a while.
    Closed = 6,
}

/// A prize that was won but not yet paid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::replay) enum Prize {
    Item(u32),
    Jackpot,
}

/// What decides which prizes the player can get.
#[derive(Clone, Copy, Debug, Default)]
pub(in crate::replay) struct Player {
    pub level: u32,
    /// Land that still costs an expansion key.
    pub needs_keys: bool,
}

#[derive(Clone, Debug)]
pub(in crate::replay) struct Wheel {
    pub state: State,
    ticks: u32,
    last_day: u32,
    last_hour: u32,
    reset_hour: u32,
    last_spin_day: i64,
    streak: u32,
    pub spins: u32,
    pub bought: u32,
    bought_today: u32,
    pub jackpots: u32,
    pub prize: Option<Prize>,
    /// Data ID per slot; the jackpot is -1.
    prizes: Vec<i32>,
    rng: LogicRandom,
}

fn row() -> &'static Row { &tables()["wheel_cars"][0] }

/// Whether a reset is due (0x2c3e6e). `now` and `last` count hours. It comes
/// at `reset` o'clock, or a full day after a reset late in the evening.
fn due(reset: u32, now: u32, last: u32) -> bool {
    let (hour, last_hour) = (now % 24, last % 24);
    let elapsed = i64::from(now) - i64::from(last);
    if hour < reset {
        elapsed > 24
    } else {
        last_hour < reset || (now / 24 == last / 24 + 1 && 24 - last_hour >= reset) || elapsed >= 24
    }
}

impl Wheel {
    /// A new wheel waits off the farm for the next reset. One unlocked during
    /// play is shown to the player first.
    pub fn new(now: u32, live: bool, player: Player, world: &mut LogicRandom) -> Self {
        let mut wheel = Self {
            state: if live { State::Locked } else { State::Away },
            ticks: 0, last_day: 0, last_hour: 0, reset_hour: 0,
            last_spin_day: i64::from(now / DAY) - 1, streak: 0, spins: 0, bought: 0, bought_today: 0, jackpots: 0,
            prize: None, prizes: Vec::new(), rng: LogicRandom::new(world.state),
        };
        wheel.reset(now, player, world);
        wheel
    }

    pub fn load<'a>(mut objects: impl Iterator<Item = &'a Value>) -> Option<Self> {
        use State::*;
        let v = objects.find(|v| v["ID"] == ID)?;
        let int = |key: &str| v[key].as_i64().unwrap_or(0);
        let count = |key: &str| u32::try_from(int(key)).unwrap_or(0);
        let prizes: Vec<i32> = v["WheelPrizes"][0].as_array()?.iter()
            .filter_map(|id| id.as_i64().and_then(|id| i32::try_from(id).ok())).collect();
        if prizes.len() != SLOTS { return None; }
        let state = [Parked, Arriving, Away, Locked, Closed].into_iter()
            .find(|state| int("State") == *state as i64)
            .unwrap_or(if int("State") == Leaving as i64 { Away } else { Parked });
        Some(Self {
            state, ticks: 0, last_day: count("LastInitDayIndex"),
            last_hour: match count("LastInitHourIndex") { 0 => count("LastInitDayIndex").saturating_mul(24), hour => hour },
            reset_hour: count("LastDailyResetHourIndex"),
            last_spin_day: int("LastSpinDayIndex"), streak: count("ConsecutiveSpinDays"),
            spins: count("NumSpins"), bought: count("BoughtSpins"), bought_today: count("BoughtSpinsDaily"),
            jackpots: count("JackpotCount"),
            prize: match int("PrizeType") {
                1 => Some(Prize::Item(count("PrizeGlobalID"))),
                3 => Some(Prize::Jackpot),
                _ => None,
            },
            prizes, rng: LogicRandom::new(int("RandomSeed") as i32),
        })
    }

    /// The farm object. Like the client, it leaves out zeros.
    pub fn save(&self) -> Value {
        let state = if self.state == State::Leaving { State::Away } else { self.state };
        let mut object = json!({"ID": ID, "State": state as u8, "WheelPrizes": [self.prizes]});
        let (kind, id) = match self.prize {
            None => (0, 0),
            Some(Prize::Item(id)) => (1, i64::from(id)),
            Some(Prize::Jackpot) => (3, i64::from(JACKPOT)),
        };
        for (key, value) in [
            ("LastInitDayIndex", self.last_day.into()), ("LastInitHourIndex", self.last_hour.into()),
            ("LastDailyResetHourIndex", self.reset_hour.into()),
            ("LastSpinDayIndex", self.last_spin_day), ("ConsecutiveSpinDays", self.streak.into()),
            ("NumSpins", self.spins.into()), ("BoughtSpins", self.bought.into()),
            ("BoughtSpinsDaily", self.bought_today.into()), ("JackpotCount", self.jackpots.into()),
            ("PrizeType", kind), ("PrizeGlobalID", id), ("PrizeCount", i64::from(kind != 0)),
            ("RandomSeed", self.rng.state.into()),
        ] {
            if value != 0 { object[key] = json!(value); }
        }
        crate::game::special_objects::normalize(&mut object);
        object
    }

    pub fn set_state(&mut self, state: State) {
        if self.state != state {
            self.state = state;
            self.ticks = 0;
        }
    }

    fn reset_due(&self, now: u32) -> bool {
        due(integer(row(), "DailyResetHour") as u32, now / 3600, self.last_hour)
    }

    /// One free spin and new prizes. Missed days do not add up.
    fn reset(&mut self, now: u32, player: Player, world: &mut LogicRandom) {
        self.last_day = now / DAY;
        self.last_hour = now / 3600;
        self.reset_hour = integer(row(), "DailyResetHour") as u32;
        self.spins = 1;
        (self.bought, self.bought_today, self.jackpots) = (0, 0, 0);
        let mut items = draw_prizes(player, &mut self.rng);
        self.prizes = vec![JACKPOT];
        while self.prizes.len() < SLOTS && !items.is_empty() {
            let index = world.draw(items.len() as i32) as usize;
            self.prizes.push(items.remove(index) as i32);
        }
    }

    /// Every world tick (0x5d0fa4). The order truck can hold this one up on
    /// the road for a moment, which only delays its arrival and is not modeled.
    pub fn tick(&mut self, now: u32, player: Player, world: &mut LogicRandom) {
        match self.state {
            State::Arriving | State::Leaving => {
                self.ticks += 1;
                if self.state == State::Arriving && self.ticks >= ARRIVAL { self.set_state(State::Parked); }
                if self.state == State::Leaving && self.ticks >= DEPARTURE { self.set_state(State::Away); }
            }
            State::Away => if self.reset_due(now) {
                self.reset(now, player, world);
                self.set_state(State::Arriving);
            },
            State::Closed => if self.reset_due(now) {
                self.reset(now, player, world);
                self.set_state(State::Parked);
            } else {
                self.ticks += 1;
                if self.ticks * 33 / 1000 > integer(row(), "WaitUntilLeaveSeconds") as u32 {
                    self.set_state(State::Leaving);
                }
            },
            State::Parked | State::Locked => {}
        }
    }

    pub fn unlock(&mut self) {
        if self.state == State::Locked { self.set_state(State::Arriving); }
    }

    /// Diamonds for one more spin; each purchase of the day costs more.
    pub fn price(&self) -> u32 { (self.bought_today + 1) * integer(row(), "WheelSpinPriceMultiplier") as u32 }

    pub fn buy(&mut self) {
        self.bought += 1;
        self.bought_today += 1;
    }

    /// Uses the free spin before a bought one. The slot does not depend on how
    /// the player turns the wheel (0xf70b4, 0x1e45b0).
    pub fn spin(&mut self, now: u32) {
        if self.spins > 0 { self.spins -= 1; } else { self.bought = self.bought.saturating_sub(1); }
        let slot = self.rng.draw(self.prizes.len() as i32) as usize;
        self.prize = Some(match self.prizes.get(slot) {
            Some(&id) if id > 0 => Prize::Item(id as u32),
            _ => Prize::Jackpot,
        });
        let today = i64::from(now / DAY);
        match today - self.last_spin_day {
            days @ 1..=2 => self.streak += days as u32,
            3.. => self.streak = 1,
            _ => {}
        }
        self.last_spin_day = today;
    }

    /// Clears the prize to pay. A jackpot also grants another spin.
    pub fn pay(&mut self) -> Option<Prize> {
        let prize = self.prize.take();
        if prize == Some(Prize::Jackpot) {
            self.jackpots = if self.jackpots >= 2 { 0 } else { self.jackpots + 1 };
            self.spins = 1;
        }
        prize
    }
}

/// Coins of a jackpot (0x2cde4e): the value of some diamonds at this level,
/// doubled and tripled by the next jackpots of the same day.
pub(in crate::replay) fn jackpot_coins(rate: u32, jackpots: u32) -> u32 {
    let value = (rate * integer(row(), "WheelJackpotAsDiamonds") as u32 / 100).max(1);
    (jackpots + 1).min(3) * ((value + 50) / 100 * 100)
}

/// Development action: the wheel comes back with the next login.
pub(in crate::replay) fn finish(objects: &mut [Value]) {
    if let Some(object) = objects.iter_mut().find(|o| o["ID"] == ID).and_then(Value::as_object_mut) {
        if object.get("State") == Some(&json!(State::Away as u8)) {
            object.remove("LastInitDayIndex");
            object.remove("LastInitHourIndex");
        }
    }
}

/// `DefaultChronosConfig` of wheel_cars.csv. The generated resources hold only
/// a truncated copy of that column. The client ignores its maximum for low
/// values. Puzzle pieces are left out, since no puzzle runs on this server.
struct Category {
    min: usize,
    max: usize,
    duplicates: bool,
    /// Data ID and unlock level, in the client's order.
    items: Vec<(u32, u32)>,
}

const LOW: usize = 0;
const HIGH: usize = 1;
/// The minimums are drawn in this order.
const MINIMUM_ORDER: [usize; 8] = [2, 3, 4, 5, 6, 7, HIGH, LOW];
const KEYS: u32 = 184;
const HIGH_VALUES: usize = 20;
const HIGH_MIN_VALUE: i32 = 8;
/// Data types of all goods, in the order of the client's combined table.
const GOODS: [u32; 45] = [
    16, 15, 19, 4, 22, 17, 77, 23, 24, 25, 26, 27, 28, 29, 30, 38, 60, 61, 64, 65, 66, 69, 75, 82, 84, 101, 109,
    117, 118, 119, 121, 129, 145, 150, 152, 153, 166, 167, 168, 169, 176, 177, 184, 185, 202,
];

fn rows(kind: u32) -> Vec<(u32, &'static Row)> {
    let table = match kind {
        48 => "deco_fences",
        170 => "deco_ditches",
        _ => type_tables().get(&kind).map_or("", String::as_str),
    };
    tables().get(table).into_iter().flatten()
        .filter(|row| row.get("Name").is_some_and(|name| !name.is_empty()))
        .enumerate().map(|(index, row)| (kind * 100_000 + index as u32, row)).collect()
}

/// Animal feed has no level of its own; it unlocks with its animal.
fn unlock_level(id: u32, row: &Row) -> u32 {
    let row = if id / 100_000 == 16 {
        tables()["animals"].iter().find(|animal| animal.get("Feed") == row.get("Name"))
    } else {
        Some(row)
    };
    row.and_then(|row| row.get("UnlockLevel")?.trim().parse().ok()).unwrap_or(u32::MAX)
}

/// Splits the goods into the most valuable ones and the rest. The order of
/// both lists decides which draw gives which item (0xb9bd2).
fn split_goods() -> [Vec<(u32, &'static Row)>; 2] {
    let value = |row: &Row| match integer(row, "OrderValue") {
        value if value > 0 => value,
        value => value.max(integer(row, "DiamondPrice")),
    };
    let (mut low, mut high): (Vec<(u32, &'static Row)>, Vec<(u32, &'static Row)>) = Default::default();
    let mut lowest = 0;
    let goods = GOODS.into_iter().filter(|kind| !matches!(kind, 17 | 19 | 22 | 38 | 77 | 184 | 185)).flat_map(rows);
    for item in goods.filter(|(id, _)| *id != 400_000) {
        if value(item.1) < HIGH_MIN_VALUE {
            low.push(item);
        } else if high.len() < HIGH_VALUES {
            if high.is_empty() || value(item.1) < value(high[lowest].1) { lowest = high.len(); }
            high.push(item);
        } else if value(item.1) <= value(high[lowest].1) {
            low.push(item);
        } else {
            low.push(std::mem::replace(&mut high[lowest], item));
            // Of equal values, keep the replaced position or else the first.
            for index in 0..high.len() {
                if value(high[index].1) < value(high[lowest].1) { lowest = index; }
            }
        }
    }
    [low, high]
}

fn categories() -> &'static [Category; 8] {
    static CATEGORIES: OnceLock<[Category; 8]> = OnceLock::new();
    CATEGORIES.get_or_init(|| {
        let prizes = |kinds: &[u32]| -> Vec<_> {
            kinds.iter().copied().flat_map(rows).filter(|(_, row)| flag(row, "SpinWheelPrize")).collect()
        };
        let category = |min, max, items: Vec<(u32, &'static Row)>| Category {
            min, max, duplicates: false, items: items.into_iter().map(|(id, row)| (id, unlock_level(id, row))).collect(),
        };
        let [low, high] = split_goods();
        [
            category(0, SLOTS - 1, low), category(3, 3, high),
            category(1, 1, prizes(&[3, 48, 170])), category(1, 1, prizes(&[17])),
            Category { duplicates: true, ..category(0, 1, rows(77)) },
            category(0, 1, rows(KEYS)), category(0, 1, rows(38)), category(0, 1, rows(22)),
        ]
    })
}

/// Chooses eleven prizes (0x306bc8). Rejected draws still advance the stream.
fn draw_prizes(player: Player, rng: &mut LogicRandom) -> Vec<u32> {
    let categories = categories();
    let available: Vec<Vec<u32>> = categories.iter().map(|category| {
        category.items.iter()
            .filter(|(id, level)| *level <= player.level && (id / 100_000 != KEYS || player.needs_keys))
            .map(|(id, _)| *id).collect()
    }).collect();
    let mut result = Vec::new();
    let mut taken = [0; 8];
    for index in MINIMUM_ORDER {
        let (category, items) = (&categories[index], &available[index]);
        let count = if items.is_empty() { 0 } else if category.duplicates { category.min } else { category.min.min(items.len()) };
        while taken[index] < count {
            let item = items[rng.draw(items.len() as i32) as usize];
            if category.duplicates || !result.contains(&item) {
                result.push(item);
                taken[index] += 1;
            }
        }
    }
    let all: Vec<_> = available.iter().enumerate().flat_map(|(index, items)| items.iter().map(move |item| (index, *item))).collect();
    // The client has no limit; it relies on enough unlocked goods.
    for _ in 0..100_000 {
        if result.len() >= SLOTS - 1 || all.is_empty() { break; }
        let (index, item) = all[rng.draw(all.len() as i32) as usize];
        if taken[index] < categories[index].max && (categories[index].duplicates || !result.contains(&item)) {
            result.push(item);
            taken[index] += 1;
        }
    }
    result
}

/// Whether any land still costs an expansion key.
pub(super) fn needs_keys(bits: &Value) -> bool {
    [80, 133].into_iter().any(|kind| {
        rows(kind).iter().any(|(id, row)| {
            let index = id % 100_000;
            integer(row, "LimitedCollectionToolAmount") > 0
                && bits[kind.to_string()][index as usize / 32].as_u64().unwrap_or(0) & (1 << (index % 32)) == 0
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOON: u32 = 20_809 * DAY + 12 * 3600;

    #[test]
    fn resets_at_eight_or_a_day_after_a_late_one() {
        // Hours until the next reset, from the client's own code.
        let expected = [8, 7, 6, 5, 4, 3, 2, 1, 24, 23, 22, 21, 20, 19, 18, 17, 16, 24, 24, 24, 24, 24, 24, 24];
        for (hour, expected) in expected.into_iter().enumerate() {
            let last = 48 + hour as u32;
            assert_eq!((0..100).find(|wait| due(8, last + wait, last)), Some(expected), "{hour}:00");
        }
    }

    #[test]
    fn pools_match_the_client() {
        let sizes: Vec<_> = categories().iter().map(|c| c.items.len()).collect();
        assert_eq!(sizes, [231, 20, 11, 14, 4, 1, 16, 6]);
        assert!(needs_keys(&Value::Null));
        assert!(!needs_keys(&json!({"80": [u32::MAX, u32::MAX, u32::MAX]})));
        for level in [8, 12, 25, 40, 90, 700] {
            let prizes = draw_prizes(Player { level, needs_keys: true }, &mut LogicRandom::new(level as i32));
            assert_eq!(prizes.len(), 11, "level {level}");
        }
    }

    #[test]
    fn jackpots_grow_during_a_day() {
        assert_eq!([0, 1, 2, 3].map(|count| jackpot_coins(709, count)), [300, 600, 900, 900]);
        let mut wheel = Wheel::new(NOON, false, Player { level: 8, needs_keys: true }, &mut LogicRandom::new(5));
        for expected in [1, 2, 0, 1] {
            wheel.spins = 0;
            wheel.prize = Some(Prize::Jackpot);
            assert_eq!(wheel.pay(), Some(Prize::Jackpot));
            assert_eq!((wheel.jackpots, wheel.spins, wheel.prize), (expected, 1, None));
        }
    }

    #[test]
    fn visits_after_the_reset_and_leaves_once_closed() {
        let (player, mut rng) = (Player { level: 12, needs_keys: true }, LogicRandom::new(1));
        let mut wheel = Wheel::new(NOON, false, player, &mut rng);
        assert_eq!((wheel.state, wheel.spins, rng.draws), (State::Away, 1, 11));
        wheel.tick(NOON + 3600, player, &mut rng);
        assert_eq!((wheel.state, rng.draws), (State::Away, 11));
        let morning = NOON + 20 * 3600;
        wheel.tick(morning, player, &mut rng);
        assert_eq!((wheel.state, rng.draws), (State::Arriving, 22));
        for _ in 0..ARRIVAL { wheel.tick(morning, player, &mut rng); }
        assert_eq!(wheel.state, State::Parked);

        // A won prize survives a reload.
        wheel.spin(morning);
        let saved = wheel.save();
        let loaded = Wheel::load([&saved].into_iter()).unwrap();
        assert_eq!((loaded.prize, loaded.spins, loaded.streak), (wheel.prize, 0, 2));
        assert_eq!(loaded.save(), saved);

        wheel.set_state(State::Closed);
        for _ in 0..9_121 { wheel.tick(morning, player, &mut rng); }
        assert_eq!(wheel.state, State::Closed);
        wheel.tick(morning, player, &mut rng);
        assert_eq!(wheel.state, State::Leaving);
        for _ in 0..DEPARTURE { wheel.tick(morning, player, &mut rng); }
        assert_eq!((wheel.state, rng.draws), (State::Away, 22));
    }

    #[test]
    fn streak_counts_short_gaps_and_restarts_after_three_days() {
        let mut wheel = Wheel::new(NOON, false, Player { level: 8, needs_keys: true }, &mut LogicRandom::new(5));
        for (day, streak) in [(0, 1), (0, 1), (1, 2), (3, 4), (6, 1)] {
            wheel.spin(NOON + day * DAY);
            assert_eq!(wheel.streak, streak, "day {day}");
        }
    }
}
