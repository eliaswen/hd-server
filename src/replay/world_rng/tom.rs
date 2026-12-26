//! Tom, the errand boy (class 70), and the box that holds his purchases
//! (class 71). Timers count 66 ms units and run on every second world tick.
use super::{definition, integer, tables, LogicRandom, Point, Row};
use crate::replay::timers;
use serde_json::{json, Value};

const TOM: u32 = 7000000;
const BOX: u32 = 7100000;
const HOME: Point = Point::new(25, 34);
const REST: Point = Point::new(28, 37);
/// Where Tom enters the map when he is unlocked.
const ENTRANCE: Point = Point::new(0, 34);
/// The edge of the map, where Tom buys and searches.
const AWAY: Point = Point::new(101, 34);
/// Bound of the draw made when his hot-air balloon is created (0xdc54a).
const BALLOON: i32 = 180;
const DAY: u32 = 86_400;

/// The client's state numbers, as saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(in crate::replay) enum State {
    Arriving = 1,
    /// Waits for the free first hire.
    New = 2,
    Idle = 3,
    Buying = 4,
    Delivering = 5,
    Resting = 6,
    GoingAway = 7,
    Locked = 9,
    Searching = 10,
    Returning = 11,
    Collected = 12,
    Asleep = 13,
    /// Offers to be hired, at a discount, for a limited time.
    Promoting = 14,
}

impl State {
    fn load(value: &Value) -> Self {
        use State::*;
        [Arriving, New, Idle, Buying, Delivering, Resting, GoingAway, Searching, Returning, Collected, Asleep, Promoting]
            .into_iter().find(|state| value.as_u64() == Some(*state as u64)).unwrap_or(Arriving)
    }

    fn target(self) -> Point {
        match self {
            State::Buying | State::GoingAway | State::Searching => AWAY,
            State::Resting | State::Asleep => REST,
            State::Locked => ENTRANCE,
            _ => HOME,
        }
    }

    /// The client does not restore a saved position; it derives one (0x376208).
    fn start(self) -> Point {
        match self {
            State::Arriving => center(ENTRANCE),
            State::Delivering | State::Returning => center(AWAY),
            // Just before the edge, so that he arrives on the next step.
            State::Buying | State::Searching => center(AWAY) - Point::new(1, 0),
            _ => center(self.target()),
        }
    }
}

fn center(tile: Point) -> Point { tile.scaled(512, 1) + Point::new(256, 256) }

fn row() -> &'static Row { &tables()["boy"][0] }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Timer {
    seconds: u32,
    left: u64,
}

impl Timer {
    fn new(seconds: u32) -> Self { Self { seconds, left: u64::from(seconds) * 1000 / 66 } }

    fn load(value: &Value) -> Self {
        Self { seconds: value["StartSeconds"].as_u64().unwrap_or(0) as u32, left: timers::remaining(value) }
    }

    fn running(self) -> bool { self.left > 0 }

    /// Counts down and reports whether the timer finished just now.
    fn advance(&mut self, elapsed: u64) -> bool {
        let running = self.running();
        self.left = self.left.saturating_sub(elapsed);
        running && !self.running()
    }

    fn save(self, object: &mut Value, key: &str) {
        if self.running() {
            object[key] = json!({"StartSeconds": self.seconds, "TicksLeft": self.left});
        }
    }
}

/// What Tom found: one item in small, medium and large quantities.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::replay) struct Found {
    pub item: u32,
    /// Quantity and total price.
    pub offers: Vec<(u32, u32)>,
    selected: usize,
}

#[derive(Clone, Debug)]
pub(in crate::replay) struct Tom {
    pub state: State,
    position: Point,
    hire: Timer,
    cooldown: Timer,
    promotion: Timer,
    interval: Timer,
    pub found: Option<Found>,
    /// Item and quantity waiting in the box.
    pub goods: Option<(u32, u32)>,
    /// The hire ran out; Tom offers a new one as soon as he is idle.
    hire_ended: bool,
    by_interval: bool,
    /// The promotion timer stops while its window is open (command 132).
    pub paused: bool,
    balloon: bool,
}

