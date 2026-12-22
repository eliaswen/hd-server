use super::{Landmark, Point, LogicRandom, ambient::{Animal, Entry, Lists}, definition, integer, tables};

const WIDTH: i32 = 85;
const HEIGHT: i32 = 71;
const CENTER: Point = Point::new(WIDTH * 256, HEIGHT * 256);

#[derive(Clone, Copy, Debug)]
struct Wave {
    kind: usize,
    gap: i32,
    budget: i32,
    cap: i32,
    delay: i32,
    life: i32,
    calls: i32,
    age: i32,
    since: i32,
    used: i32,
    overtime: i32,
    done: bool,
}
const SLOTS: [[i32; 4]; 6] = [[0,-1,-1,-1], [1,-1,-1,-1], [2,-1,-1,-1], [3,-1,-1,-1], [4,-1,-1,-1], [0,1,3,4]];

#[derive(Clone, Debug, Default)]
pub(super) struct Spawner {
    wave: Option<Wave>,
    wheel: i32,
    pub roll: i32,
    pub dirty: bool,
    pub lists: [Lists; 5],
}

fn pick<'a>(all: &[&'a Landmark], predicate: impl Fn(&Landmark) -> bool, rng: &mut LogicRandom) -> Option<&'a Landmark> {
    if all.is_empty() { return None; }
    let start = rng.draw(all.len() as i32) as usize;
    (0..all.len()).map(|i| all[(start + i) % all.len()]).find(|o| predicate(o))
}

fn entries<'a>(objects: impl IntoIterator<Item = &'a Landmark>, radius_squared: i32) -> Vec<Entry> {
    objects.into_iter().map(|o| Entry { center: o.center(), radius_squared }).collect()
}

impl Spawner {
    pub fn rebuild(&mut self, landmarks: &[Landmark], rng: &mut LogicRandom) {
        let classes = |classes: &[u32]| -> Vec<&Landmark> {
            classes.iter().flat_map(|&class| landmarks.iter().filter(move |o| o.class == class)).collect()
        };
        let forests = classes(&[5]);
        let trees: Vec<_> = forests.iter().copied().filter(|o| o.forest_type == 0).collect();
        let rocks: Vec<_> = forests.iter().copied().filter(|o| o.forest_type == 1).collect();
        let ponds: Vec<_> = forests.iter().copied().filter(|o| o.forest_type == 2).collect();
        let decorations = classes(&[3]);
        let butterflies: Vec<_> = decorations.iter().copied().filter(|o| o.butterflies).collect();
        let frogs: Vec<_> = decorations.iter().copied().filter(|o| o.frogs).collect();
        let base = classes(&[6,10,11,14,18,21,4,35]);
        let mut with_board = base.clone();
        with_board.extend(classes(&[32]));
        let mut lists = std::array::from_fn::<_, 5, _>(|_| Lists::default());
        lists[0].avoid = entries(base, 0x400000);
        lists[0].attract = entries(butterflies, 0x400000);
        if lists[0].attract.is_empty() && self.roll <= 59 && !trees.is_empty() {
            lists[0].attract = entries(pick(&forests, |o| o.forest_type == 0, rng), 0x400000);
        }
        lists[1].land = entries(trees.iter().copied(), 0x400000);
        lists[1].land.extend(entries(decorations.iter().copied().filter(|o| o.birds_land), 0x2400000));
        lists[2].avoid = entries(with_board.iter().copied(), 0x400000);
        lists[2].avoid.extend(entries(trees, 0x10000));
        lists[2].avoid.extend(entries(rocks, 0x100000));
        lists[2].avoid.extend(entries(ponds.iter().copied(), 0x100000));
        lists[2].avoid.extend(entries(classes(&[48]), 0x64000));
        lists[2].avoid.extend(entries(classes(&[40]), 0x40000));
        lists[2].avoid.extend(entries(decorations.iter().copied(), 0x100000));
        lists[2].avoid.extend(entries(classes(&[62]), 0x10000));
        lists[3].avoid = entries(with_board, 0x1c6e39);
        lists[3].avoid.extend(entries(classes(&[48]), 0x64000));
        lists[3].avoid.extend(entries(decorations.iter().copied().filter(|o| !o.frogs), 0x100000));
        lists[3].attract = entries(ponds, 0x1c639);
        lists[3].attract.extend(entries(frogs, 0x1c639));
        self.lists = lists;
    }

