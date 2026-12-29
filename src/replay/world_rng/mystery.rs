//! Home mystery-box timing and placement on the shared world RNG.
use super::{box_time, class, coordinate, definition, flag, integer, special_objects, tables, truthy, LogicRandom, Object, Point, Value};
use std::sync::OnceLock;

const WIDTH: usize = 85;
const HEIGHT: usize = 71;

pub(super) fn tile_map() -> &'static [u32] {
    static MAP: OnceLock<Vec<u32>> = OnceLock::new();
    MAP.get_or_init(|| {
        let records: Vec<Vec<String>> = serde_json::from_str(
            &crate::data::resource_data::load("starter/level_0.json"),
        ).expect("invalid starter level document");
        let start = records.iter().position(|row| row.first().is_some_and(|cell| cell == "TileMap"))
            .expect("missing TileMap section");
        records[start + 3..start + 3 + HEIGHT].iter().flat_map(|row| {
            (1..=WIDTH).map(|column| {
                row.get(column).filter(|cell| !cell.is_empty())
                    .map(|cell| cell.parse().expect("invalid TileMap tile")).unwrap_or(0)
            })
        }).collect()
    })
}

/// Centre of a land plot in 1/512 tiles: the middle of the box around its
/// tiles, as the client computes it when the plot is bought (0x537eb9).
pub(super) fn plot_center(plot: u32) -> Option<Point> {
    let tiles = || tile_map().iter().enumerate()
        .filter(|&(_, &tile)| tile / 100 == plot + 1)
        .map(|(index, _)| ((index % WIDTH) as i32, (index / WIDTH) as i32));
    let middle = |low: i32, high: i32| low * 512 + (high - low + 1) * 256;
    Some(Point::new(
        middle(tiles().map(|t| t.0).min()?, tiles().map(|t| t.0).max()?),
        middle(tiles().map(|t| t.1).min()?, tiles().map(|t| t.1).max()?),
    ))
}

#[derive(Clone, Debug)]
pub(super) struct Spawner {
    threshold: u64,
    pub counter: u64,
    pub active: bool,
    level: u32,
    expansions: Vec<u32>,
    occupied: Vec<bool>,
}

impl Spawner {
    pub fn load(objects: &[Object], level: u32, expansions: &Value) -> Self {
        let mut spawner = Self {
            threshold: 0,
            counter: 0,
            active: objects.iter().any(|object| class(object) == 53),
            level,
            expansions: Vec::new(),
            occupied: vec![false; WIDTH * HEIGHT],
        };
        spawner.update_context(level, expansions);
        spawner.update_objects(objects);
        spawner
    }

    pub fn update_context(&mut self, level: u32, expansions: &Value) {
        self.level = level;
        self.expansions = serde_json::from_value(expansions.clone()).unwrap_or_default();
    }

    pub fn owns_plot(&self, plot: u32) -> bool {
        self.expansions.get((plot / 32) as usize).is_some_and(|word| word & (1 << (plot % 32)) != 0)
    }

    /// Whether the tile is on the starting land or on a plot the player has.
    pub fn owns_tile(&self, tile: Point) -> bool {
        let inside = (0..WIDTH as i32).contains(&tile.x) && (0..HEIGHT as i32).contains(&tile.y);
        !inside || (tile_map()[tile.y as usize * WIDTH + tile.x as usize] / 100).checked_sub(1).is_none_or(|plot| self.owns_plot(plot))
    }

    pub fn redraw(&mut self, opened: bool, rng: &mut LogicRandom) {
        let (min, bound) = box_time(false, opened);
        self.threshold = (min + rng.draw(bound)).max(0) as u64;
        self.counter = 0;
    }

    pub fn update_objects(&mut self, objects: &[Object]) {
        self.occupied.fill(false);
        for object in objects {
            if matches!(class(object), 13 | 45 | 53 | 54) {
                continue;
            }
            self.occupy(&object.value);
        }
        if !objects.iter().any(|object| class(object) == 35) {
            self.occupy(&serde_json::json!({"ID": 3500000}));
        }
    }

    fn occupy(&mut self, value: &Value) {
        let Some(id) = value["ID"].as_u64().and_then(|id| u32::try_from(id).ok()) else { return };
        let Ok(row) = definition(id) else { return };
        let (x, y) = special_objects::position(id)
            .unwrap_or_else(|| (coordinate(value, "X"), coordinate(value, "Y")));
        let mut width = integer(row, "TileWidth").max(0);
        let mut height = integer(row, "TileHeight").max(0);
        if truthy(&value["Mirrored"]) {
            std::mem::swap(&mut width, &mut height);
        }
        // Fixed objects can lie partially or entirely outside the map.
        for tile_y in y.max(0)..y.saturating_add(height).min(HEIGHT as i32) {
            for tile_x in x.max(0)..x.saturating_add(width).min(WIDTH as i32) {
                self.occupied[tile_y as usize * WIDTH + tile_x as usize] = true;
            }
        }
    }

