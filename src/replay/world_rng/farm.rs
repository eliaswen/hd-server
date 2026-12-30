use super::{LogicRandom, Point, Object, Row, Step, definition, integer, flag, coordinate, object_checksum, truthy as flag_value, tables};

/// The rows that list a habitat's pieces, one piece each.
fn parts(object: &Object) -> impl Iterator<Item = &'static Row> {
    let row = object.value["ID"].as_u64().and_then(|id| definition(id as u32).ok());
    tables()["animal_habitats"].iter()
        .skip_while(move |r| row != Some(*r))
        .enumerate()
        .take_while(|(i, r)| *i == 0 || r["Name"].is_empty())
        .map(|(_, r)| r)
}

/// A piece's row number and row.
fn piece(part: &Row) -> Option<(u32, &'static Row)> {
    (0..).zip(&tables()["animal_habitat_pieces"]).find(|(_, p)| p["Name"] == part["Piece"])
}

/// Adds the pieces the client creates for a habitat: its building, trough and
/// fences, last row first. They sit inside the habitat, and their positions
/// are relative to it. `next` counts the pieces of all habitats.
pub(super) fn piece_checksum(object: &Object, next: &mut u32, steps: &mut Vec<Step>) {
    let Some(row) = object.value["ID"].as_u64().and_then(|id| definition(id as u32).ok()) else { return };
    let limit = |tile: i32, size: &str| (tile * 512).min(integer(row, size) * 512 - 1);
    let parts: Vec<_> = parts(object).collect();
    for part in parts.into_iter().rev() {
        let Some((index, piece)) = piece(part) else { continue };
        let mirrored = flag(part, "PieceMirrored");
        let mut size = Point::new(integer(piece, "TileWidth"), integer(piece, "TileHeight"));
        if mirrored { std::mem::swap(&mut size.x, &mut size.y); }
        let position = Point::new(
            limit(integer(part, "PieceTileX"), "TileWidth"),
            limit(integer(part, "PieceTileY"), "TileHeight"),
        );
        steps.extend(object_checksum(1200000 + *next, 1200000 + index, position, size, mirrored, object.instance));
        *next += 1;
    }
}

#[derive(Clone, Debug)]
pub(super) struct Habitat {
    pub instance: u32,
    width: i32,
    height: i32,
    blocked: Vec<Point>,
    reserved: Vec<(u32, Point)>,
}

impl Habitat {
    pub fn load(object: &Object) -> Option<Self> {
        let id = object.value["ID"].as_u64()? as u32;
        let row = definition(id).ok()?;
        let width = integer(row, "TileWidth").max(1);
        let height = integer(row, "TileHeight").max(1);
        let mut blocked = Vec::new();
        for part in parts(object) {
            if piece(part).is_some_and(|(_, p)| !flag(p, "Fence")) {
                blocked.push(Point::new(integer(part, "PieceTileX"), integer(part, "PieceTileY")));
            }
        }
        Some(Self { instance: object.instance, width, height, blocked, reserved: Vec::new() })
    }

    pub fn clear_reservations(&mut self) { self.reserved.clear(); }

    /// What the habitat adds to the turn checksum after its own fields: its
    /// pieces, its animals and both together (0x5797e2).
    pub fn checksum_counts(&self, object: &Object, animals: &[Animal]) -> [u32; 3] {
        let pieces = parts(object).filter(|part| piece(part).is_some()).count() as u32;
        let animals = animals.iter().filter(|a| a.habitat == self.instance).count() as u32;
        [pieces, animals, pieces + animals]
    }

    pub fn retain_reservations(&mut self, animals: &[Animal]) {
        self.reserved.retain(|(id, _)| animals.iter().any(|a| a.instance == *id));
    }

    fn open(&self, p: Point) -> bool {
        p.x >= 0 && p.x < self.width && p.y >= 0 && p.y < self.height
            && !self.blocked.contains(&p) && !self.reserved.iter().any(|(_, target)| *target == p)
    }

    fn pick(&self, rng: &mut LogicRandom) -> Option<Point> {
        let count = self.width * self.height;
        let start = rng.draw(count);
        (0..count).map(|i| (start + i).rem_euclid(count))
            .map(|i| Point::new(i % self.width, i / self.width))
            .find(|&p| self.open(p))
    }

    fn nearest(&self, from: Point) -> Option<Point> {
        let mut best = None;
        for dy in 0..self.height {
            for dx in 0..self.width {
                let p = Point::new((from.x + dx) % self.width, (from.y + dy) % self.height);
                let distance = (p - from).squared();
                if self.open(p) && best.is_none_or(|(d, _)| distance < d) {
                    best = Some((distance, p));
                }
            }
        }
        best.map(|(_, p)| p)
    }