/// The interval has equal bounds in the shipped table, so it needs no draw.
fn interval() -> Timer { Timer::new(integer(row(), "OfferIntervalDaysMin") as u32 * DAY) }

impl Tom {
    /// Tom as the client creates him: walking in, or locked until the player
    /// acknowledges the level that unlocks him (command 33).
    pub fn new(locked: bool) -> Self {
        let state = if locked { State::Locked } else { State::Arriving };
        Self {
            state, position: state.start(), hire: Timer::default(), cooldown: Timer::default(),
            // The client starts the interval on the next load; before the first
            // hire it has no effect.
            promotion: Timer::default(), interval: interval(), found: None, goods: None,
            hire_ended: false, by_interval: false, paused: false, balloon: false,
        }
    }

    pub fn load<'a>(objects: impl Iterator<Item = &'a Value> + Clone) -> Option<Self> {
        let find = |class: u64| objects.clone().find(|v| v["ID"].as_u64().is_some_and(|id| id / 100000 == class));
        let v = find(70)?;
        let state = State::load(&v["State"]);
        let numbers = |key: &str| -> Vec<u32> {
            v[key].as_array().into_iter().flatten().map(|n| n.as_u64().unwrap_or(0) as u32).collect()
        };
        let (amounts, prices) = (numbers("FoundItemAmounts"), numbers("FoundItemPrices"));
        let found = v["FoundItemID"].as_u64()
            .filter(|_| !amounts.is_empty() && amounts.len() == prices.len())
            .map(|item| Found {
                item: item as u32,
                offers: amounts.into_iter().zip(prices).collect(),
                selected: v["SelectedIndexToBuy"].as_u64().unwrap_or(0) as usize,
            });
        let mut tom = Self {
            state, position: state.start(),
            hire: Timer::load(&v["HireTimer"]), cooldown: Timer::load(&v["CooldownTimer"]),
            promotion: Timer::load(&v["OfferTimer"]), interval: Timer::load(&v["IntervalOfferTimer"]),
            found,
            goods: find(71).and_then(|v| Some((v["ItemID"].as_u64()? as u32, v["Count"].as_u64()? as u32)))
                .filter(|(_, count)| *count > 0),
            hire_ended: v["HireEnded"] == true, by_interval: v["IntervalOfferActive"] == true,
            paused: false, balloon: find(89).is_some(),
        };
        if !tom.hire.running() && state != State::Promoting && !tom.interval.running() {
            tom.interval = interval();
        }
        Some(tom)
    }

    /// The saved farm objects of Tom and his box.
    pub fn save(&self) -> [Value; 2] {
        // Locked is saved as arriving, as the client does.
        let state = if self.state == State::Locked { State::Arriving } else { self.state };
        let mut tom = json!({
            "ID": TOM, "X": self.position.x / 512, "Y": self.position.y / 512, "State": state as u8,
        });
        self.hire.save(&mut tom, "HireTimer");
        self.cooldown.save(&mut tom, "CooldownTimer");
        self.promotion.save(&mut tom, "OfferTimer");
        self.interval.save(&mut tom, "IntervalOfferTimer");
        if self.hire_ended && !self.hire.running() { tom["HireEnded"] = json!(true); }
        if self.by_interval && state == State::Promoting { tom["IntervalOfferActive"] = json!(true); }
        if let Some(found) = &self.found {
            tom["FoundItemID"] = json!(found.item);
            tom["FoundItemAmounts"] = json!(found.offers.iter().map(|o| o.0).collect::<Vec<_>>());
            tom["FoundItemPrices"] = json!(found.offers.iter().map(|o| o.1).collect::<Vec<_>>());
            tom["SelectedIndexToBuy"] = json!(found.selected);
        }
        let mut goods = json!({"ID": BOX});
        if let Some((item, count)) = self.goods {
            goods["ItemID"] = json!(item);
            goods["Count"] = json!(count);
        }
        crate::game::special_objects::normalize(&mut goods);
        [tom, goods]
    }

    pub fn hired(&self) -> bool { self.hire.running() }
    pub fn cooling_down(&self) -> bool { self.cooldown.running() }
    pub fn promoting(&self) -> bool { self.promotion.running() }

    fn moving(&self) -> bool { self.state != State::Locked && self.position != center(self.state.target()) }

    fn set_state(&mut self, state: State) {
        if self.state == state { return; }
        if matches!(state, State::GoingAway | State::Asleep) { self.found = None; }
        if self.state == State::Promoting { self.promotion.left = 0; }
        self.state = state;
    }

    /// What Tom does when nothing else is going on (0x6f3bec).
    fn settle(&mut self) {
        self.set_state(if self.hire.running() && self.cooldown.running() {
            State::Resting
        } else if matches!(self.state, State::Arriving | State::New) {
            State::New
        } else if self.promotion.running() {
            State::Promoting
        } else {
            State::Idle
        });
    }

    fn arrive(&mut self) {
        self.position = center(self.state.target());
        match self.state {
            State::Buying => self.set_state(State::Delivering),
            State::Searching => self.set_state(State::Returning),
            State::Delivering => {
                if let Some(found) = self.found.take() {
                    self.goods = found.offers.get(found.selected).map(|offer| (found.item, offer.0));
                }
                self.set_state(State::Idle);
            }
            State::GoingAway | State::Asleep => {}
            _ => self.settle(),
        }
    }

    /// Every world tick: a step straight towards the target (0x380aa8).
    pub fn walk(&mut self) {
        if !self.moving() { return; }
        let way = center(self.state.target()) - self.position;
        let (speed, distance) = (integer(row(), "Speed"), way.length());
        if speed < distance { self.position += way.scaled(speed, distance); } else { self.arrive(); }
    }

    fn promote(&mut self, by_interval: bool, rng: &mut LogicRandom) {
        let min = integer(row(), "OfferMinutesMin") * 60;
        let max = integer(row(), "OfferMinutesMax") * 60;
        self.promotion = Timer::new((min + rng.draw(max - min)) as u32);
        self.by_interval = by_interval;
        self.state = State::Promoting;
    }

    /// Hire and cooldown share a clock; the end of a hire also ends the rest.
    fn run_hire(&mut self, elapsed: u64) {
        let mut rested = self.cooldown.advance(elapsed);
        if self.hire.advance(elapsed) {
            rested |= self.cooldown.running();
            self.cooldown.left = 0;
            self.hire_ended = true;
        }
        if rested && self.state == State::Resting { self.set_state(State::Idle); }
    }

    pub fn spawn_balloon(&mut self, rng: &mut LogicRandom) {
        if !self.balloon {
            rng.draw(BALLOON);
            self.balloon = true;
        }
    }

    /// Every second world tick (0x5f20fe).
    pub fn tick(&mut self, rng: &mut LogicRandom) {
        self.run_hire(1);
        if self.state == State::Promoting {
            if self.promotion.running() && !self.paused && self.promotion.advance(1) {
                self.interval = interval();
                self.spawn_balloon(rng);
                self.set_state(State::Idle);
            }
        } else if !self.hire.running() && self.found.is_none() && self.interval.advance(1)
            && !self.hire_ended && self.state != State::New
        {
            self.promote(true, rng);
        }
        if self.hire.running() {
            self.hire_ended = false;
        } else if self.hire_ended && self.state == State::Idle && self.found.is_none() && self.goods.is_none() {
            self.promote(false, rng);
            self.hire_ended = false;
        }
    }

    /// Time during which the client did not run, in timer units. Walks end on
    /// their own clock. A promotion that would have started and ended
    /// meanwhile is skipped; one after an ended hire starts on the next tick.
    pub fn catch_up(&mut self, mut elapsed: u64) {
        while elapsed > 0 && self.moving() {
            let way = (center(self.state.target()) - self.position).length();
            let walk = (way as u64).div_ceil(integer(row(), "Speed").max(1) as u64).div_ceil(2);
            if walk > elapsed { break; }
            elapsed -= walk;
            self.run_timers(walk);
            self.arrive();
        }
        self.run_timers(elapsed);
    }

    fn run_timers(&mut self, elapsed: u64) {
        let mut rest = elapsed.saturating_sub(self.hire.left);
        self.run_hire(elapsed);
        if self.state == State::Promoting {
            let left = self.promotion.left;
            if self.promotion.advance(rest) {
                self.interval = interval();
                self.set_state(State::Idle);
            }
            rest = rest.saturating_sub(left);
        }
        if self.found.is_none() && self.state != State::Promoting && self.interval.advance(rest) {
            self.interval = interval();
        }
    }

    /// Development action: ends the current errand and rest, not the hire.
    pub fn finish(&mut self) {
        while self.moving() { self.arrive(); }
        self.cooldown.left = 0;
        if self.state == State::Resting { self.set_state(State::Idle); }
    }

    pub fn unlock(&mut self) {
        if self.state == State::Locked { self.state = State::Arriving; }
    }

    pub fn hire(&mut self, days: u32) {
        self.hire = Timer::new(days * DAY);
        self.cooldown.left = 0;
        self.interval = interval();
        self.set_state(State::Idle);
    }

    pub(in crate::replay) fn apply_booster(&mut self, kind: &str, seconds: u32, remaining: u32, pct: u32, remove: bool) {
        use super::super::boosters;
        let timer = if kind == "FreeTom" { &mut self.hire } else { &mut self.cooldown };
        let left = (timer.left.saturating_mul(66) / 1000).max(u64::from(timer.running())) as u32;
        if kind == "FreeTom" {
            if remove { self.run_hire(u64::from(remaining) * 1000 / 66); }
            else if self.hired() {
                self.hire = Timer::new(left.saturating_add(seconds));
                if self.state == State::Resting {
                    self.cooldown.left = 0;
                    self.set_state(State::Idle);
                }
            } else {
                self.hire = Timer::new(seconds);
                self.cooldown.left = 0;
                self.interval = interval();
                self.set_state(State::Idle);
            }
        } else if !remove {
            self.cooldown = Timer::new(boosters::reduced(left, pct));
        }
    }

    /// Draws a quantity and a price variation for every row (0x5c92bc).
    pub fn search(&mut self, item: u32, rng: &mut LogicRandom) {
        let value = definition(item).map_or(0, |row| integer(row, "DumbValue"));
        let offers = tables()["boy"].iter().map(|row| {
            let min = integer(row, "ItemCountMin");
            let count = min + rng.draw(integer(row, "ItemCountMax") - min);
            let variance = integer(row, "ItemVariance");
            let percent = 100 - variance + rng.draw(2 * variance);
            let price = percent.wrapping_mul(integer(row, "PriceCoefficient")).wrapping_mul(value).wrapping_mul(count) / 1000;
            (count as u32, price.max(1) as u32)
        }).collect();
        self.found = Some(Found { item, offers, selected: 0 });
        self.set_state(State::Searching);
    }

    pub fn buy(&mut self, index: usize) {
        if let Some(found) = &mut self.found { found.selected = index; }
        self.cooldown = Timer::new(integer(row(), "CooldownMinutes") as u32 * 60);
        self.set_state(State::Buying);
    }

    pub fn reject(&mut self) {
        self.found = None;
        if self.hire.running() {
            self.cooldown = Timer::new(integer(row(), "CancelMinutes") as u32 * 60);
            self.set_state(State::Resting);
        } else {
            self.set_state(State::Idle);
        }
    }

    pub fn collect(&mut self) {
        self.goods = None;
        if self.state == State::Idle && !self.moving() { self.set_state(State::Collected); }
    }

    /// Command 69: without a hire, Tom goes to sleep.
    pub fn sleep(&mut self) {
        self.found = None;
        self.set_state(State::Asleep);
    }

    /// Command 74.
    pub fn wake(&mut self) {
        self.found = None;
        self.set_state(State::Idle);
    }

    /// Command 75 follows a collection.
    pub fn collected(&mut self) { self.settle(); }
}

