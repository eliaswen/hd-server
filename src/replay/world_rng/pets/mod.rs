//! Runtime pet state. Reservations, precise positions and animation timers
//! are reconstructed on load; only the client's save fields are persisted.
pub(super) mod grid;
mod path;

use super::{LogicRandom, Object, Point, Row, Value, class, coordinate, definition, flag, integer, truthy};
use grid::{Grid, HEIGHT, WIDTH};
pub(super) use path::Path;
use serde_json::json;
use std::sync::Arc;

/// Fixed objects the client adds on its first tick when the save lacks them, in
/// that order (0x5291d0). The first two come before the animal spawner.
pub(super) const STARTUP_FIXED: [u32; 13] = [56, 40, 71, 91, 74, 103, 124, TOWN_REQUEST_BOARD, 204, 163, 174, 175, 223];
pub(super) const BEFORE_SPAWNER: usize = 2;
pub(super) const TOWN_REQUEST_BOARD: u32 = 157;

const IDLE: i32 = 0;
const MOVE: i32 = 1;
const IDLE_HUNGRY: i32 = 2;
const MOVE_HUNGRY: i32 = 3;
const RUN: i32 = 4;
const SLEEP: i32 = 5;
const EAT: i32 = 6;
const BOWL: i32 = 1;
const AFTER_EATING: i32 = 2;
const BED: i32 = 3;
const WHISTLE: i32 = 4;

fn point(value: &Value) -> Point {
    Point::new(coordinate(value, "X"), coordinate(value, "Y"))
}

fn pick(rng: &mut LogicRandom, len: usize) -> usize {
    (rng.draw(len as i32) as u32 as usize) % len
}

fn center(p: Point) -> Point { p.scaled(512, 1) + Point::new(256, 256) }

pub(super) fn offset(p: Point, rng: &mut LogicRandom) -> Point {
    let mut draw = || (rng.draw(7) * 512 + 1024) / 10;
    p.scaled(512, 1) + Point::new(draw(), draw())
}