    /// Finishing a building ends the current wave (0x4e136c): its delay and
    /// life are over and nothing more is spawned from it, so the animals are
    /// told to leave from the next tick on.
    pub fn end_wave(&mut self) {
        if let Some(wave) = &mut self.wave {
            wave.age = wave.life;
            wave.calls = wave.delay;
            wave.used = wave.budget;
            wave.done = true;
        }
    }

    #[cfg(test)]
    pub fn wave_over(&self) -> bool {
        self.wave.is_some_and(|w| w.done && w.age >= w.life && w.used == w.budget && w.calls >= w.delay)
    }

    fn start_wave(&mut self, animals: &mut [Animal], rng: &mut LogicRandom) {
        let mut kind = rng.draw(6) as usize;
        if self.wave.is_some_and(|w| w.kind == kind) { kind = (kind + 1) % 6; }
        let d1 = match rng.draw(100) { 0..=4 => 10, 5..=14 => 6, 15..=24 => 2, _ => 1 };
        let d2 = match rng.draw(100) { 0..=1 => 4, 2..=14 => 3, 15..=24 => 2, _ => 1 };
        let (lo, hi, spacing, size) = [
            (3000,4500,130,12), (3000,4500,40,15), (1500,2500,200,1),
            (1500,2500,40,12), (3000,4500,50,50), (3000,4500,30,20),
        ][kind];
        self.wave = Some(Wave {
            kind, gap: spacing / d1 / d2, budget: size * d2, cap: 60 * d2,
            delay: 50 / d1 + rng.draw(100 / d1 - 50 / d1),
            life: lo / d1 + rng.draw(hi / d1 - lo / d1),
            calls: 0, age: 0, since: 0, used: 0, overtime: 0, done: false,
        });
        for animal in animals { animal.give_lists(); }
        self.roll = rng.draw(100);
        self.dirty = true;
    }

    fn edge(kind: usize, side: usize, rng: &mut LogicRandom) -> Point {
        let edges = &tables()["ambient_animal_spawners"];
        let mut x = integer(&edges[side], "EdgeSpawnTileX");
        let mut y = integer(&edges[side], "EdgeSpawnTileY");
        if side < 2 { y = rng.draw(HEIGHT - 12) + 6; }
        else { x = rng.draw(WIDTH - 12) + 6; }
        if kind == 1 {
            let extra = integer(&edges[0], "BirdExtraTiles");
            if side == 1 { x += extra; }
            if side == 3 { y += extra; }
        }
        Point::new(x * 512, y * 512)
    }

    // Return the position and whether heading is towards a goal (otherwise
    // towards the map center).
    fn position(kind: usize, landmarks: &[Landmark], rng: &mut LogicRandom) -> (Point, bool) {
        let edge_y = |along, side| along - HEIGHT * 64 + ((HEIGHT * 512 * if side != 0 { 3 } else { 1 }) >> 2);
        match kind {
            0 => {
                let forests: Vec<_> = landmarks.iter().filter(|o| o.class == 5).collect();
                if forests.iter().any(|o| o.forest_type == 0) {
                    let tree = pick(&forests, |o| o.forest_type == 0, rng).unwrap();
                    (tree.corner - Point::new(30, 30), false)
                } else { (Self::edge(0, rng.draw(4) as usize, rng), false) }
            }
            1 => (Self::edge(1, rng.draw(4) as usize, rng), false),
            2 => (Point::new((rng.draw(WIDTH - 12) + 6) * 512, 35 * 512), false),
            3 => {
                let ponds: Vec<_> = landmarks.iter().filter(|o| o.class == 5 && o.forest_type == 2).collect();
                let frogs: Vec<_> = landmarks.iter().filter(|o| o.class == 3 && o.frogs).collect();
                if (!ponds.is_empty() || !frogs.is_empty()) && rng.draw(2) == 0 {
                    let object = if !ponds.is_empty() && (rng.draw(2) == 0 || frogs.is_empty()) {
                        ponds[rng.draw(ponds.len() as i32) as usize]
                    } else { frogs[rng.draw(frogs.len() as i32) as usize] };
                    (object.corner + Point::new(object.size.x * 128 + rng.draw(object.size.x * 256),
                        object.size.y * 128 + rng.draw(object.size.y * 256)), true)
                } else {
                    let side = rng.draw(2);
                    (Point::new(-768, edge_y(rng.draw(HEIGHT * 128), side)), false)
                }
            }
            _ => {
                let side = rng.draw(2);
                let r = rng.draw(11);
                (Point::new(-768 - ((r * 512 + 1024) >> 1), edge_y(rng.draw(HEIGHT * 128), side)), true)
            }
        }
    }