/// Applies `change` to the Tom saved among these farm objects.
fn edit(objects: &mut Vec<Value>, change: impl FnOnce(&mut Tom)) {
    let Some(mut tom) = Tom::load(objects.iter()) else { return };
    change(&mut tom);
    for value in tom.save() {
        match objects.iter_mut().find(|o| o["ID"] == value["ID"]) {
            Some(object) => *object = value,
            None => objects.push(value),
        }
    }
}

pub(in crate::replay) fn catch_up(objects: &mut Vec<Value>, elapsed: u64) {
    if elapsed > 0 { edit(objects, |tom| tom.catch_up(elapsed)); }
}

pub(in crate::replay) fn finish(objects: &mut Vec<Value>) { edit(objects, Tom::finish); }

#[cfg(test)]
mod tests {
    use super::*;

    /// A free-hired Tom, ready to search at an even or odd tick.
    fn hired() -> Tom {
        let mut tom = Tom::new(false);
        tom.arrive();
        tom.hire(3);
        tom
    }

    fn run(tom: &mut Tom, ticks: &mut u32, until: u32, rng: &mut LogicRandom) {
        while *ticks < until {
            tom.walk();
            if *ticks & 1 != 0 { tom.tick(rng); }
            *ticks += 1;
        }
    }

    // All expected values below come from the client's own code.
    #[test]
    fn farewell_balloon_is_spawned_once() {
        let (mut tom, mut rng) = (hired(), LogicRandom::new(7));
        tom.spawn_balloon(&mut rng);
        assert!(tom.balloon);
        assert_eq!(rng.draws, 1);
        tom.spawn_balloon(&mut rng);
        assert_eq!(rng.draws, 1);
    }