#[derive(Clone, Debug)]
struct Habitat {
    id: u32,
    row: &'static Row,
    corner: Point,
    size: Point,
    mirrored: bool,
    bowls: Vec<bool>,
    owners: Vec<Option<u32>>,
    beds: Vec<Option<u32>>,
    residents: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Slot { None, Bowl, Bed }

#[derive(Clone, Copy)]
struct Approach {
    state: i32,
    force: bool,
    prefer_slot: bool,
    slot: Slot,
    habitat: Option<usize>,
}

impl Approach {
    fn new(state: i32, slot: Slot, habitat: Option<usize>) -> Self {
        Self { state, slot, habitat, force: true, prefer_slot: slot == Slot::Bowl }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Target {
    #[cfg_attr(not(test), allow(dead_code))]
    tile: Option<Point>,
    end: Option<Point>,
    extra: Option<Point>,
}

impl Habitat {
    fn load(object: &Object) -> Option<Self> {
        let v = &object.value;
        let row = definition(v["ID"].as_u64()? as u32).ok()?;
        let capacity = integer(row, "Capacity");
        if !(1..=1000).contains(&capacity) { return None; }
        let capacity = capacity as usize;
        let mirrored = truthy(&v["Mirrored"]);
        let mut size = Point::new(integer(row, "TileWidth"), integer(row, "TileHeight"));
        if mirrored { std::mem::swap(&mut size.x, &mut size.y); }
        Some(Self { id: object.instance, row, corner: point(v), size, mirrored,
            bowls: (0..capacity).map(|i| truthy(&v["Bowls"][i])).collect(),
            owners: vec![None; capacity], beds: vec![None; capacity], residents: 0 })
    }

    fn accepts(&self, pet: &Pet) -> bool { self.row.get("Name") == pet.row.get("Habitat") }

    /// The side of the bowls, which an eating pet also faces.
    fn feeds_right(&self) -> bool { self.mirrored ^ flag(self.row, "FeedOnRightSide") }

    fn release(&mut self, pet: u32) {
        release(&mut self.owners, pet);
        release(&mut self.beds, pet);
    }

    fn bowl_for(&self, owner: Option<u32>) -> Option<usize> {
        (0..self.residents).find(|&i| self.bowls[i] && self.owners[i] == owner)
    }

    fn reserve(&mut self, pet: &Pet, slot: Slot) -> bool {
        if !self.accepts(pet) { return false; }
        let owner = Some(pet.id);
        match slot {
            Slot::None => true,
            Slot::Bowl => {
                let Some(i) = self.bowl_for(owner).or_else(|| self.bowl_for(None)) else { return false };
                self.owners[i] = owner;
                release(&mut self.beds, pet.id);
                true
            }
            Slot::Bed => {
                let Some(i) = self.beds.iter().position(|&o| o == owner)
                    .or_else(|| self.beds.iter().position(Option::is_none)) else { return false };
                self.beds[i] = owner;
                release(&mut self.owners, pet.id);
                true
            }
        }
    }

    fn owned_bowl(&self, pet: u32) -> Option<usize> {
        self.owners[..self.residents].iter().rposition(|&o| o == Some(pet))
    }
}

fn release(slots: &mut [Option<u32>], pet: u32) {
    for slot in slots.iter_mut().filter(|o| **o == Some(pet)) { *slot = None; }
}

#[derive(Clone, Debug)]
struct Pet {
    id: u32,
    row: &'static Row,
    pos: Point,
    state: i32,
    goal: i32,
    timer: i32,
    fed: u64,
    fed_seconds: u32,
    habitat: Option<usize>,
    path: Path,
    facing: i32,
    mirrored: bool,
    own_farm: bool,
}

impl Pet {
    fn load(object: &Object) -> Option<Self> {
        let v = &object.value;
        Some(Self {
            id: object.instance, row: definition(v["ID"].as_u64()? as u32).ok()?,
            pos: center(point(v)), state: v["State"].as_i64().unwrap_or(0).clamp(0, 6) as i32,
            goal: v["SubState"].as_i64().unwrap_or(0).clamp(0, 4) as i32,
            timer: 0, fed: crate::replay::timers::remaining(&v["T"]),
            fed_seconds: v["T"]["StartSeconds"].as_u64().unwrap_or(0) as u32,
            habitat: usize::try_from(v["Habitat"].as_i64().unwrap_or(0)).ok(),
            path: Path::default(), facing: 0, mirrored: truthy(&v["Mirrored"]), own_farm: true,
        })
    }

    fn tile(&self) -> Point { self.pos.scaled(1, 512) }

    fn hungry(&self) -> bool { self.own_farm && self.fed == 0 }

    fn leave(&mut self, habitats: &mut [Habitat]) {
        if let Some(h) = self.habitat.take() { habitats[h].release(self.id); }
    }

    fn set_state(&mut self, wanted: i32, force: bool, habitats: &mut [Habitat], rng: &mut LogicRandom) {
        let state = match (wanted, self.hungry()) {
            (IDLE, true) => IDLE_HUNGRY,
            (MOVE, true) => MOVE_HUNGRY,
            _ => wanted,
        };
        if state == self.state && !force { return; }
        self.state = state;
        self.goal = 0;
        self.facing = 0;
        let (min, max) = match state {
            IDLE | IDLE_HUNGRY => ("StateIdleMinMS", "StateIdleMaxMS"),
            MOVE | MOVE_HUNGRY => ("StateMoveMinMS", "StateMoveMaxMS"),
            RUN => ("StateRunMinMS", "StateRunMaxMS"),
            SLEEP => ("StateSleepMinMS", "StateSleepMaxMS"),
            _ => ("StateEatMinMS", "StateEatMaxMS"),
        };
        let min = integer(self.row, min);
        self.timer = (min + rng.draw(integer(self.row, max) - min)) / 66;
        if matches!(state, IDLE | IDLE_HUNGRY) { self.leave(habitats); }
        if matches!(state, IDLE | IDLE_HUNGRY | SLEEP | EAT) { self.path = Path::default(); }
    }

    fn nearest(&self, habitats: &[Habitat]) -> Option<usize> {
        habitats.iter().enumerate().filter(|(_, h)| h.accepts(self))
            .min_by_key(|(_, h)| (h.corner - self.tile()).squared()).map(|(i, _)| i)
    }

    fn random_tile(&self, grid: &Grid, habitats: &[Habitat], rng: &mut LogicRandom) -> Option<Point> {
        let centre = self.habitat.or_else(|| self.nearest(habitats)).map_or(self.tile(), |i| {
            let h = &habitats[i];
            h.corner + Point::new(h.size.x >> 1, h.size.y >> 1)
        });
        let radius = integer(self.row, if self.hungry() { "MaxDistanceFromHouseHungry" } else { "MaxDistanceFromHouse" });
        let region = grid.region(self.tile());
        let candidates: Vec<_> = grid.queues[region].iter().copied().filter(|&i| {
            grid.walk[i] && (grid::tile(i) - centre).squared() < radius.saturating_mul(radius)
        }).collect();
        if !candidates.is_empty() { return Some(grid::tile(candidates[pick(rng, candidates.len())])); }
        let x0 = (centre.x - radius).max(0);
        let y0 = (centre.y - radius).max(0);
        let x1 = (centre.x + radius).min(WIDTH);
        let y1 = (centre.y + radius).min(HEIGHT);
        for (x0, x1, y0, y1) in [(x0, x1, y0, y1), (0, WIDTH, 0, HEIGHT)] {
            for _ in 0..999 {
                let x = x0 + rng.draw(x1 - x0);
                let y = y0 + rng.draw(y1 - y0);
                let i = (y * WIDTH + x).clamp(0, WIDTH * HEIGHT - 1) as usize;
                if grid.walk[i] { return Some(grid::tile(i)); }
            }
        }
        None
    }

    fn cap(&self) -> usize { integer(self.row, "MaxPathLength").max(2) as usize }

    fn go(&mut self, grid: &Grid, target: Target) {
        if let Some(end) = target.end { self.path.build(grid, self.pos, end, self.cap()); }
        if let Some(extra) = target.extra { self.path.append(extra, self.cap()); }
    }

    fn wander_target(&mut self, wanted: i32, force: bool, grid: &Grid, habitats: &mut [Habitat], rng: &mut LogicRandom) -> Target {
        let Some(tile) = self.random_tile(grid, habitats, rng) else { return Target::default() };
        self.leave(habitats);
        self.set_state(wanted, force, habitats, rng);
        Target { tile: Some(tile), end: Some(offset(tile, rng)), extra: None }
    }

    fn wander(&mut self, wanted: i32, force: bool, grid: &Grid, habitats: &mut [Habitat], rng: &mut LogicRandom) {
        let target = self.wander_target(wanted, force, grid, habitats, rng);
        self.go(grid, target);
    }

    fn approach_target(&mut self, approach: Approach, grid: &Grid, habitats: &mut [Habitat], rng: &mut LogicRandom) -> Target {
        let Approach { state, force, prefer_slot, slot, habitat } = approach;
        let chosen = habitat.filter(|&i| habitats[i].reserve(self, slot)).or_else(|| {
            habitats.iter_mut().position(|h| h.reserve(self, slot))
        });
        if chosen != self.habitat { self.leave(habitats); }
        self.habitat = chosen;
        let Some(i) = chosen else { return self.wander_target(state, force, grid, habitats, rng) };
        let region = grid.region(self.tile());
        self.set_state(state, force, habitats, rng);
        let h = &habitats[i];
        let (x, y, w, height) = (h.corner.x, h.corner.y, h.size.x, h.size.y);
        let mut ring = Vec::new();
        if region != 0 {
            let mut add = |p, weight| {
                if grid.region(p) == region { ring.extend(std::iter::repeat_n(p, weight)); }
            };
            for tx in x - 1..=x + w {
                add(Point::new(tx, y + height), 3);
                add(Point::new(tx, y - 1), 1);
            }
            for ty in y..y + height {
                add(Point::new(x + w, ty), 3);
                add(Point::new(x - 1, ty), 1);
            }
        }
        let tile = (!ring.is_empty()).then(|| ring[pick(rng, ring.len())]);
        let random = tile.map(|tile| offset(tile, rng));
        let side = h.feeds_right();
        let delta = integer(h.row, "FeedTileOffset");
        let q = if side { Point::new(x + w + delta, y) } else { Point::new(x, y + height + delta) };
        let mut at = Point::new(q.x.clamp(0, WIDTH - 1), q.y.clamp(0, HEIGHT - 1)).scaled(512, 1);
        let capacity = h.bowls.len();
        let slot_index = h.owned_bowl(self.id).unwrap_or(self.id as usize % 100000 % capacity) as i32;
        if side { at.y += w * slot_index * 512 / capacity as i32; }
        else { at.x += height * slot_index * 512 / capacity as i32; }
        let (end, extra) = match random {
            None => (at, None),
            Some(random) if !prefer_slot => (random, None),
            Some(_) if grid.region(at.scaled(1, 512)) == region => (at, None),
            Some(random) => (random, Some(at)),
        };
        Target { tile, end: Some(end), extra }
    }

    fn approach(&mut self, approach: Approach, grid: &Grid, habitats: &mut [Habitat], rng: &mut LogicRandom) {
        let target = self.approach_target(approach, grid, habitats, rng);
        self.go(grid, target);
    }

    fn resume(&mut self, goal: i32, habitat: Option<usize>, grid: &Grid, habitats: &mut [Habitat], rng: &mut LogicRandom) {
        match goal {
            BOWL => self.approach(Approach::new(RUN, Slot::Bowl, habitat), grid, habitats, rng),
            AFTER_EATING => self.wander(RUN, true, grid, habitats, rng),
            BED => self.approach(Approach::new(RUN, Slot::Bed, habitat), grid, habitats, rng),
            WHISTLE => self.approach(Approach::new(RUN, Slot::None, habitat), grid, habitats, rng),
            _ => {
                if let Some(i) = habitat {
                    match self.state {
                        SLEEP => { habitats[i].reserve(self, Slot::Bed); }
                        EAT => { habitats[i].reserve(self, Slot::Bowl); }
                        _ => self.leave(habitats),
                    }
                }
                self.set_state(self.state, true, habitats, rng);
            }
        }
        self.goal = goal;
    }

    /// Plans a running pet's walk again after the ground or its habitat changed.
    fn repath(&mut self, grid: &Grid, habitats: &mut [Habitat], rng: &mut LogicRandom) {
        if !self.path.active() { return; }
        if self.goal != 0 {
            self.resume(self.goal, self.habitat, grid, habitats, rng);
        } else if grid.region(self.tile()) != grid.region(self.path.end.scaled(1, 512)) {
            self.path = Path::default();
        } else {
            self.path.build(grid, self.pos, self.path.end, self.cap());
        }
    }

    fn ai(&mut self, grid: &Grid, habitats: &mut [Habitat], rng: &mut LogicRandom) {
        self.timer = 0;
        match (self.state, self.goal) {
            (IDLE | IDLE_HUNGRY, _) => {
                self.leave(habitats);
                self.wander(MOVE, false, grid, habitats, rng);
            }
            (MOVE | MOVE_HUNGRY | RUN, BOWL) => {
                if let Some(h) = self.habitat.map(|i| &mut habitats[i])
                    && let Some(i) = h.owned_bowl(self.id).filter(|&i| h.bowls[i])
                {
                    h.bowls[i] = false;
                    self.mirrored = h.feeds_right();
                    self.set_state(EAT, false, habitats, rng);
                    self.fed_seconds = integer(self.row, "FedDurationMinutes").max(0) as u32 * 60;
                    self.fed = u64::from(self.fed_seconds) * 1000 / 66;
                } else {
                    self.leave(habitats);
                    self.set_state(IDLE, false, habitats, rng);
                }
            }
            (MOVE | MOVE_HUNGRY | RUN, AFTER_EATING) => self.resume(BED, self.habitat, grid, habitats, rng),
            (MOVE | MOVE_HUNGRY | RUN, BED) => self.set_state(SLEEP, false, habitats, rng),
            (MOVE | MOVE_HUNGRY | RUN, _) => {
                self.leave(habitats);
                self.set_state(IDLE, false, habitats, rng);
            }
            (EAT, _) => {
                self.leave(habitats);
                self.resume(AFTER_EATING, None, grid, habitats, rng);
            }
            _ => {}
        }
    }

    fn walk(&mut self) -> bool {
        let speed = match self.state {
            MOVE => "Speed",
            MOVE_HUNGRY => "HungrySpeed",
            RUN => "RunSpeed",
            _ => return false,
        };
        if self.path.active() {
            let old = self.pos;
            self.pos = self.path.walk(old, integer(self.row, speed), self.goal == 0 && self.timer <= 0);
            let d = (self.pos.x - old.x) - (self.pos.y - old.y);
            if d != 0 && (self.facing <= 0 || d.abs() >= 11) { self.mirrored = d < 0; }
            self.facing = if self.facing <= 0 { 20 } else { self.facing - 1 };
        }
        !self.path.active()
    }

    fn odd(&mut self, grid: &Grid, habitats: &mut [Habitat], rng: &mut LogicRandom) {
        if self.state == SLEEP { return; }
        self.fed = self.fed.saturating_sub(1);
        if self.hungry() && self.goal != BOWL {
            for i in 0..habitats.len() {
                let h = &habitats[i];
                if h.accepts(self) && (h.bowl_for(None).is_some() || h.bowl_for(Some(self.id)).is_some()) {
                    self.resume(BOWL, Some(i), grid, habitats, rng);
                }
            }
        }
        self.timer = (self.timer - 1).max(0);
        if !self.path.active() && self.timer == 0 { self.ai(grid, habitats, rng); }
    }
}

#[derive(Clone, Debug)]
pub(in crate::replay) struct Area {
    pets: Vec<Pet>,
    habitats: Vec<Habitat>,
    grid: Option<Arc<Grid>>,
    objects: Arc<Vec<Object>>,
    fixed: Vec<u32>,
    saved_fixed: Vec<u32>,
    box_tile: Option<Point>,
    wheel: Option<Point>,
    initial_grid: bool,
}

impl Area {
    pub fn load(objects: &[Object], bits: &Value, rng: &mut LogicRandom, own_farm: bool) -> Self {
        // The saved wheel registers its load-time footprint before it starts
        // moving. A wheel created on tick zero registers the parking footprint.
        let wheel = objects.iter().find(|o| class(o) == 74).and_then(|o| match o.value["State"].as_i64() {
            Some(4) => Some(Point::new(0, 35)),
            Some(3 | 5) => Some(Point::new(101, 35)),
            _ => None,
        });
        let mut area = Self {
            pets: objects.iter().filter(|o| class(o) == 78).filter_map(Pet::load).collect(),
            habitats: objects.iter().filter(|o| class(o) == 79).filter_map(Habitat::load).collect(),
            grid: None, objects: Arc::new(objects.to_vec()), fixed: Vec::new(),
            saved_fixed: objects.iter().map(class).filter(|kind| STARTUP_FIXED.contains(kind)).collect(),
            box_tile: None, wheel, initial_grid: true,
        };
        area.recount();
        if !area.pets.is_empty() {
            // A saved index counts every class-79 object, including an unknown row.
            let ids: Vec<_> = objects.iter().filter(|o| class(o) == 79).map(|o| o.instance).collect();
            let grid = Arc::new(Grid::build(objects, bits, [], wheel, true));
            for pet in &mut area.pets {
                pet.own_farm = own_farm;
                pet.habitat = pet.habitat.and_then(|i| ids.get(i))
                    .and_then(|id| area.habitats.iter().position(|h| h.id == *id));
                pet.resume(pet.goal, pet.habitat, &grid, &mut area.habitats, rng);
            }
            area.grid = Some(grid);
        }
        area
    }

    fn recount(&mut self) {
        let mut counts = std::collections::BTreeMap::new();
        for pet in &self.pets { *counts.entry(pet.row.get("Habitat")).or_insert(0) += 1; }
        for h in &mut self.habitats {
            let left = counts.entry(h.row.get("Name")).or_insert(0);
            h.residents = (*left).min(h.bowls.len());
            *left -= h.residents;
        }
    }

    pub fn remember(&mut self, objects: &[Object]) {
        self.objects = Arc::new(objects.to_vec());
        if objects.iter().any(|o| class(o) == 53) { self.box_tile = None; }
    }

    pub fn rebuild(&mut self, bits: &Value, rng: &mut LogicRandom) {
        self.initial_grid = false;
        // Without pets the grid is built only when something asks for it.
        self.grid = None;
        if self.pets.is_empty() { return; }
        let grid = self.build_grid(bits);
        for pet in &mut self.pets { pet.repath(&grid, &mut self.habitats, rng); }
        self.grid = Some(grid);
    }

    fn build_grid(&self, bits: &Value) -> Arc<Grid> {
        let box_object = self.box_tile.map(|p| Object {
            instance: 5300000, value: json!({"ID":5300000,"X":p.x,"Y":p.y}),
            harvested: false, state: Value::Null,
        });
        let mut objects = self.objects.as_ref().clone();
        objects.extend(box_object);
        Arc::new(Grid::build(&objects, bits, self.fixed.iter().copied(), self.wheel, self.initial_grid))
    }

    /// The current walk grid.
    pub(in crate::replay::world_rng) fn grid(&mut self, bits: &Value) -> &Grid {
        if self.grid.is_none() { self.grid = Some(self.build_grid(bits)); }
        self.grid.as_ref().unwrap()
    }

    pub fn add_fixed(&mut self, kind: u32, bits: &Value, rng: &mut LogicRandom) {
        self.fixed.push(kind);
        if !self.saved_fixed.contains(&kind) { self.rebuild(bits, rng); }
    }

    pub fn spawn_box(&mut self, tile: Point, bits: &Value, rng: &mut LogicRandom) {
        self.box_tile = Some(tile);
        self.rebuild(bits, rng);
    }

    pub fn remove_box(&mut self) {
        self.box_tile = None;
        if self.objects.iter().any(|o| class(o) == 53) {
            self.objects = Arc::new(self.objects.iter().filter(|o| class(o) != 53).cloned().collect());
        }
    }

    pub fn place_habitat(&mut self, object: &Object) {
        self.habitats.extend(Habitat::load(object));
    }

    pub fn buy(&mut self, object: &Object, pos: Point, objects: &[Object], bits: &Value, rng: &mut LogicRandom) {
        let Some(mut pet) = Pet::load(object) else { return };
        pet.pos = pos;
        pet.habitat = None;
        self.pets.push(pet);
        self.remember(objects);
        let grid = self.grid.get_or_insert_with(|| Arc::new(Grid::build(objects, bits, self.fixed.iter().copied(), self.wheel, self.initial_grid)));
        self.pets.last_mut().unwrap().approach(Approach::new(MOVE, Slot::None, None), grid, &mut self.habitats, rng);
        self.recount();
    }

    /// Applies a move or flip. A flip sends the pets with a slot here on a new
    /// path at once (0x190be2), on the grid from before any rebuild.
    pub fn update_habitat(&mut self, object: &Object, flip: bool, rng: &mut LogicRandom) {
        let Some(i) = self.habitats.iter().position(|h| h.id == object.instance) else { return };
        let Some(shape) = Habitat::load(object) else { return };
        let h = &mut self.habitats[i];
        h.corner = shape.corner;
        h.size = shape.size;
        h.mirrored = shape.mirrored;
        if flip && let Some(grid) = &self.grid {
            for slot in (0..self.habitats[i].bowls.len()).rev() {
                let h = &self.habitats[i];
                for owner in [h.owners[slot], h.beds[slot]].into_iter().flatten() {
                    if let Some(pet) = self.pets.iter_mut().find(|p| p.id == owner) {
                        pet.repath(grid, &mut self.habitats, rng);
                    }
                }
            }
        }
    }

    pub fn step(&mut self, odd: bool, rng: &mut LogicRandom) {
        let Some(grid) = &self.grid else { return };
        for pet in &mut self.pets {
            if odd { pet.odd(grid, &mut self.habitats, rng); }
            else if pet.walk() { pet.ai(grid, &mut self.habitats, rng); }
        }
    }

    pub fn can_place(&self, objects: &[Object], bits: &Value, pos: Point, size: Point) -> bool {
        self.grid.as_deref().map_or_else(
            || Grid::build(objects, bits, self.fixed.iter().copied(), self.wheel, self.initial_grid).can_place(pos, size.x, size.y),
            |grid| grid.can_place(pos, size.x, size.y),
        )
    }

    pub fn fits(&self, fixed: &[Object], bits: &Value, rects: &[(Point, Point)]) -> bool {
        Grid::build(fixed, bits, self.fixed.iter().copied(), self.wheel, self.initial_grid).fits(rects)
    }

    pub fn fill(&mut self, instance: u32) -> anyhow::Result<()> {
        let h = self.habitats.iter_mut().find(|h| h.id == instance)
            .ok_or_else(|| anyhow::anyhow!("pet habitat not found (client error 2)"))?;
        let i = (0..h.residents).find(|&i| {
            !h.bowls[i] && !self.pets.iter().any(|p| Some(p.id) == h.owners[i] && p.state == EAT)
        }).ok_or_else(|| anyhow::anyhow!("no fillable bowl (client error 3)"))?;
        h.bowls[i] = true;
        h.owners[i] = None;
        Ok(())
    }

    pub fn tap(&mut self, instance: u32, wake: bool, rng: &mut LogicRandom) -> anyhow::Result<Option<&'static Row>> {
        let pet = self.pets.iter_mut().find(|p| p.id == instance)
            .ok_or_else(|| anyhow::anyhow!("pet not found (client error 2)"))?;
        anyhow::ensure!((pet.state == SLEEP) == wake, "pet is in the wrong sleep state (client error 3)");
        anyhow::ensure!(wake || pet.state != EAT, "pet is eating (client error 4)");
        anyhow::ensure!(wake || pet.goal == 0, "pet is occupied (client error 5)");
        pet.wander(RUN, true, self.grid.as_deref().unwrap(), &mut self.habitats, rng);
        Ok((wake && pet.state != SLEEP).then_some(pet.row))
    }

    pub fn whistle_candidates(&self, instance: u32) -> anyhow::Result<Vec<u32>> {
        let h = self.habitats.iter().find(|h| h.id == instance)
            .ok_or_else(|| anyhow::anyhow!("pet habitat not found (client error 2)"))?;
        anyhow::ensure!(h.residents != 0, "pet habitat has no residents (client error 3)");
        Ok(self.pets.iter().rev().map(|p| p.id).collect())
    }

    pub fn whistle(&mut self, instance: u32, pet: u32, rng: &mut LogicRandom) -> Option<&'static Row> {
        let i = self.habitats.iter().position(|h| h.id == instance)?;
        let p = self.pets.iter_mut().find(|p| p.id == pet)?;
        if p.goal != 0 || p.state == EAT || !self.habitats[i].accepts(p) { return None; }
        let asleep = p.state == SLEEP;
        p.resume(WHISTLE, Some(i), self.grid.as_deref()?, &mut self.habitats, rng);
        asleep.then_some(p.row)
    }