    fn clear(&self, mut from: Point, mut to: Point) -> bool {
        if (to.x, to.y) < (from.x, from.y) {
            std::mem::swap(&mut from, &mut to);
        }
        let d = to - from;
        let n = d.x.abs().max(d.y.abs());
        let mut previous = from;
        for i in 0..=n {
            let p = if n == 0 {
                from
            } else if d.x.abs() >= d.y.abs() {
                Point::new(from.x + i * d.x.signum(), ((from.y << 14) + i * ((d.y << 14) / n)) >> 14)
            } else {
                Point::new(((from.x << 14) + i * ((d.x << 14) / n)) >> 14, from.y + i * d.y.signum())
            };
            if !self.open(p) || (p.x != previous.x && p.y != previous.y
                && !(self.open(Point::new(previous.x, p.y)) && self.open(Point::new(p.x, previous.y)))) {
                return false;
            }
            previous = p;
        }
        true
    }
}

#[derive(Clone, Debug)]
pub(super) struct Animal {
    pub instance: u32,
    pub habitat: u32,
    position: Point,
    /// Turned by the last step of a walk. Only the turn checksum sees it.
    mirrored: bool,
    target: Point,
    min_idle: i32,
    idle_range: i32,
    min_panic: i32,
    panic_range: i32,
    speed: i32,
    panic_speed: i32,
    selected: bool,
    state: i32,
    previous: i32,
    timer: i32,
    moving: bool,
    fed: bool,
    left: u64,
    total: u64,
}

fn total_time(timer: &serde_json::Value) -> u64 {
    timer["StartSeconds"].as_u64().unwrap_or(0) * 1000 / 66
}

impl Animal {
    fn new(object: &Object, habitats: &[Habitat]) -> Option<Self> {
        let v = &object.value;
        let row = definition(v["ID"].as_u64()? as u32).ok()?;
        let min_idle = integer(row, "StateIdleMinMS");
        let min_panic = integer(row, "StatePanicMinMS");
        let habitat = habitats.get(v["AnimalHabitatIndex"].as_u64().unwrap_or(0) as usize)?.instance;
        Some(Self {
            instance: object.instance, habitat,
            position: Point::new(coordinate(v, "X") * 512 + 256, coordinate(v, "Y") * 512 + 256),
            target: Point::default(), min_idle, mirrored: flag_value(&v["Mirrored"]),
            idle_range: integer(row, "StateIdleMaxMS") - min_idle,
            min_panic,
            panic_range: integer(row, "StatePanicMaxMS") - min_panic,
            speed: integer(row, "MovementSpeed"),
            panic_speed: integer(row, "PanicMovementSpeed"),
            selected: false,
            state: 0, previous: -1, timer: 0, moving: false,
            fed: v["Fed"] == true, left: super::super::timers::remaining(&v["Timer"]), total: total_time(&v["Timer"]),
        })
    }

    pub fn checksum(&self, data_id: u32, steps: &mut Vec<Step>) {
        // Animals cover no tiles.
        steps.extend(object_checksum(self.instance, data_id, self.position, Point::default(), self.mirrored, self.habitat));
    }

    pub fn load(object: &Object, habitats: &[Habitat], rng: &mut LogicRandom) -> Option<Self> {
        let mut animal = Self::new(object, habitats)?;
        let state = animal.production_state();
        if state != -1 {
            animal.state = state;
            animal.timer = animal.min_idle + rng.draw(animal.idle_range);
        }
        Some(animal)
    }

    /// A bought animal is dropped on the open tile nearest to `at`, given
    /// relative to its habitat (0x35ff06). It draws no timer until its next
    /// production check.
    pub fn buy(object: &Object, habitats: &[Habitat], at: Point, rng: &mut LogicRandom) -> Option<Self> {
        let mut animal = Self::new(object, habitats)?;
        let habitat = habitats.iter().find(|h| h.instance == animal.habitat)?;
        let tile = Point::new(at.x / 512, at.y / 512);
        animal.position = at;
        if let Some(nearest) = habitat.nearest(tile) {
            let mut offset = |wanted, found| found * 512 + if wanted == found { 255 } else { rng.draw(511) };
            animal.position.x = offset(tile.x, nearest.x);
            animal.position.y = offset(tile.y, nearest.y);
        }
        Some(animal)
    }

    fn production_state(&self) -> i32 {
        if !self.fed { 4 } else if self.left == 0 { 5 } else { -1 }
    }

