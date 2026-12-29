//! Visitors that walk to the farmhouse and ask for goods, and their spawner.
use super::{definition, integer, tables, LogicRandom, Point};
use crate::replay::{checksum::Step, visitors::{order_resources, OrderResource}};
use std::collections::BTreeMap;

/// The way from the road to the farmhouse, and back to the road.
const ARRIVE: [Point; 5] = [
    Point::new(0, 17408), Point::new(7786, 17408), Point::new(8234, 16896),
    Point::new(8234, 10752), Point::new(8810, 10240),
];
const LEAVE: [Point; 4] = [
    Point::new(9387, 10240), Point::new(9387, 16896), Point::new(10070, 17408), Point::new(52736, 17408),
];
/// The area in which visitors stand, above and around the end of the way in.
const STAND: Point = Point::new(LEAVE[0].x - ARRIVE[4].x + 0x280, 0x533);
/// How long a served visitor stays, in ticks.
const FAREWELL: i32 = 85;
/// `FreeCash`, the resource visitors pay with.
const PAYMENT: u32 = 1900131;

const LEVEL: u32 = 1900002;
const EMPTY_FIELD: u32 = 400000;
const BONUS_ITEMS: u32 = 22;
/// Classes of requested goods by storage building, in the client's order.
const SILO: [u32; 2] = [4, 61];
const BARN: [u32; 32] = [
    15, 23, 24, 25, 26, 27, 28, 29, 30, 22, 60, 66, 69, 82, 84, 101, 109, 117, 118, 119, 121,
    129, 145, 152, 153, 166, 167, 168, 169, 176, 177, 202,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::replay) struct Offer {
    pub item: u32,
    pub count: u32,
    pub price: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State { Arriving, Waiting, Leaving, Served }

#[derive(Clone, Debug)]
struct Visitor {
    instance: u32,
    person: u32,
    tutorial: bool,
    position: Point,
    mirrored: bool,
    state: State,
    /// Counts down on every tick and becomes negative.
    timer: i32,
    /// Next point of the current way.
    step: usize,
    /// The next spot to stand. The client marks "none" with x = -1 only.
    goal: Point,
    offer: Option<Offer>,
    gone: bool,
}

impl Visitor {
    fn new(instance: u32, person: u32, offer: Offer, tutorial: bool) -> Self {
        // Tutorial visitors start close to the farmhouse.
        let (position, step) = if tutorial {
            ((ARRIVE[2].scaled(4, 1) + ARRIVE[3].scaled(6, 1)).scaled(1, 10), 3)
        } else {
            (ARRIVE[0], 0)
        };
        Self {
            instance, person, tutorial, step, position, mirrored: false,
            state: State::Arriving, timer: 0, goal: Point::new(-1, -1), offer: Some(offer), gone: false,
        }
    }

    fn row(&self, column: &str) -> i32 {
        definition(self.person).map(|row| integer(row, column)).unwrap_or(0)
    }

    /// One step towards `target`, or the rest of the way.
    fn step_to(&self, target: Point) -> (Point, bool) {
        let speed = self.row("WalkSpeed");
        let way = target - self.position;
        let distance = way.length();
        if distance <= speed { (way, true) } else { (way.scaled(speed, distance), false) }
    }

    fn follow(&mut self, path: &[Point]) -> Point {
        let (movement, arrived) = self.step_to(path[self.step]);
        self.step += usize::from(arrived);
        movement
    }

    fn tick(&mut self, others: &[Point], rng: &mut LogicRandom) {
        self.timer -= 1;
        let mut movement = Point::default();
        if self.state == State::Arriving && self.step >= ARRIVE.len() {
            self.state = State::Waiting;
            self.goal.x = -1;
        }
        match self.state {
            State::Arriving => movement = self.follow(&ARRIVE),
            State::Leaving if self.step >= LEAVE.len() => {
                self.gone = true;
                return;
            }
            State::Leaving => movement = self.follow(&LEAVE),
            State::Served => if self.timer <= 0 { self.state = State::Leaving; },
            State::Waiting => {
                if self.goal.x == -1 && self.timer <= 0 { self.goal = Self::stand(others, rng); }
                if self.goal.x != -1 {
                    let (way, arrived) = self.step_to(self.goal);
                    movement = way;
                    if arrived {
                        self.timer = (rng.draw(3) + 1) * self.row("IdleTime");
                        self.goal.x = -1;
                    }
                }
            }
        }
        if movement.x != movement.y { self.mirrored = movement.x <= movement.y; }
        self.position = self.position + movement;
    }

    /// Picks a spot that is not too close to another visitor's goal.
    fn stand(others: &[Point], rng: &mut LogicRandom) -> Point {
        let mut goal = Point::default();
        for attempt in 0..300 {
            goal = Point::new(rng.draw(STAND.x) + ARRIVE[4].x - 512, rng.draw(STAND.y) + ARRIVE[4].y - STAND.y);
            let space = if attempt < 150 { 682 } else { 341 };
            if others.iter().all(|&other| (other - goal).length() >= space) { break; }
        }
        goal
    }

    fn leave(&mut self, served: bool) {
        if self.offer.is_none() || self.state != State::Waiting { return; }
        self.state = if served { State::Served } else { State::Leaving };
        self.timer = FAREWELL;
        self.step = 0;
        self.goal = Point::new(-1, -1);
        self.offer = None;
    }

    fn checksum(&self, steps: &mut Vec<Step>) {
        let int = |value: i32| Step::Int(value as u32);
        let offer = self.offer;
        steps.extend([
            int(self.position.x), int(self.position.y), Step::Int(self.instance), Step::Int(self.person),
            Step::Int(1), Step::Int(1), Step::Bool(self.mirrored), Step::Int(0),
            Step::Int(match self.state { State::Arriving => 0, State::Waiting => 1, State::Leaving => 2, State::Served => 3 }),
            int(self.timer), Step::Int(self.step as u32),
            Step::Int(offer.map_or(0, |o| o.count)), Step::Int(offer.map_or(u32::MAX, |o| o.item)),
            int(self.goal.x), int(self.goal.y),
            Step::Int(offer.map_or(0, |o| o.price)), Step::Int(offer.map_or(u32::MAX, |_| PAYMENT)),
            Step::Int(offer.map_or(0, |_| experience())),
            Step::Bool(self.gone), Step::Bool(true),
        ]);
    }
}

fn people() -> impl Iterator<Item = &'static super::Row> {
    // Rows without a name continue the previous person.
    tables()["people"].iter().filter(|r| r.get("Name").is_some_and(|s| !s.is_empty()))
}

