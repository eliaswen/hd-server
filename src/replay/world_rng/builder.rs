//! The builder girl who visits the renovator stand. A spawner checks every two
//! seconds whether she can come; she then walks in from the road and wanders
//! around the stand until her weekly stock runs out.
use super::{LogicRandom, Point, Value, integer, pets::{Area, Path}, tables};

const ENTRY: Point = Point::new(29 * 512, 74 * 512);
const GATE: Point = Point::new(28 * 512, 43 * 512);
/// The stand is always at this tile and has two tiles on each side.
const STAND: Point = Point::new(26, 40);
const HOUR: u32 = 3600;
const DAY: u32 = 24 * HOUR;
/// Pause in odd ticks before a straight path is planned again: five seconds.
const RETRY: i32 = 75;
pub(super) const LEVEL: u32 = 31;

/// Whether the stock is open: Monday 08:00 to Thursday 08:00 UTC (0x3b72e6,
/// 0xde3de). The Unix epoch was a Thursday, so Monday is day 4.
fn open(now: u32) -> bool {
    let since = (now % (7 * DAY) + 3 * DAY - 8 * HOUR) % (7 * DAY);
    (1..3 * DAY).contains(&since)
}

/// The client fills a missing stock on any day, except on Monday morning, when
/// it waits for the new one.
fn fills(now: u32) -> bool { !(4 * DAY..=4 * DAY + 8 * HOUR).contains(&(now % (7 * DAY))) }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State { Arriving, Approaching, Idle }

#[derive(Clone, Debug)]
struct Visitor {
    state: State,
    timer: i32,
    pos: Point,
    path: Path,
    retry: i32,
    facing: i32,
    mirrored: bool,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Builder {
    counter: u32,
    pub unlocked: bool,
    stocked: bool,
    visitor: Option<Visitor>,
}

fn setting(name: &str) -> i32 { tables()["builders"].first().map_or(0, |row| integer(row, name)) }

/// Idle time in odd ticks (0x38e66a). The client computes it in floats.
fn idle_time(rng: &mut LogicRandom) -> i32 {
    let min = setting("IdleTimeMinMS");
    let ms = min + rng.draw(setting("IdleTimeMaxMS") - min);
    (ms as f32 * 0.001 * (1000.0 / 66.0)) as i32
}

impl Visitor {
    fn go(&mut self, end: Point, area: &mut Area, land: &Value) {
        self.path.build(area.grid(land), self.pos, end, setting("MaxPathLength") as usize);
        if self.path.nodes.len() <= 2 { self.retry = RETRY; }
    }

    /// Picks a free tile below or right of the stand (0x22ce9e).
    fn wander(&mut self, area: &mut Area, land: &Value, rng: &mut LogicRandom) {
        let ring = [(0, 2), (1, 2), (2, 0), (2, 1), (2, 2)].map(|(x, y)| STAND + Point::new(x, y));
        let grid = area.grid(land);
        let free: Vec<_> = ring.into_iter().filter(|&p| grid.vacant(p)).collect();
        let tile = if free.is_empty() {
            let side = if self.mirrored { 1 } else { -1 };
            self.pos.scaled(1, 512) + Point::new(side, -side)
        } else {
            free[rng.draw(free.len() as i32) as usize]
        };
        let end = super::pets::offset(tile, rng);
        self.go(end, area, land);
        self.timer = idle_time(rng);
    }

    fn walk(&mut self, area: &mut Area, land: &Value) {
        if !self.path.active() { return; }
        let old = self.pos;
        self.pos = self.path.walk(old, setting("WalkSpeed"), false);
        let d = (self.pos.x - old.x) - (self.pos.y - old.y);
        if d != 0 && (self.facing <= 0 || d.abs() >= 11) { self.mirrored = d < 0; }
        self.facing = if self.facing <= 0 { 20 } else { self.facing - 1 };
        if self.path.active() && self.path.nodes.len() <= 2 && self.retry <= 0 {
            self.go(self.path.end, area, land);
        }
    }

    fn tick(&mut self, area: &mut Area, land: &Value, rng: &mut LogicRandom) {
        if self.state == State::Idle && self.timer <= 0 { self.wander(area, land, rng); }
        self.walk(area, land);
        if self.path.active() { return; }
        match self.state {
            State::Arriving => {
                self.state = State::Approaching;
                self.wander(area, land, rng);
            }
            State::Approaching => {
                self.state = State::Idle;
                self.timer = idle_time(rng);
            }
            State::Idle => {}
        }
    }
}

impl Builder {
    /// Runs on every tick: the spawner (0x680ff8, 0x346858), then the builder
    /// (0x712880).
    pub fn tick(&mut self, now: u32, area: &mut Area, land: &Value, rng: &mut LogicRandom) {
        self.counter += 1;
        if self.counter >= 60 {
            self.counter = 0;
            if self.visitor.is_none() && self.unlocked && open(now) {
                // The choice between the rows of the table, which has only one.
                rng.draw(1);
                let mut visitor = Visitor {
                    state: State::Arriving, timer: 0, pos: ENTRY, path: Path::default(),
                    retry: 0, facing: 0, mirrored: false,
                };
                visitor.go(GATE, area, land);
                self.visitor = Some(visitor);
            }
        }
        if let Some(visitor) = &mut self.visitor { visitor.tick(area, land, rng); }
    }

