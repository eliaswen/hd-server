//! The delivery truck's drive. Butterflies, foxes, frogs and fish avoid it.
use super::Point;

const TICKS_PER_TILE: i32 = 9;
/// Loading time before the truck leaves, in tiles of driving.
const LOADING: i32 = 4;
const OUT: [Point; 4] = [Point::new(17, 21), Point::new(17, 32), Point::new(14, 35), Point::new(-15, 35)];
const BACK: [Point; 6] = [
    Point::new(30, 74), Point::new(30, 38), Point::new(27, 35),
    Point::new(20, 35), Point::new(17, 32), Point::new(17, 21),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State { Parked, Leaving, Returning }

#[derive(Clone, Debug)]
pub(super) struct Truck {
    state: State,
    ticks: i32,
}

impl Truck {
    /// A truck saved while away drives on from the start of that leg.
    pub fn load(saved_state: i64) -> Self {
        let state = match saved_state {
            2 => State::Leaving,
            3 => State::Returning,
            _ => State::Parked,
        };
        Self { state, ticks: 0 }
    }

    /// Where the truck stands on the driveway.
    pub fn parked() -> Point { OUT[0].scaled(512, 1) }

    pub fn leave(&mut self) {
        *self = Self { state: State::Leaving, ticks: 0 };
    }

    pub fn tick(&mut self) {
        let (path, loading, next) = match self.state {
            State::Parked => return,
            State::Leaving => (&OUT[..], LOADING, State::Returning),
            State::Returning => (&BACK[..], 0, State::Parked),
        };
        self.ticks += 1;
        let tiles: i32 = (1..path.len()).map(|i| tiles(path, i)).sum();
        if self.ticks >= (tiles + loading) * TICKS_PER_TILE {
            *self = Self { state: next, ticks: 0 };
        }
    }

    /// The position while driving; a parked truck is ignored.
    pub fn position(&self) -> Option<Point> {
        match self.state {
            State::Parked => None,
            State::Leaving => Some(along(&OUT, LOADING, self.ticks)),
            State::Returning => Some(along(&BACK, 0, self.ticks)),
        }
    }
}

/// Straights and quarter turns alternate, starting with a straight.
fn is_turn(leg: usize) -> bool { leg % 2 == 0 }

/// The length of the leg that ends at `path[leg]`.
fn tiles(path: &[Point], leg: usize) -> i32 {
    let d = path[leg] - path[leg - 1];
    if is_turn(leg) { (d.x.abs() + d.y.abs()) * 5 / 6 } else { d.length() }
}

fn along(path: &[Point], loading: i32, mut ticks: i32) -> Point {
    ticks = (ticks - loading * TICKS_PER_TILE).max(0);
    let mut leg = 1;
    while leg + 1 < path.len() && ticks >= tiles(path, leg) * TICKS_PER_TILE {
        ticks -= tiles(path, leg) * TICKS_PER_TILE;
        leg += 1;
    }
    let (from, to) = (path[leg - 1], path[leg]);
    let d = to - from;
    let duration = tiles(path, leg) * TICKS_PER_TILE;
    if !is_turn(leg) {
        return from.scaled(512, 1) + d.scaled(ticks * 512, duration);
    }
    let angle = ticks * 90 / duration;
    let half = |a: i32, b: i32| (a * b) >> 1;
    // The final turn back onto the driveway starts horizontally.
    if leg == 4 {
        let turn = Point::heading(angle + 270, 1024);
        Point::new(from.x * 512 + half(turn.x, d.x), to.y * 512 + half(turn.y, d.y))
    } else {
        let turn = Point::heading(angle, 1024);
        Point::new(to.x * 512 + half(turn.x, -d.x), from.y * 512 + half(turn.y, d.y))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drive_matches_client_positions() {
        for (state, ticks, x, y) in [
            (State::Leaving, 0, 8704, 10752),
            (State::Leaving, 36, 8704, 10752),
            (State::Leaving, 37, 8704, 10808),
            (State::Leaving, 134, 8704, 16327),
            (State::Leaving, 135, 8704, 16384),
            (State::Leaving, 150, 8498, 17152),
            (State::Leaving, 179, 7222, 17918),
            (State::Leaving, 180, 7168, 17920),
            (State::Leaving, 440, -7623, 17920),
            (State::Returning, 0, 15360, 37888),
            (State::Returning, 323, 15360, 19513),
            (State::Returning, 324, 15360, 19456),
            (State::Returning, 350, 14769, 18245),
            (State::Returning, 369, 13824, 17920),
            (State::Returning, 400, 12061, 17920),
            (State::Returning, 432, 10240, 17920),
            (State::Returning, 450, 9337, 17626),
            (State::Returning, 477, 8704, 16384),
            (State::Returning, 575, 8704, 10809),
        ] {
            assert_eq!(Truck { state, ticks }.position(), Some(Point::new(x, y)), "{state:?} {ticks}");
        }
        let mut truck = Truck::load(1);
        truck.leave();
        for _ in 0..441 { truck.tick(); }
        assert_eq!((truck.state, truck.ticks), (State::Returning, 0));
        for _ in 0..576 { truck.tick(); }
        assert_eq!(truck.position(), None);
    }
}