    #[test]
    fn full_errand_matches_client() {
        let (mut tom, mut tick, mut rng) = (Tom::new(false), 0, LogicRandom::new(1));
        let check = |tom: &Tom, state, x, y, hire, cooldown| {
            assert_eq!((tom.state, tom.position, tom.hire.left, tom.cooldown.left), (state, Point::new(x, y), hire, cooldown));
        };
        run(&mut tom, &mut tick, 1, &mut rng);
        check(&tom, State::Arriving, 331, 17664, 0, 0);
        run(&mut tom, &mut tick, 170, &mut rng);
        assert_eq!(tom.state, State::Arriving);
        run(&mut tom, &mut tick, 171, &mut rng);
        check(&tom, State::New, 13056, 17664, 0, 0);
        tom.hire(3);
        check(&tom, State::Idle, 13056, 17664, 3927272, 0);
        assert_eq!(tom.interval.left, 5236363);
        tom.search(2600000, &mut rng);
        assert_eq!(rng.draws, 5);
        run(&mut tom, &mut tick, 172, &mut rng);
        check(&tom, State::Searching, 13131, 17664, 3927271, 0);
        run(&mut tom, &mut tick, 690, &mut rng);
        check(&tom, State::Returning, 51968, 17664, 3927012, 0);
        run(&mut tom, &mut tick, 1209, &mut rng);
        check(&tom, State::Idle, 13056, 17664, 3926753, 0);
        let count = tom.found.as_ref().unwrap().offers[1].0;
        tom.buy(1);
        assert_eq!(tom.cooldown.left, 109090);
        run(&mut tom, &mut tick, 1728, &mut rng);
        check(&tom, State::Delivering, 51968, 17664, 3926493, 108830);
        assert_eq!(tom.goods, None);
        run(&mut tom, &mut tick, 2247, &mut rng);
        check(&tom, State::Idle, 13056, 17664, 3926234, 108571);
        assert_eq!((tom.goods, &tom.found), (Some((2600000, count)), &None));
        tom.collect();
        run(&mut tom, &mut tick, 2248, &mut rng);
        check(&tom, State::Collected, 13056, 17664, 3926233, 108570);
        tom.collected();
        run(&mut tom, &mut tick, 2249, &mut rng);
        check(&tom, State::Resting, 13109, 17717, 3926233, 108570);
        run(&mut tom, &mut tick, 2277, &mut rng);
        check(&tom, State::Resting, 14592, 19200, 3926219, 108556);
        tom.cooldown.left = 5;
        run(&mut tom, &mut tick, 2286, &mut rng);
        check(&tom, State::Idle, 14592, 19200, 3926214, 0);
        run(&mut tom, &mut tick, 2315, &mut rng);
        check(&tom, State::Idle, 13056, 17664, 3926200, 0);
        assert_eq!(rng.draws, 5);
    }