    /// Runs on odd ticks (0x1936a4).
    pub fn odd(&mut self, tick: u32, now: u32, rng: &mut LogicRandom) {
        if self.unlocked && !self.stocked && fills(now) {
            self.stocked = true;
            // The seed of the first stock (0x4c5ff2). For a farm that loads
            // unlocked, the startup draws of tick 1 include it.
            if tick > 1 { rng.draw(i32::MAX); }
        }
        let Some(visitor) = &mut self.visitor else { return };
        visitor.timer -= 1;
        visitor.retry -= 1;
        if visitor.state == State::Idle && !open(now) {
            // Nothing is drawn on the way out, and she cannot return before
            // the next stock.
            idle_time(rng);
            self.visitor = None;
        }
    }

    /// A new walk grid replans the current walk, or ends it when the goal can
    /// no longer be reached (0x18bb36).
    pub fn replan(&mut self, area: &mut Area, land: &Value) {
        let Some(visitor) = self.visitor.as_mut().filter(|v| v.path.active()) else { return };
        let grid = area.grid(land);
        let end = visitor.path.end;
        if grid.region(visitor.pos.scaled(1, 512)) == grid.region(end.scaled(1, 512)) {
            visitor.path.build(grid, visitor.pos, end, setting("MaxPathLength") as usize);
        } else {
            visitor.path = Path::default();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay::rng::TEST_DRAWS;
    use serde_json::json;

    /// 2026-12-28 08:00 UTC, the start of the stock in recorded sessions.
    const MONDAY: u32 = 1_798_444_800;

    /// The bounds drawn from tick `from` up to `to`, with their ticks. `words`
    /// sets the RNG before a tick, as other parts of the farm would.
    fn run(builder: &mut Builder, clock: u32, from: u32, to: u32, words: &[(u32, i32)]) -> Vec<(u32, i32)> {
        let land = json!([-1, -1, -1, -1, -1, -1, -1, -1]);
        let mut rng = LogicRandom::new(1);
        let mut area = Area::load(&[], &land, &mut rng, true);
        let mut draws = Vec::new();
        for tick in from..to {
            if let Some((_, word)) = words.iter().find(|(at, _)| *at == tick) { rng.state = *word; }
            let now = super::super::clock_at(clock, tick);
            TEST_DRAWS.with(|log| *log.borrow_mut() = Some(Vec::new()));
            builder.tick(now, &mut area, &land, &mut rng);
            if tick % 2 == 1 { builder.odd(tick, now, &mut rng); }
            let bounds = TEST_DRAWS.with(|log| log.borrow_mut().take().unwrap());
            draws.extend(bounds.into_iter().map(|bound| (tick, bound)));
        }
        draws
    }

    /// Times and RNG words from the client's own code, run on a recorded farm.
    #[test]
    fn visit_draws_match_the_client() {
        let mut builder = Builder { unlocked: true, ..Builder::default() };
        let words = [(1000, -1_767_015_328), (1044, 1_728_009_164), (2276, 1_779_129_159)];
        let draws = run(&mut builder, MONDAY + 3600, 0, 2900, &words);
        let wander = |tick| [5, 7, 7, 41600].map(|bound| (tick, bound));
        let expected: Vec<_> = [(59, 1)].into_iter().chain(wander(1000)).chain([(1044, 41600)]).chain(wander(2276)).collect();
        assert_eq!(draws, expected);
        let visitor = builder.visitor.unwrap();
        assert_eq!((visitor.pos.x, visitor.pos.y), (14028, 21657));
    }

    #[test]
    fn she_leaves_when_the_stock_runs_out() {
        // The stock ends 40 seconds after tick 0, on tick 1213.
        let mut builder = Builder { unlocked: true, ..Builder::default() };
        let words = [(1000, -1_767_015_328), (1044, 1_728_009_164)];
        let draws = run(&mut builder, MONDAY + 3 * DAY - 40, 0, 2000, &words);
        assert_eq!(draws.last(), Some(&(1213, 41600)));
        assert!(builder.visitor.is_none());
    }

    #[test]
    fn unlocking_during_play_draws_a_stock_seed() {
        let mut builder = Builder::default();
        assert!(run(&mut builder, MONDAY + 3600, 0, 66, &[]).is_empty());
        builder.unlocked = true;
        assert_eq!(run(&mut builder, MONDAY + 3600, 66, 130, &[]), [(67, i32::MAX), (119, 1)]);
    }

    #[test]
    fn stock_is_open_from_monday_to_thursday_morning() {
        for (offset, expected) in [(-1, false), (0, false), (1, true), (3 * DAY as i32 - 1, true),
            (3 * DAY as i32, false), (6 * DAY as i32, false), (7 * DAY as i32 + 1, true)] {
            assert_eq!(open((MONDAY as i32 + offset) as u32), expected, "{offset}");
        }
    }
}
