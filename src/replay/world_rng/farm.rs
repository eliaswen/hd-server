use super::{LogicRandom, Point, Object, definition, integer, flag, coordinate, tables};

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
        let pieces = &tables()["animal_habitat_pieces"];
        let mut blocked = Vec::new();
        for part in tables()["animal_habitats"].iter().skip_while(|r| *r != row)
            .enumerate().take_while(|(i, r)| *i == 0 || r["Name"].is_empty()).map(|(_, r)| r)
        {
            if pieces.iter().any(|p| p["Name"] == part["Piece"] && !flag(p, "Fence")) {
                blocked.push(Point::new(integer(part, "PieceTileX"), integer(part, "PieceTileY")));
            }
        }
        Some(Self { instance: object.instance, width, height, blocked, reserved: Vec::new() })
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
    target: Point,
    min_idle: i32,
    idle_range: i32,
    speed: i32,
    state: i32,
    previous: i32,
    timer: i32,
    moving: bool,
    fed: bool,
    left: u64,
}

impl Animal {
    pub fn load(object: &Object, habitats: &[Habitat], rng: &mut LogicRandom) -> Option<Self> {
        let v = &object.value;
        let row = definition(v["ID"].as_u64()? as u32).ok()?;
        let min_idle = integer(row, "StateIdleMinMS");
        let habitat = habitats.get(v["AnimalHabitatIndex"].as_u64().unwrap_or(0) as usize)?.instance;
        let mut animal = Self {
            instance: object.instance, habitat,
            position: Point::new(coordinate(v, "X") * 512 + 256, coordinate(v, "Y") * 512 + 256),
            target: Point::default(), min_idle,
            idle_range: integer(row, "StateIdleMaxMS") - min_idle,
            speed: integer(row, "MovementSpeed"),
            state: 0, previous: -1, timer: 0, moving: false,
            fed: v["Fed"] == true, left: super::super::timers::remaining(&v["Timer"]),
        };
        let state = animal.production_state();
        if state != -1 {
            animal.state = state;
            animal.timer = min_idle + rng.draw(animal.idle_range);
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
        if state == 3 && !self.place(habitat, rng) {
            self.state = 1;
        }
        self.timer = self.min_idle + rng.draw(self.idle_range);
    }

    pub fn fast(&mut self, habitat: &mut Habitat, rng: &mut LogicRandom) {
        if !self.moving {
            if self.production_state() == -1 && self.timer <= 0 {
                self.set(3, habitat, rng);
            }
        } else {
            let d = self.target - self.position;
            let r = d.length();
            if 2 * self.speed >= 10 * r {
                self.position = self.target;
                let state = self.production_state();
                self.set(if state == -1 { 1 } else { state }, habitat, rng);
            } else {
                self.position += d.scaled(2 * self.speed, 10 * r);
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
        }
        let feeding = !self.fed && fed;
        self.fed = fed;
        if feeding && self.left > 0 {
            self.set(3, habitat, rng);
        }
    }
}