    fn place(&mut self, habitat: &mut Habitat, rng: &mut LogicRandom) -> bool {
        habitat.reserved.retain(|(instance, _)| *instance != self.instance);
        let current = Point::new(self.position.x >> 9, self.position.y >> 9);
        for remaining in (0..15).rev() {
            let Some(tile) = habitat.pick(rng).or_else(|| habitat.pick(rng)) else { return false };
            if remaining > 0 && !habitat.clear(current, tile) {
                continue;
            }
            self.target = if tile.x > 0 && tile.x < habitat.width - 1 && tile.y > 0 && tile.y < habitat.height - 1 {
                Point::new(tile.x * 512 + (rng.draw(7) * 512 + 1024) / 10,
                    tile.y * 512 + (rng.draw(7) * 512 + 1024) / 10)
            } else {
                let edge = |c, last| c * 512 + if c == 0 { 358 } else if c == last { 153 } else { 256 };
                Point::new(edge(tile.x, habitat.width - 1), edge(tile.y, habitat.height - 1))
            };
            habitat.reserved.push((self.instance, tile));
            self.moving = true;
            return true;
        }
        false
    }

    fn set(&mut self, state: i32, habitat: &mut Habitat, rng: &mut LogicRandom) {
        self.moving = false;
        self.state = state;
        if matches!(state, 2 | 3) && !self.place(habitat, rng) {
            self.state = 1;
        }
        // A failed panic keeps the panic duration.
        let (min, range) = if state == 2 { (self.min_panic, self.panic_range) } else { (self.min_idle, self.idle_range) };
        self.timer = min + rng.draw(range);
    }

    /// The production state, or what a growing animal does next.
    fn next_state(&self, growing: i32) -> i32 {
        match self.production_state() { -1 => growing, state => state }
    }

    /// Tapping the enclosure makes every animal in it run (0x16c0b8).
    pub fn panic(&mut self, habitat: &mut Habitat, rng: &mut LogicRandom) {
        self.set(2, habitat, rng);
    }

    /// A selected animal stops and stays in place until it is deselected (0x24289c).
    pub fn select(&mut self, selected: bool, habitat: &mut Habitat, rng: &mut LogicRandom) {
        if self.selected != selected {
            self.selected = selected;
            self.set(self.next_state(1), habitat, rng);
        }
    }

    /// Whole percent of the production time that has passed (0x193a1c).
    pub fn progress(&self) -> Option<u64> {
        let done = self.total.saturating_sub(self.left);
        (self.fed && self.left > 0).then(|| (done * 1000).checked_div(self.total).unwrap_or(1000) / 10)
    }

    pub fn fast(&mut self, habitat: &mut Habitat, rng: &mut LogicRandom) {
        let wander = if self.selected { 1 } else { 3 };
        if !self.moving {
            if self.production_state() == -1 && self.timer <= 0 {
                self.set(wander, habitat, rng);
            }
        } else {
            let speed = if self.state == 2 { self.panic_speed } else { self.speed };
            let d = self.target - self.position;
            let r = d.length();
            let reached = 2 * speed >= 10 * r;
            if (speed > 0 && !reached) || (speed <= 0 && self.timer > 0) {
                if r > 0 && speed > 0 {
                    let step = d.scaled(2 * speed, 10 * r);
                    // 0x56c9c4: the animal faces the way of its step.
                    if step.x != step.y { self.mirrored = step.x < step.y; }
                    self.position += step;
                }
            } else {
                if reached {
                    self.position = self.target;
                }
                self.moving = false;
                if self.state != 2 {
                    self.set(self.next_state(1), habitat, rng);
                } else if self.timer > 0 {
                    self.place(habitat, rng);
                } else {
                    self.set(self.next_state(wander), habitat, rng);
                }
            }
        }
        self.timer -= 33;
    }

    pub fn odd(&mut self, habitat: &mut Habitat, rng: &mut LogicRandom) {
        self.left = self.left.saturating_sub(1);
        let state = self.production_state();
        if state != self.previous {
            self.previous = state;
            if state != -1 && state != self.state {
                self.set(state, habitat, rng);
            }
        }
    }

