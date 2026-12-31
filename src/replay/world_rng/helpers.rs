//! Session-local movement of the two farm helper characters.
use super::{class, coordinate, definition, integer, special_objects, tables, truthy, LogicRandom, Object, Point, Row, Value};
use super::pets::{self, grid::{self, Grid, HEIGHT, WIDTH}, Path};

#[derive(Clone, Copy, Debug, Default)]
pub(in crate::replay) struct HelperInput {
    pub state: i32,
    pub declined: bool,
    pub want: bool,
    pub blocked: bool,
    pub full: bool,
}

impl HelperInput {
    fn resting(self) -> bool { matches!(self.state, 3 | 4) }
    fn gate(self) -> bool { matches!(self.state, 2..=4) && !(self.resting() && self.declined) }
}

#[derive(Clone, Copy, Debug)]
struct Rect { corner: Point, size: Point, instance: u32 }

fn rect(object: &Object) -> Option<Rect> {
    let id = object.value["ID"].as_u64()? as u32;
    let row = definition(id).ok()?;
    let (x, y) = special_objects::position(id)
        .unwrap_or_else(|| (coordinate(&object.value, "X"), coordinate(&object.value, "Y")));
    let mut size = Point::new(integer(row, "TileWidth"), integer(row, "TileHeight"));
    if truthy(&object.value["Mirrored"]) { std::mem::swap(&mut size.x, &mut size.y); }
    Some(Rect { corner: Point::new(x, y), size, instance: object.instance })
}

fn targets(kind: usize, objects: &[Object]) -> Vec<Rect> {
    let rows = &tables()["helper_characters"];
    // Include each named row with its continuation rows.
    let starts: Vec<_> = rows.iter().enumerate().filter(|(_, row)| row.get("Name").is_some_and(|s| !s.is_empty())).map(|(i, _)| i).collect();
    let Some(&start) = starts.get(kind) else { return Vec::new() };
    let end = starts.get(kind + 1).copied().unwrap_or(rows.len());
    let mut out = Vec::new();
    for row in rows[start..end].iter().rev() {
        let Some(name) = row.get("ProductionBuildings").filter(|s| !s.is_empty()) else { continue };
        out.extend(objects.iter().filter(|o| matches!(class(o), 6 | 11))
            .filter(|o| o.value["ID"].as_u64().and_then(|id| definition(id as u32).ok())
                .and_then(|row| row.get("Name")) == Some(name)).filter_map(rect));
    }
    out
}

#[derive(Clone, Debug)]
struct Character {
    kind: usize,
    spec: &'static Row,
    pos: Point,
    mode: i32,
    idle: i32,
    stay: i32,
    reappear: bool,
    path: Path,
    home: Rect,
    targets: Vec<Rect>,
    target: Option<u32>,
}

impl Character {
    fn new(kind: usize, pos: Point, objects: &[Object]) -> Self {
        let home = objects.iter().find(|o| o.value["ID"] == 1000000).and_then(rect)
            .unwrap_or(Rect { corner: Point::new(15, 14), size: Point::new(4, 4), instance: 1000000 });
        let spec = definition(18100000 + kind as u32).expect("helper character definition");
        Self { kind, spec, pos, mode: 0, idle: 0, stay: 0,
            reappear: false, path: Path::default(), home, targets: targets(kind, objects), target: None }
    }

    fn home_point(&self, rng: &mut LogicRandom) -> Point {
        let x = ((self.home.corner.x + rng.draw(self.home.size.x - 1)) * 512) + (rng.draw(7) * 512 + 1024) / 10 + 512;
        let y = ((self.home.corner.y + self.home.size.y + rng.draw(2)) * 512) + (rng.draw(7) * 512 + 1024) / 10;
        Point::new(x, y)
    }