    #[test]
    fn offers_match_client() {
        for (item, before, after, offers) in [
            (400001, 0x9396e76c_u32, 0x528f1808_u32, [(2, 2), (4, 4), (9, 11)]),
            (1500000, 0x00000001_u32, 0xa7b88cfa_u32, [(2, 10), (4, 25), (9, 54)]),
            (1600000, 0x00000002_u32, 0xe3b0281a_u32, [(1, 2), (4, 8), (9, 19)]),
            (2200000, 0x12345678_u32, 0xf63ed55d_u32, [(2, 15), (5, 43), (9, 73)]),
            (2300000, 0x7fffffff_u32, 0xa7f5c5b4_u32, [(2, 31), (4, 68), (9, 154)]),
            (2400000, 0x80000000_u32, 0xdddd2b25_u32, [(1, 7), (5, 33), (9, 70)]),
            (2600000, 0xfffffffe_u32, 0xdd90626b_u32, [(1, 26), (5, 133), (9, 226)]),
            (2700000, 0xdeadbeef_u32, 0x414f9863_u32, [(2, 23), (5, 51), (9, 102)]),
        ] {
            let (mut tom, mut rng) = (hired(), LogicRandom::new(before as i32));
            tom.search(item, &mut rng);
            assert_eq!((rng.state as u32, rng.draws), (after, 5), "{item}");
            assert_eq!(tom.found.unwrap().offers, offers, "{item}");
        }
    }