    pub fn update(&mut self, before: &Object, after: &Object, habitat: &mut Habitat, rng: &mut LogicRandom) {
        let fed = after.value["Fed"] == true;
        if before.value["Timer"] != after.value["Timer"] || self.fed != fed {
            self.left = super::super::timers::remaining(&after.value["Timer"]);
            self.total = total_time(&after.value["Timer"]);
        }
        let feeding = !self.fed && fed;
        self.fed = fed;
        if feeding && self.left > 0 {
            self.set(3, habitat, rng);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn object(instance: u32, id: u32) -> Object {
        Object { instance, value: json!({"ID":id,"X":1,"Y":1}), harvested: false, state: serde_json::Value::Null }
    }
    #[test]
    fn habitat_pieces_match_the_client() {
        let mut steps = Vec::new();
        let mut next = 0;
        piece_checksum(&object(1100000, 1100000), &mut next, &mut steps);
        assert_eq!(next, 12);
        let expected = |x, y, instance, piece, width, height, mirrored| {
            object_checksum(instance, piece, Point::new(x, y), Point::new(width, height), mirrored, 1100000)
        };
        // The first front fence, and the chicken coop at the habitat's corner.
        assert_eq!(format!("{:?}", &steps[..8]), format!("{:?}", expected(1024, 1535, 1200000, 1200000, 1, 0, true)));
        assert_eq!(format!("{:?}", &steps[88..]), format!("{:?}", expected(0, 0, 1200011, 1200002, 1, 1, false)));
    }

    fn herd(habitat: u32, animal: u32, positions: &[(i32, i32)]) -> (Habitat, Vec<Animal>) {
        let mut habitat = Habitat::load(&object(1100000, habitat)).unwrap();
        let animals = positions.iter().zip(1300000..).map(|(&(x, y), instance)| {
            let mut value = object(instance, animal);
            value.value["Fed"] = json!(true);
            value.value["Timer"] = json!({"TicksLeft":1000});
            let mut animal = Animal::new(&value, std::slice::from_ref(&habitat)).unwrap();
            animal.position = Point::new(x, y);
            habitat.reserved.push((instance, Point::new(x >> 9, y >> 9)));
            animal
        }).collect();
        (habitat, animals)
    }

    // The RNG words in these tests come from the client's own code.
    #[test]
    fn enclosure_tap_forgets_reservations_and_scatters_animals_last_to_first() {
        for (habitat, animal, positions, before, after, draws) in [
            (1100000, 1300000, &[(1177,768),(768,819),(358,1177),(768,358),(768,1177),(1177,358)][..], 0x232b0300u32, 0xa6b755fbu32, 14),
            (1100001, 1300001, &[(623,1288),(768,1689),(921,614),(1689,1280),(1382,1382)][..], 0xa6b755fb, 0xe147d62c, 27),
        ] {
            let (mut habitat, mut animals) = herd(habitat, animal, positions);
            let mut rng = LogicRandom::new(before as i32);
            habitat.clear_reservations();
            for animal in animals.iter_mut().rev() { animal.panic(&mut habitat, &mut rng); }
            assert_eq!((rng.state as u32, rng.draws), (after, draws));
            assert!(animals.iter().all(|a| a.timer >= a.min_panic));
        }
    }

    #[test]
    fn bought_animals_land_on_the_nearest_open_tile() {
        for (x, y, before, after, draws) in [
            (6164, 11530, 0xc8c8a942u32, 0xc8c8a942u32, 0),
            (5355, 11639, 0x45b4d35b, 0x242bca34, 1),
            (5162, 11404, 0x1fb0d735, 0xaf98c65e, 1),
        ] {
            let habitat = Habitat::load(&object(1100000, 1100000)).unwrap();
            let mut rng = LogicRandom::new(before as i32);
            let at = Point::new(x - 10 * 512, y - 21 * 512);
            let animal = Animal::buy(&object(1300000, 1300000), std::slice::from_ref(&habitat), at, &mut rng).unwrap();
            assert_eq!((rng.state as u32, rng.draws), (after, draws));
            assert!(habitat.open(Point::new(animal.position.x >> 9, animal.position.y >> 9)));
            assert_eq!(animal.timer, 0);
        }
    }

    #[test]
    fn a_selected_animal_waits_until_it_is_deselected() {
        let (mut habitat, mut animals) = herd(1100000, 1300000, &[(768, 819), (358, 1177)]);
        let mut rng = LogicRandom::new(0x232b0300);
        let select = |animals: &mut [Animal], habitat: &mut Habitat, rng: &mut LogicRandom, id: u32| {
            for animal in animals.iter_mut().rev() { animal.select(animal.instance == id, habitat, rng); }
        };
        select(&mut animals, &mut habitat, &mut rng, 1300000);
        assert_eq!(rng.draws, 1);
        select(&mut animals, &mut habitat, &mut rng, 1300000);
        assert_eq!(rng.draws, 1);
        for _ in 0..2000 { animals[0].fast(&mut habitat, &mut rng); }
        assert_eq!((animals[0].position, animals[0].state), (Point::new(768, 819), 1));
        select(&mut animals, &mut habitat, &mut rng, 1300001);
        assert!(!animals[0].selected && animals[1].selected);
    }
}