    #[cfg(test)]
    pub fn snapshot(&self) -> (Value, Value) {
        let pets: Vec<_> = self.pets.iter().map(|p| json!({
            "fed":p.fed,"goal":p.goal,"habitat":p.habitat.map_or(-1, |i| i as i32),
            "state":p.state,"timer":p.timer,"x":p.pos.x,"y":p.pos.y,
        })).collect();
        let indices = |slots: &[Option<u32>]| slots.iter().map(|o| {
            o.and_then(|id| self.pets.iter().position(|p| p.id == id))
        }).collect::<Vec<_>>();
        let habitats: Vec<_> = self.habitats.iter().map(|h| json!({
            "bowls":h.bowls[..h.residents],
            "residents":{"bed":indices(&h.beds[..h.residents]),"bowl":indices(&h.owners[..h.residents])}
        })).collect();
        (json!(pets), json!(habitats))
    }

    pub fn save(&self, objects: &mut [Object]) {
        let ids: Vec<_> = objects.iter().filter(|o| class(o) == 79).map(|o| o.instance).collect();
        for object in objects {
            if let Some(pet) = self.pets.iter().find(|p| p.id == object.instance) {
                let p = pet.tile();
                let habitat = pet.habitat.and_then(|i| ids.iter().position(|&id| self.habitats[i].id == id));
                let v = object.value.as_object_mut().unwrap();
                v.insert("X".into(), json!(p.x));
                v.insert("Y".into(), json!(p.y));
                v.insert("Habitat".into(), json!(habitat.map_or(-1, |i| i as i32)));
                for (key, value) in [
                    ("State", (pet.state != 0).then(|| json!(pet.state))),
                    ("SubState", (pet.goal != 0).then(|| json!(pet.goal))),
                    ("T", (pet.fed != 0).then(|| json!({"TicksLeft":pet.fed,"StartSeconds":pet.fed_seconds}))),
                    ("Mirrored", pet.mirrored.then(|| json!(true))),
                ] {
                    if let Some(value) = value { v.insert(key.into(), value); }
                    else { v.remove(key); }
                }
                if v.get("Name").and_then(Value::as_str) == Some("") { v.remove("Name"); }
            } else if let Some(h) = self.habitats.iter().find(|h| h.id == object.instance) {
                object.value["Bowls"] = json!(h.bowls);
            }
        }
    }
}

#[cfg(test)]
mod tests;