    fn near(&mut self, target: Rect, grid: &Grid, rng: &mut LogicRandom) {
        let distance = integer(self.spec, "MaxDistanceFromBuilding");
        let x0 = (target.corner.x - distance).max(0);
        let y0 = (target.corner.y - distance).max(0);
        let x1 = (target.corner.x + distance + target.size.x).min(WIDTH - 1);
        let y1 = (target.corner.y + distance + target.size.y).min(HEIGHT - 1);
        let region = grid.region(self.pos.scaled(1, 512));
        let candidates: Vec<_> = grid.queues[region].iter().copied().filter(|&i| {
            let p = grid::tile(i);
            grid.walk[i] && (x0..x1).contains(&p.x) && (y0..y1).contains(&p.y)
        }).collect();
        let mut tile = if candidates.is_empty() { None } else {
            Some(candidates[rng.draw(candidates.len() as i32) as usize])
        };
        if tile.is_none() {
            for _ in 0..999 {
                let x = x0 + rng.draw(x1 - x0);
                let y = y0 + rng.draw(y1 - y0);
                let i = (y * WIDTH + x).clamp(0, WIDTH * HEIGHT - 1) as usize;
                if grid.walk[i] { tile = Some(i); break; }
            }
        }
        if tile.is_none() {
            for _ in 0..999 {
                let x = rng.draw(WIDTH);
                let y = rng.draw(HEIGHT);
                let i = (y * WIDTH + x) as usize;
                if grid.walk[i] { tile = Some(i); break; }
            }
        }
        if let Some(i) = tile {
            let p = grid::tile(i).scaled(512, 1);
            let end = p + Point::new((rng.draw(7) * 512 + 1024) / 10, (rng.draw(7) * 512 + 1024) / 10);
            self.path.build(grid, self.pos, end, integer(self.spec, "MaxPathLength").max(0) as usize);
        }
    }

    fn span(&self, lo: &str, hi: &str, rng: &mut LogicRandom) -> i32 {
        let min = integer(self.spec, lo);
        let max = integer(self.spec, hi);
        if min < 0 || max <= min { 0 } else { (rng.draw(max - min) + min) / 66 }
    }

    fn set_mode(&mut self, mode: i32, input: HelperInput, grid: &Grid, rng: &mut LogicRandom) {
        if self.mode == mode { return; }
        self.mode = mode;
        match mode {
            0 => self.idle = if input.want { self.span("IdleMinMS", "IdleMaxMS", rng) } else { self.span("IdleNotWorkingMinMS", "IdleNotWorkingMaxMS", rng) },
            1 => {
                self.stay = self.span("StayAtBuildingMinMS", "StayAtBuildingMaxMS", rng);
                self.target = if self.targets.is_empty() { None } else {
                    Some(self.targets[rng.draw(self.targets.len() as i32) as usize].instance)
                };
                if let Some(target) = self.targets.iter().find(|r| Some(r.instance) == self.target).copied() { self.near(target, grid, rng); }
            }
            2 => if let Some(target) = self.targets.iter().find(|r| Some(r.instance) == self.target).copied() { self.near(target, grid, rng); },
            3 | 6 => { let end = self.home_point(rng); self.path.build(grid, self.pos, end, integer(self.spec, "MaxPathLength").max(0) as usize); }
            _ => {}
        }
    }

    fn decide(&mut self, input: HelperInput, grid: &Grid, rng: &mut LogicRandom) {
        self.idle = 0;
        let mode = match self.mode {
            0 => if input.resting() { 6 } else if input.blocked || input.full { 3 } else if self.stay > 0 { 2 } else { 1 },
            1 | 2 => if input.resting() { 6 } else if input.blocked || input.full { 3 } else { 0 },
            3..=5 => if input.resting() { 6 } else if input.full { 5 } else if input.blocked { 4 } else { 1 },
            _ => if input.resting() { 7 } else { 0 },
        };
        self.set_mode(mode, input, grid, rng);
    }

    fn fast(&mut self, input: HelperInput, grid: &Grid, rng: &mut LogicRandom) {
        if !input.gate() || !matches!(self.mode, 1 | 2 | 3 | 6) { return; }
        if self.path.active() {
            let speed = integer(self.spec, if matches!(self.mode, 3 | 6) || input.want { "Speed" } else { "SpeedNotWorking" });
            self.pos = self.path.walk(self.pos, speed, false);
            if self.path.active() { return; }
        }
        self.decide(input, grid, rng);
    }