fn config(column: &str) -> i32 { integer(&tables()["people_spawners"][0], column) }

pub(in crate::replay) fn experience() -> u32 { config("ConstantExp") as u32 }

#[derive(Clone, Debug, Default)]
pub(super) struct Spawner {
    timer: i32,
    threshold: i32,
    next: u32,
    /// Tutorial visitors of this session.
    tutorials: i32,
    pub disabled: bool,
    pub stats: BTreeMap<u32, u32>,
    visitors: Vec<Visitor>,
}

impl Spawner {
    pub fn redraw(&mut self, rng: &mut LogicRandom) {
        let min = config("MinSpawnTime") * 30;
        self.threshold = min + rng.draw(config("MaxSpawnTime") * 30 - min);
    }

    pub fn tick(&mut self, rng: &mut LogicRandom) {
        for i in 0..self.visitors.len() {
            let others: Vec<_> = self.visitors.iter().enumerate()
                .filter(|(j, _)| *j != i).map(|(_, v)| v.goal).collect();
            self.visitors[i].tick(&others, rng);
        }
        self.timer += 1;
        if self.timer >= self.threshold {
            self.timer = 0;
            self.redraw(rng);
            self.spawn(rng);
        }
        self.visitors.retain(|v| !v.gone);
    }

    fn spawn(&mut self, rng: &mut LogicRandom) {
        let present = self.visitors.iter().filter(|v| matches!(v.state, State::Arriving | State::Waiting)).count();
        let level = self.stat(LEVEL) as i32;
        let unlocked = level >= config("ForcedUnlockLevel")
            || level >= config("UnlockLevel") && self.tutorials >= config("MinTutorialPeopleToSpawnBeforeUnlock");
        if self.disabled || !unlocked || present >= config("MaxPeople") as usize { return; }
        let offer = self.offer(rng);
        // The client picks the person even without an offer.
        let people = people().count() as i32;
        let mut person = 0;
        for _ in 0..50 {
            person = 4900000 + rng.draw(people) as u32;
            if self.visitors.iter().all(|v| v.person != person) { break; }
        }
        if let Some(offer) = offer { self.add(person, offer, false); }
    }

    fn add(&mut self, person: u32, offer: Offer, tutorial: bool) {
        self.visitors.push(Visitor::new(4900000 + self.next, person, offer, tutorial));
        self.next += 1;
    }