    #[test]
    fn ended_hire_is_offered_again_once() {
        let (mut tom, mut rng) = (hired(), LogicRandom::new(7));
        tom.hire.left = 1;
        tom.tick(&mut rng);
        assert_eq!((tom.state, rng.draws, tom.hire_ended), (State::Promoting, 1, false));
        assert!((600..900).contains(&tom.promotion.seconds));
        assert_eq!(tom.interval.left, 5236362);
        tom.paused = true;
        let left = tom.promotion.left;
        tom.tick(&mut rng);
        assert_eq!(tom.promotion.left, left);
        tom.paused = false;
        // The balloon that ends the promotion is created, and drawn for, once.
        tom.promotion.left = 1;
        tom.tick(&mut rng);
        assert_eq!((tom.state, rng.draws), (State::Idle, 2));
        tom.interval.left = 1;
        tom.tick(&mut rng);
        assert_eq!((tom.state, tom.by_interval, rng.draws), (State::Promoting, true, 3));
        tom.promotion.left = 1;
        tom.tick(&mut rng);
        assert_eq!((tom.state, rng.draws), (State::Idle, 3));
    }

    #[test]
    fn hire_ending_during_an_errand_still_delivers() {
        let (mut tom, mut rng, mut tick) = (hired(), LogicRandom::new(7), 0);
        tom.search(2600000, &mut rng);
        run(&mut tom, &mut tick, 1038, &mut rng);
        tom.buy(0);
        tom.hire.left = 1;
        run(&mut tom, &mut tick, 1040, &mut rng);
        assert_eq!((tom.state, tom.cooldown.left, tom.hire_ended), (State::Buying, 0, true));
        run(&mut tom, &mut tick, 2076, &mut rng);
        assert_eq!((tom.state, tom.goods.unwrap().0), (State::Idle, 2600000));
        assert_eq!(rng.draws, 5);
        // He offers himself again only when the box is empty.
        tom.goods = None;
        run(&mut tom, &mut tick, 2078, &mut rng);
        assert_eq!((tom.state, rng.draws), (State::Promoting, 6));
    }