    fn box_fits(&self, x: i32, y: i32) -> bool {
        let tiles = &tables()["tiles"];
        for tile_y in y..=y + 1 {
            for tile_x in x..=x + 1 {
                if !(0..WIDTH as i32).contains(&tile_x) || !(0..HEIGHT as i32).contains(&tile_y) {
                    return false;
                }
                let index = tile_y as usize * WIDTH + tile_x as usize;
                let v = tile_map()[index];
                if tiles.get((v % 100) as usize).is_none_or(|row| flag(row, "BlocksBuilding")) {
                    return false;
                }
                if v >= 100 {
                    let expansion = v / 100 - 1;
                    if !self.owns_plot(expansion) {
                        return false;
                    }
                }
                if self.occupied[index] || ((tile_x - 17).abs() <= 2 && (tile_y - 16).abs() <= 2) {
                    return false;
                }
            }
        }
        true
    }

    pub fn tick(&mut self, editing: bool, rng: &mut LogicRandom) -> Option<Point> {
        if self.active || self.threshold == 0 {
            return None;
        }
        self.counter = self.counter.saturating_add(1);
        // The layout editor only holds a due box back (0x4ed23a).
        if self.counter < self.threshold || editing {
            return None;
        }
        self.counter = 0;
        let unlock_level = definition(5400000).map(|row| integer(row, "UnlockLevel")).unwrap_or(5);
        if i64::from(self.level) < i64::from(unlock_level) {
            return None;
        }
        self.active = true;
        self.find_tile(rng)
    }

    /// Searches a free tile for a box.
    pub fn find_tile(&self, rng: &mut LogicRandom) -> Option<Point> {
        for _ in 0..5000 {
            let x = rng.draw(WIDTH as i32 - 12) + 6;
            let y = rng.draw(HEIGHT as i32 - 12) + 6;
            if self.box_fits(x, y) {
                return Some(Point::new(x, y));
            }
        }
        // Keep the existing RNG accounting if no valid tile can be found.
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn saved_spawner_uses_third_load_draw_and_numeric_timer() {
        let object = Object {
            instance: 5400000,
            value: json!({"ID": 5400000, "LastOpened": false, "LastOpenedFriend": true, "Timer": 42}),
            harvested: false,
            state: Value::Null,
        };
        let mut rng = LogicRandom::new(0);
        rng.draw(11100);
        rng.draw(600);
        let threshold = 9000 + rng.draw(855000);
        let world = super::super::World::load(&[object], 0, 13, 5, &Value::Null, true);
        assert_eq!(world.mystery.threshold, threshold as u64);
        assert_eq!(world.mystery.counter, 42);
        assert!(!world.mystery.active);
        assert_eq!(world.rng.draws, 0); // load draws do not survive the stream reset
    }

    #[test]
    fn timer_resets_below_unlock_and_pauses_while_active() {
        let mut spawner = Spawner::load(&[], 4, &Value::Null);
        let mut rng = LogicRandom::new(0);
        spawner.threshold = 3;
        for _ in 0..4000 {
            spawner.tick(false, &mut rng);
        }
        assert_eq!(spawner.counter, 1);
        assert_eq!(spawner.threshold, 3);
        assert_eq!(rng.draws, 0);
        assert!(!spawner.active);

        spawner.update_context(5, &Value::Null);
        spawner.tick(false, &mut rng);
        assert_eq!(rng.draws, 0);
        spawner.tick(false, &mut rng);
        assert!(spawner.active);
        assert!(rng.draws >= 2 && rng.draws % 2 == 0);
        assert_eq!(spawner.counter, 0);
        let draws = rng.draws;
        for _ in 0..4000 {
            spawner.tick(false, &mut rng);
        }
        assert_eq!(spawner.counter, 0);
        assert_eq!(rng.draws, draws);
    }

    #[test]
    fn placement_checks_terrain_expansions_house_and_occupancy() {
        let mut spawner = Spawner::load(&[], 5, &Value::Null);
        assert!(!spawner.box_fits(16, 19)); // road outside the house's exclusion
        assert!(!spawner.box_fits(16, 14)); // house exclusion
        assert!(!spawner.box_fits(12, 32)); // fallback roadside shop
        assert!(spawner.box_fits(6, 6));
        assert!(!spawner.box_fits(33, 6)); // expansion row 1
        spawner.update_context(5, &json!([2]));
        assert!(spawner.box_fits(33, 6));

        let field = Object {
            instance: 400000,
            value: json!({"ID": 400000, "X": 7, "Y": 7}),
            harvested: false,
            state: Value::Null,
        };
        spawner.update_objects(&[field]);
        assert!(!spawner.box_fits(6, 6)); // only the far corner is occupied
        spawner.update_objects(&[]);
        assert!(spawner.box_fits(6, 6));
    }

    #[test]
    fn search_limit_consumes_exactly_two_draws_per_attempt() {
        let mut spawner = Spawner::load(&[], 5, &Value::Null);
        spawner.occupied.fill(true);
        spawner.threshold = 1;
        let mut rng = LogicRandom::new(0);
        spawner.tick(false, &mut rng);
        assert!(spawner.active);
        assert_eq!(spawner.counter, 0);
        assert_eq!(rng.draws, 10000);
    }
}