    fn odd(&mut self, input: HelperInput, grid: &Grid, rng: &mut LogicRandom) {
        if !input.gate() { self.reappear = true; return; }
        if self.reappear {
            self.reappear = false;
            self.pos = self.home_point(rng);
            self.mode = -1;
            self.set_mode(if input.resting() { 7 } else { 0 }, input, grid, rng);
        }
        match self.mode {
            0 => { self.stay -= 1; let old = self.idle; self.idle -= 1; if old <= 1 { self.decide(input, grid, rng); } }
            2 => self.stay -= 1,
            4 if input.resting() || !input.blocked => self.decide(input, grid, rng),
            5 if input.resting() || !input.full => self.decide(input, grid, rng),
            7 if !input.resting() => self.decide(input, grid, rng),
            _ => {}
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct Helpers { characters: Vec<Character> }

impl Helpers {
    pub fn load(objects: &[Object]) -> Self {
        let mut order = Vec::new();
        for object in objects {
            let id = object.value["ID"].as_u64().unwrap_or(0);
            if (18100000..=18100001).contains(&id) { order.push((id - 18100000) as usize); }
        }
        let saved = order.len();
        for kind in [1, 0] { if !order.contains(&kind) { order.push(kind); } }
        // Loading puts a saved character on the middle of its tile. One that
        // the client creates (0x6726f8) starts at the very corner of the map.
        let start = |i| if i < saved { Point::new(256, 256) } else { Point::default() };
        Self { characters: order.into_iter().enumerate().map(|(i, kind)| Character::new(kind, start(i), objects)).collect() }
    }

    pub fn update_objects(&mut self, objects: &[Object]) {
        for ch in &mut self.characters {
            ch.targets = targets(ch.kind, objects);
            if let Some(home) = objects.iter().find(|o| o.value["ID"] == 1000000).and_then(rect) { ch.home = home; }
        }
    }

    /// Class 181's grid-change callback (0x38c50c): replan to the same
    /// endpoint if its region still matches, otherwise stop walking.
    pub fn replan(&mut self, pets: &mut pets::Area, land: &Value) {
        let grid = pets.grid(land);
        for ch in &mut self.characters {
            if !ch.path.active() { continue; }
            let end = ch.path.end;
            if grid.region(ch.pos.scaled(1, 512)) == grid.region(Point::new(end.x >> 9, end.y >> 9)) {
                ch.path.build(grid, ch.pos, end, integer(ch.spec, "MaxPathLength").max(0) as usize);
            } else {
                ch.path = Path::default();
            }
        }
    }

    pub fn fast(&mut self, inputs: [HelperInput; 2], pets: &mut pets::Area, land: &Value, rng: &mut LogicRandom) {
        let grid = pets.grid(land);
        for ch in &mut self.characters { ch.fast(inputs[ch.kind], grid, rng); }
    }

    pub fn odd(&mut self, inputs: [HelperInput; 2], pets: &mut pets::Area, land: &Value, rng: &mut LogicRandom) {
        let grid = pets.grid(land);
        for ch in &mut self.characters { ch.odd(inputs[ch.kind], grid, rng); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn object(id: u32) -> Object {
        Object { instance: id, value: json!({"ID": id}), harvested: false, state: Value::Null }
    }

    #[test]
    fn creates_missing_characters_in_client_order() {
        let kinds = |objects: &[Object]| Helpers::load(objects).characters.iter().map(|c| c.kind).collect::<Vec<_>>();
        assert_eq!(kinds(&[]), [1, 0]);
        assert_eq!(kinds(&[object(18100000)]), [0, 1]);
        assert_eq!(kinds(&[object(18100001), object(18100000)]), [1, 0]);
    }

    #[test]
    fn created_characters_start_at_the_map_corner() {
        let starts = |objects: &[Object]| Helpers::load(objects).characters.iter().map(|c| (c.kind, c.pos.x, c.pos.y)).collect::<Vec<_>>();
        assert_eq!(starts(&[]), [(1, 0, 0), (0, 0, 0)]);
        assert_eq!(starts(&[object(18100000)]), [(0, 256, 256), (1, 0, 0)]);
    }

    #[test]
    fn gate_and_reappearance_draws_follow_state() {
        let objects = [object(1000000)];
        let mut area = pets::Area::load(&objects, &json!([]), &mut LogicRandom::new(0), true);
        let mut chars = Helpers::load(&objects);
        let mut rng = LogicRandom::new(123);
        let disabled = [HelperInput::default(); 2];
        chars.fast(disabled, &mut area, &json!([]), &mut rng);
        chars.odd(disabled, &mut area, &json!([]), &mut rng);
        assert_eq!(rng.draws, 0);
        let active = [HelperInput { state: 2, ..HelperInput::default() }; 2];
        chars.fast(active, &mut area, &json!([]), &mut rng);
        chars.odd(active, &mut area, &json!([]), &mut rng);
        // Each reappearing helper draws home x/offset/y/offset, then an idle span.
        assert_eq!(rng.draws, 10);
        assert!(chars.characters.iter().all(|c| c.mode == 0 && !c.reappear));
        let declined = [HelperInput { state: 3, declined: true, ..HelperInput::default() }; 2];
        chars.odd(declined, &mut area, &json!([]), &mut rng);
        assert_eq!(rng.draws, 10);
        assert!(chars.characters.iter().all(|c| c.reappear));
    }

    #[test]
    fn grid_change_replans_or_clears_the_current_walk() {
        let objects = [object(1000000)];
        let land = json!([]);
        let mut area = pets::Area::load(&objects, &land, &mut LogicRandom::new(0), true);
        let mut helpers = Helpers::load(&objects);
        let grid = area.grid(&land);
        let start = grid.walk.iter().position(|&walk| walk).unwrap();
        let region = grid.regions[start];
        let same = grid.walk.iter().enumerate().find(|&(i, &walk)| walk && i != start && grid.regions[i] == region).unwrap().0;
        let other = grid.regions.iter().position(|&r| r != region).unwrap();
        let center = |i| grid::tile(i).scaled(512, 1) + Point::new(256, 256);
        let ch = &mut helpers.characters[0];
        ch.pos = center(start);
        ch.path.build(grid, ch.pos, center(same), 150);
        helpers.replan(&mut area, &land);
        assert!(helpers.characters[0].path.active());
        assert_eq!(helpers.characters[0].path.end, center(same));
        let grid = area.grid(&land);
        let ch = &mut helpers.characters[0];
        ch.path.build(grid, ch.pos, center(other), 150);
        assert!(ch.path.active());
        helpers.replan(&mut area, &land);
        assert!(!helpers.characters[0].path.active());
    }

    #[test]
    #[ignore = "requires external native helper traces"]
    fn verify_external_helper_traces() {
        use std::{collections::BTreeMap, fs, path::PathBuf};
        let dir = PathBuf::from(std::env::var("HELPER_WALK_FIXTURES").expect("set HELPER_WALK_FIXTURES"));
        for name in ['A', 'B', 'C', 'D', 'E'] {
            let read = |file: String| -> Value { serde_json::from_slice(&fs::read(dir.join(file)).unwrap()).unwrap() };
            let trace = read(format!("trace-{name}.json"));
            let farm = read(format!("farm-{name}.json"));
            let mut ids = BTreeMap::<u32, u32>::new();
            let objects: Vec<_> = farm["Objects"].as_array().unwrap().iter().map(|value| {
                let kind = value["ID"].as_u64().unwrap() as u32 / 100000;
                let id = ids.entry(kind).or_insert(kind * 100000);
                let obj = Object { instance: *id, value: value.clone(), harvested: false, state: Value::Null };
                *id += 1;
                obj
            }).collect();
            let land = json!([]);
            let mut rng = LogicRandom::new(0);
            let mut area = pets::Area::load(&objects, &land, &mut rng, true);
            for kind in pets::STARTUP_FIXED.into_iter().filter(|&kind| !matches!(kind, 71 | 91 | pets::TOWN_REQUEST_BOARD)) { area.add_fixed(kind, &land, &mut rng); }
            let mut helpers = Helpers::load(&objects);
            let house = &trace["config"]["house"];
            let mut inputs = [HelperInput::default(); 2];
            for (i, key) in ["Caretaker", "Miller"].into_iter().enumerate() {
                inputs[i].state = house[key]["State"].as_i64().unwrap_or(0) as i32;
                inputs[i].want = house[key]["Orders"].as_array().is_some_and(|orders| orders.iter().any(|n| n.as_i64().unwrap_or(0) > 0));
                // The two all-orders fixtures begin blocked; other fixtures have no orders.
                inputs[i].blocked = inputs[i].want;
            }
            let draws = trace["draws"].as_array().unwrap();
            let mut cursor = 0;
            for row in trace["states"].as_array().unwrap() {
                let tick = row[0].as_u64().unwrap() - 1;
                for schedule in trace["config"]["schedule"].as_array().unwrap() {
                    if schedule[0].as_u64() == Some(tick) {
                        let i = schedule[1].as_u64().unwrap() as usize;
                        inputs[i].state = schedule[2].as_i64().unwrap() as i32;
                        inputs[i].declined = schedule[3].as_i64().unwrap() != 0;
                    }
                }
                let mut current = inputs;
                for forced in trace["config"]["force"].as_array().unwrap() {
                    if tick >= forced[1].as_u64().unwrap() && tick < forced[2].as_u64().unwrap() {
                        let v = forced[3].as_i64().unwrap() != 0;
                        for input in &mut current {
                            match forced[0].as_str().unwrap() { "want" => input.want = v, "can" => input.blocked = v, "full" => input.full = v, _ => {} }
                        }
                    }
                }
                for odd in [false, true] {
                    if odd && tick % 2 == 0 { continue; }
                    for ch in &mut helpers.characters {
                        if draws.get(cursor).is_some_and(|d| d[0].as_u64() == Some(tick)) {
                            rng.state = draws[cursor][5].as_u64().unwrap() as u32 as i32;
                        }
                        crate::replay::rng::TEST_DRAWS.with(|d| *d.borrow_mut() = Some(Vec::new()));
                        let grid = area.grid(&land);
                        if odd { ch.odd(current[ch.kind], grid, &mut rng); }
                        else { ch.fast(current[ch.kind], grid, &mut rng); }
                        let bounds = crate::replay::rng::TEST_DRAWS.with(|d| d.borrow_mut().take().unwrap());
                        for bound in bounds {
                            let draw = draws.get(cursor).unwrap_or_else(|| panic!("{name} tick {tick}: unexpected draw {bound}"));
                            assert_eq!((tick, ch.kind, bound), (draw[0].as_u64().unwrap(), draw[3].as_u64().unwrap() as usize, draw[4].as_i64().unwrap() as i32), "{name} draw {cursor}");
                            cursor += 1;
                        }
                    }
                }
                for (i, ch) in helpers.characters.iter().enumerate() {
                    let expected = &row[i + 1];
                    assert_eq!((ch.mode, ch.idle, ch.stay), (expected[0].as_i64().unwrap() as i32, expected[1].as_i64().unwrap() as i32, expected[2].as_i64().unwrap() as i32), "{name} tick {tick} char {i}");
                    if !ch.path.active() && current[ch.kind].gate() {
                        assert_eq!((ch.pos.x, ch.pos.y), (expected[3].as_i64().unwrap() as i32, expected[4].as_i64().unwrap() as i32), "{name} tick {tick} char {i}");
                    }
                }
            }
            assert_eq!(cursor, draws.len(), "{name}");
        }
    }

}