    #[test]
    fn save_round_trip_and_time_away() {
        let mut rng = LogicRandom::new(7);
        let mut tom = hired();
        let away = |tom: &Tom, elapsed| {
            let mut objects = tom.save().to_vec();
            catch_up(&mut objects, elapsed);
            objects
        };
        assert_eq!(tom.save(), [
            json!({"ID":7000000,"X":25,"Y":34,"State":3,"HireTimer":{"StartSeconds":259200,"TicksLeft":3927272},
                "IntervalOfferTimer":{"StartSeconds":345600,"TicksLeft":5236363}}),
            json!({"ID":7100000,"X":26,"Y":33}),
        ]);
        tom.search(2600000, &mut rng);
        tom.buy(2);
        // Out and back takes about 34 seconds.
        let saved = away(&tom, 100);
        assert_eq!((saved[0]["State"].as_u64(), saved[1].get("ItemID")), (Some(5), None));
        let saved = away(&tom, 109089);
        assert_eq!((&saved[0]["State"], &saved[0]["CooldownTimer"]["TicksLeft"]), (&json!(3), &json!(1)));
        assert_eq!((&saved[1]["ItemID"], &saved[1]["Count"]), (&json!(2600000), &json!(9)));
        assert_eq!(saved[0].get("FoundItemID"), None);
        // The hire ends; the client then starts the promotion itself.
        let saved = away(&tom, 3927272 + 1000);
        assert_eq!((&saved[0]["HireEnded"], saved[0].get("HireTimer")), (&json!(true), None));
        assert_eq!(saved[0]["IntervalOfferTimer"]["TicksLeft"], 5236363 - 1000);
        let reloaded = Tom::load(saved.iter()).unwrap();
        assert_eq!(reloaded.save().to_vec(), saved);
        assert_eq!(reloaded.goods, Some((2600000, 9)));
    }

    #[test]
    fn missing_or_malformed_state_loads() {
        assert!(Tom::load([json!({"ID":600000})].iter()).is_none());
        let tom = Tom::load([json!({"ID":7000000,"State":99,"FoundItemID":2600000,"FoundItemAmounts":[1],"FoundItemPrices":[]})].iter()).unwrap();
        assert_eq!((tom.state, tom.position, &tom.found, tom.goods), (State::Arriving, center(ENTRANCE), &None, None));
    }

    #[test]
    #[ignore = "requires external Tom reference vectors"]
    fn verify_external_offers() {
        let vectors: Vec<Value> = serde_json::from_slice(&std::fs::read(std::env::var("TOM_VECTORS").unwrap()).unwrap()).unwrap();
        for v in &vectors {
            let word = |key: &str| u32::from_str_radix(v[key].as_str().unwrap(), 16).unwrap();
            let (mut tom, mut rng) = (hired(), LogicRandom::new(word("rng_before") as i32));
            tom.search(v["item"].as_u64().unwrap() as u32, &mut rng);
            let (counts, prices): (Vec<_>, Vec<_>) = tom.found.unwrap().offers.into_iter().unzip();
            assert_eq!((json!(counts), json!(prices), rng.state as u32), (v["quantities"].clone(), v["totals"].clone(), word("rng_after")));
        }
        eprintln!("{} offers exact", vectors.len());
    }
}