    fn stat(&self, id: u32) -> u32 { self.stats.get(&id).copied().unwrap_or(0) }

    fn offer(&self, rng: &mut LogicRandom) -> Option<Offer> {
        let requested: Vec<_> = self.visitors.iter().filter_map(|v| v.offer).map(|o| o.item).collect();
        let silo = requested.iter().filter(|&&item| SILO.contains(&(item / 100000))).count();
        let barn = requested.len() - silo;
        let pool = match silo.cmp(&barn) {
            std::cmp::Ordering::Less => &SILO[..],
            std::cmp::Ordering::Greater => &BARN[..],
            std::cmp::Ordering::Equal => if rng.draw(2) == 0 { &SILO[..] } else { &BARN[..] },
        };
        let level = self.stat(LEVEL).max(1);
        let goods: Vec<&OrderResource> = pool.iter()
            .flat_map(|&class| order_resources().iter().filter(move |r| r.id / 100000 == class))
            .filter(|r| r.id != EMPTY_FIELD && r.unlock_level <= level && !requested.contains(&r.id))
            .collect();
        // Remember the goods with the largest stock. A new one replaces the
        // first of the smallest.
        let mut best: Vec<(u32, Option<&OrderResource>)> = vec![(0, None); config("GoodNumber").max(1) as usize];
        for &good in &goods {
            let stock = self.stat(good.id);
            let smallest = (0..best.len()).min_by_key(|&i| best[i].0).unwrap();
            if stock > best[smallest].0 { best[smallest] = (stock, Some(good)); }
        }
        let can_complete = rng.draw(100) < config("CanCompleteOrderChance");
        let (good, count) = if can_complete && best.iter().any(|(_, good)| good.is_some()) {
            let start = rng.draw(best.len() as i32) as usize;
            let (stock, good) = (0..best.len()).map(|i| best[(start + i) % best.len()])
                .find_map(|(stock, good)| Some((stock, good?)))?;
            let min = config("MinOrderSize");
            let percent = min + rng.draw(config("MaxOrderSize") - min);
            (good, stock * percent as u32 / 100)
        } else {
            let missing: Vec<_> = goods.into_iter()
                .filter(|r| r.id / 100000 != BONUS_ITEMS && self.stat(r.id) == 0).collect();
            if missing.is_empty() { return None; }
            let good = missing[rng.draw(missing.len() as i32) as usize];
            let budget = crate::replay::level_row(level).map(|row| integer(row, "GuestOrderValue")).unwrap_or(0);
            (good, budget as u32 / good.order_value.max(1))
        };
        let count = count.max(1);
        let price = u64::from(good.price()) * u64::from(count) * config("GoldMultiplier") as u64 / 100;
        Some(Offer { item: good.id, count, price: price as u32 })
    }

    /// A tutorial step brings its own visitor and sends away the previous one.
    pub fn start_tutorial(&mut self, step: u32) {
        let Some(name) = definition(step).ok().and_then(|r| r.get("PeopleOrder")).filter(|s| !s.is_empty()) else { return };
        let Some(order) = tables()["tutorial_people_orders"].iter().find(|r| r.get("Name") == Some(name)) else { return };
        let Ok((item, _)) = crate::game::starter::resolve(&order["Good"]) else { return };
        let Some(person) = people().position(|r| r["Name"] == order["PeopleName"]) else { return };
        let person = 4900000 + person as u32;
        self.visitors.retain(|v| !v.tutorial || v.person == person);
        if self.visitors.iter().any(|v| v.tutorial) { return; }
        let count = integer(order, "GoodAmount") as u32;
        // Unlike other visitors, they pay the plain price, and for at least one
        // good: the tutorial's own order asks for none.
        let price = order_resources().iter().find(|r| r.id == item).map_or(0, |r| r.price()) * count.max(1);
        self.tutorials += 1;
        self.add(person, Offer { item, count, price }, true);
    }

    pub fn leave(&mut self, instance: u32, served: bool) {
        if let Some(visitor) = self.visitors.iter_mut().find(|v| v.instance == instance) { visitor.leave(served); }
    }

    pub fn offer_of(&self, instance: u32) -> Option<Offer> {
        self.visitors.iter().find(|v| v.instance == instance)?.offer
    }

    pub fn is_empty(&self) -> bool { self.visitors.is_empty() }