    pub(super) fn spawn(kind: usize, position: (Point, bool), goal: Point, animals: &mut Vec<Animal>, rng: &mut LogicRandom) {
        rng.draw(8);
        let row = [0, 4, 5, 6, 7][kind];
        let scale = definition(4500000 + row).map(|r| integer(r, "SpeedMultiplier")).unwrap_or(100);
        let mut animal = Animal::new(kind, scale, position.0, rng);
        animal.goal = goal;
        animal.heading = 8 * ((if position.1 { goal } else { CENTER }) - position.0).angle();
        animal.give_lists();
        animals.push(animal);
    }

    pub fn tick(&mut self, landmarks: &[Landmark], animals: &mut Vec<Animal>, rng: &mut LogicRandom, boat_blocks_fish: bool) {
        let count = animals.len() as i32;
        if self.wave.is_none() { self.start_wave(animals, rng); }
        if self.dirty {
            self.rebuild(landmarks, rng);
            for animal in animals.iter_mut() { animal.forget_nearby(); }
            self.dirty = false;
        }
        let wave = self.wave.as_mut().unwrap();
        wave.calls += 1;
        if wave.calls >= wave.delay {
            wave.age += 1;
            let old = wave.since;
            wave.since += 1;
            if old >= wave.gap && wave.used < wave.budget && count < wave.cap {
                wave.since = 0;
                wave.used += 1;
                wave.done |= wave.used == wave.budget;
                let start = rng.draw(4) as usize;
                let slots = SLOTS[wave.kind];
                let kind = (0..4).map(|i| slots[(start + i) % 4]).find(|&v| v >= 0).unwrap() as usize;
                let position = Self::position(kind, landmarks, rng);
                if kind != 4 || !boat_blocks_fish {
                    Self::spawn(kind, position, Point::default(), animals, rng);
                }
            }
            if count >= wave.cap { wave.done = true; }
            if wave.age >= wave.life {
                wave.overtime += 1;
                for animal in animals.iter_mut() { animal.leave(CENTER, HEIGHT); }
            }
            if wave.done && count <= 25 && wave.age >= wave.life && wave.overtime >= 700 {
                self.start_wave(animals, rng);
            }
        }
        let old = self.wheel;
        self.wheel += 1;
        if old < 500 { return; }
        self.wheel = 0;
        let wave = self.wave.unwrap();
        if animals.len() > 59 || wave.age >= wave.life { return; }
        if wave.kind > 1 { return; }
        let decorations: Vec<_> = landmarks.iter().filter(|o| o.class == 3).collect();
        let eligible = |o: &Landmark| if wave.kind == 0 { o.butterflies } else { o.birds_spawn };
        let count = decorations.iter().filter(|o| eligible(o)).count();
        if count == 0 { return; }
        for _ in 0..count.isqrt().max(1) {
            if wave.kind == 0 {
                let o = pick(&decorations, eligible, rng).unwrap();
                Self::spawn(0, (o.corner + Point::new(100, 100), true), Point::default(), animals, rng);
            } else {
                let position = Self::position(1, landmarks, rng);
                if rng.draw(3) != 0 {
                    Self::spawn(1, position, Point::default(), animals, rng);
                } else {
                    let o = pick(&decorations, eligible, rng).unwrap();
                    Self::spawn(1, (position.0, true), o.center(), animals, rng);
                }
            }
        }
    }
}