    pub fn checksum(&self, steps: &mut Vec<Step>) {
        for visitor in &self.visitors { visitor.checksum(steps); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay::checksum;

    // RNG words, positions and checksums come from the client's own code. The
    // spawn and the first stand were also confirmed by a recorded live turn.
    fn spawner(state: u32) -> (Spawner, LogicRandom) {
        let stats = [
            (LEVEL, 9), (1500000, 4), (2400000, 15), (2400002, 1), (3000000, 1),
            (400001, 1), (400002, 2), (400003, 18), (400005, 10),
        ];
        let spawner = Spawner { timer: 15688, threshold: 15689, stats: stats.into(), ..Default::default() };
        (spawner, LogicRandom::new(state as i32))
    }

    #[test]
    fn visitor_arrives_with_the_client_offer_and_leaves() {
        let (mut spawner, mut rng) = spawner(0x9f5fce31);
        spawner.tick(&mut rng);
        assert_eq!((rng.state as u32, rng.draws, spawner.threshold), (0xd3702df5, 6, 7363));
        let offer = Offer { item: 1500000, count: 1, price: 11 };
        assert_eq!(spawner.offer_of(4900000), Some(offer));
        assert_eq!(spawner.visitors[0].person, 4900003);

        for _ in 15689..16222 { spawner.tick(&mut rng); }
        assert_eq!((spawner.visitors[0].position, spawner.visitors[0].step), (Point::new(8234, 16896), 3));
        spawner.leave(4900000, false); // too early to be declined
        assert!(spawner.offer_of(4900000).is_some());

        for _ in 16222..16657 { spawner.tick(&mut rng); }
        rng = LogicRandom::new(0x5ef96383);
        spawner.tick(&mut rng);
        let visitor = &spawner.visitors[0];
        assert_eq!((visitor.position, visitor.goal, visitor.timer), (Point::new(8825, 10236), Point::new(9119, 10151), -969));
        assert_eq!(rng.state as u32, 0x12bbcf92);

        spawner.leave(4900000, true);
        assert_eq!((spawner.visitors[0].state, spawner.visitors[0].timer), (State::Served, 85));
        assert_eq!(spawner.offer_of(4900000), None);
        for _ in 0..85 { spawner.tick(&mut rng); }
        assert_eq!((spawner.visitors[0].state, spawner.visitors[0].position), (State::Leaving, Point::new(8825, 10236)));
        for _ in 0..4000 { spawner.tick(&mut rng); }
        assert!(spawner.is_empty());
    }

    #[test]
    fn tutorial_visitor_asking_for_nothing_still_pays_for_one() {
        let (mut spawner, _) = spawner(1);
        spawner.start_tutorial(3600016);
        let wheat = order_resources().iter().find(|r| r.id == 400001).unwrap().price();
        assert!(wheat > 0);
        assert_eq!(spawner.offer_of(4900000), Some(Offer { item: 400001, count: 0, price: wheat }));
    }

    #[test]
    fn low_levels_draw_only_the_next_spawn_time() {
        for (level, tutorials, draws) in [(5, 2, 1), (8, 1, 1), (8, 2, 6), (9, 0, 6)] {
            let (mut spawner, mut rng) = spawner(0x9f5fce31);
            spawner.stats.insert(LEVEL, level);
            spawner.tutorials = tutorials;
            spawner.tick(&mut rng);
            assert_eq!(rng.draws, draws, "level {level}");
        }
    }

    #[test]
    fn visitor_and_shop_enter_the_checksum() {
        use crate::replay::extended::stat;
        let mut home = crate::game::starter::new_home().unwrap();
        for (name, value) in [("ExpLevel", 10), ("SiloRank", 2), ("WarehouseRank", 2)] {
            home.avatar_stats.insert(stat(name).unwrap(), value);
        }
        let mut world = super::super::World::load(&[], 0, 13, 10, &serde_json::Value::Null, true);
        let mut visitor = Visitor::new(4900000, 4900003, Offer { item: 1500000, count: 2, price: 22 }, false);
        visitor.position = Point::new(9400, 9883);
        visitor.goal = Point::new(-1, 9883);
        (visitor.state, visitor.timer, visitor.step) = (State::Waiting, 322, 5);
        world.visitors.visitors.push(visitor);
        let check = |world: &super::super::World, tick, rng: u32|
            checksum::estimate(&home, 0, tick, rng as i32, &world.checksum(&[])).unwrap();
        assert_eq!(check(&world, 17300, 0x98115180), 1165525479);
        world.visitors.leave(4900000, true);
        assert_eq!(check(&world, 17301, 0xb32275fe), 3815137034);
    }
}
