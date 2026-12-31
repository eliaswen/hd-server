//! Session-local own-farm simulation of the shared random stream. Positions
//! and timers here are client animation state and never enter saved homes.
mod ambient;
mod builder;
mod farm;
pub(in crate::replay) mod helpers;
mod math;
mod mystery;
mod pets;
mod spawner;
pub(super) mod tom;
mod truck;
mod visitors;
pub(super) mod wheel;
pub(super) mod mailbox;
pub(super) use math::Point;

use super::{Object, Row, TurnCommand, layouts, checksum::Step, definition, rng::LogicRandom, tables};
pub(super) use visitors::{experience as visitor_experience, Offer};
use crate::game::special_objects;
use serde_json::Value;
use std::collections::BTreeMap;

fn integer(row: &Row, name: &str) -> i32 {
    row.get(name).and_then(|v| v.parse().ok()).unwrap_or(0)
}
fn flag(row: &Row, name: &str) -> bool {
    row.get(name).is_some_and(|v| v.eq_ignore_ascii_case("true"))
}
fn coordinate(value: &Value, name: &str) -> i32 {
    // Limit malformed positions to a generous range around the map.
    let limit = if matches!(name, "X" | "Y") { 1024 } else { 100_000 };
    value[name].as_i64().unwrap_or(0).clamp(-limit, limit) as i32
}
fn truthy(value: &Value) -> bool {
    value == true || value.as_i64().is_some_and(|n| n != 0)
}
fn class(object: &Object) -> u32 { object.instance / 100000 }

#[derive(Clone, Debug, PartialEq, Eq)]
struct Landmark {
    class: u32,
    corner: Point,
    size: Point,
    forest_type: i32,
    butterflies: bool,
    birds_land: bool,
    birds_spawn: bool,
    frogs: bool,
}

impl Landmark {
    fn load(object: &Object) -> Option<Self> {
        let class = class(object);
        if !matches!(class, 3 | 4 | 5 | 6 | 10 | 11 | 14 | 18 | 21 | 32 | 35 | 40 | 48 | 62) {
            return None;
        }
        let v = &object.value;
        let id = v["ID"].as_u64()? as u32;
        let row = definition(id).ok()?;
        let (x, y) = special_objects::position(id)
            .unwrap_or_else(|| (coordinate(v, "X"), coordinate(v, "Y")));
        let mut size = Point::new(integer(row, "TileWidth").max(1), integer(row, "TileHeight").max(1));
        if v["Mirrored"] == true { std::mem::swap(&mut size.x, &mut size.y); }
        Some(Self {
            class, corner: Point::new(x * 512, y * 512),
            size, forest_type: integer(row, "Type"),
            butterflies: flag(row, "AttractsButterflies"),
            birds_land: flag(row, "BirdsLand"),
            birds_spawn: flag(row, "SpawnsBirds"),
            frogs: flag(row, "SpawnsFrogs"),
        })
    }

    fn center(&self) -> Point { self.corner + self.size.scaled(256, 1) }
}

fn landmarks(objects: &[Object]) -> Vec<Landmark> {
    let mut result: Vec<_> = objects.iter().filter_map(Landmark::load).collect();
    // The client always has a roadside shop and a mailbox, even if the save
    // has none.
    for class in [35, 40] {
        if !result.iter().any(|o| o.class == class) {
            let instance = class * 100000;
            result.extend(Landmark::load(&Object {
                instance, value: serde_json::json!({"ID": instance}),
                harvested: false, state: Value::Null,
            }));
        }
    }
    result
}

/// The client's clock in seconds: the time sent with the farm, plus 33 ms per
/// tick (0x68fdf8).
pub(super) fn clock_at(clock: u32, tick: u32) -> u32 {
    clock.saturating_add((u64::from(tick) * 33 / 1000) as u32)
}

pub(super) fn visit_checksum(objects: &[Object]) -> Vec<Step> {
    let mut steps = Vec::new();
    for kind in [18, 14, 10, 6] {
        let mut any = false;
        for object in objects.iter().filter(|object| class(object) == kind) {
            hash_object(object, &mut steps);
            any = true;
        }
        if !any { break; }
    }
    steps
}

/// The object types the client hashes on its own farm while a visitor is
/// there, in order (0x2e5e16). It stops at the first type it has none of.
const OWN_FARM_CHECKSUM: [u32; 11] = [35, 21, 18, 14, 13, 12, 11, 10, 6, 4, 2];

/// The level from which the client keeps a delivery truck on the farm.
const TRUCK_LEVEL: u32 = 4;

/// The fields most objects add to the turn checksum (0x6a8804). `parent` is
/// the habitat of an animal or habitat piece, and zero for anything else.
fn object_checksum(instance: u32, data_id: u32, position: Point, size: Point, mirrored: bool, parent: u32) -> [Step; 8] {
    let int = |value: i32| Step::Int(value as u32);
    [
        int(position.x), int(position.y), Step::Int(instance), Step::Int(data_id),
        int(size.x), int(size.y), Step::Bool(mirrored), Step::Int(parent),
    ]
}

fn hash_object(object: &Object, steps: &mut Vec<Step>) {
    let Some(landmark) = Landmark::load(object) else { return };
    let id = object.value["ID"].as_u64().unwrap_or(0) as u32;
    let mirrored = truthy(&object.value["Mirrored"]);
    steps.extend(object_checksum(object.instance, id, landmark.corner, landmark.size, mirrored, 0));
}

fn object_center(object: &Object) -> Option<Point> {
    let row = definition(object.value["ID"].as_u64()? as u32).ok()?;
    let mut size = Point::new(integer(row, "TileWidth").max(1), integer(row, "TileHeight").max(1));
    if object.value["Mirrored"] == true { std::mem::swap(&mut size.x, &mut size.y); }
    Some(Point::new(coordinate(&object.value, "X"), coordinate(&object.value, "Y")).scaled(512, 1) + size.scaled(256, 1))
}

fn box_time(friend: bool, opened: bool) -> (i32, i32) {
    let Some(row) = definition(5400000).ok() else {
        return (0, 0);
    };
    let suffix = match (friend, opened) {
        (false, true) => "Opened",
        (false, false) => "Closed",
        (true, true) => "OpenedFriend",
        (true, false) => "ClosedFriend",
    };
    let min = integer(row, &format!("MinSpawnTime{suffix}")) * 30;
    let max = integer(row, &format!("MaxSpawnTime{suffix}")) * 30;
    (min, max - min)
}

fn boat_blocks_fish(objects: &[Object]) -> bool {
    objects.iter().find(|o| class(o) == 58).is_some_and(|o| matches!(o.value["State"].as_i64(), Some(3 | 5)))
}

#[derive(Clone, Debug)]
pub(super) struct World {
    pub rng: LogicRandom,
    pub board_draws: u32,
    defer_board: bool,
    /// Tick, bound and number of the next truck order voucher draws.
    voucher_rolls: Option<(u32, i32, usize)>,
    pub(super) vouchers: Vec<i32>,
    /// Farm clock at tick 0, which is also the seed of the world RNG.
    clock: u32,
    tick: u32,
    pub pets: pets::Area,
    pet_land: Value,
    habitats: Vec<farm::Habitat>,
    farm: Vec<farm::Animal>,
    ambient: Vec<ambient::Animal>,
    next_ambient: u32,
    landmarks: Vec<Landmark>,
    spawner: spawner::Spawner,
    has_box_spawner: bool,
    mystery: mystery::Spawner,
    pub(super) boat_blocks_fish: bool,
    truck: truck::Truck,
    visitors: visitors::Spawner,
    pub tom: Option<tom::Tom>,
    pub wheel: Option<wheel::Wheel>,
    wheel_player: wheel::Player,
    pub mailbox: Option<mailbox::Mailbox>,
    pub reputation: u32,
    own_farm: bool,
    /// The repaired railcar puts the town request board on the farm (0x39d226).
    railcar_repaired: bool,
    builder: Option<builder::Builder>,
    helpers: helpers::Helpers,
    helper_inputs: [helpers::HelperInput; 2],
    /// The layout editor is open: wild animals stand still and none appear.
    editing: bool,
    /// The editor took a mystery box off the farm.
    box_away: bool,
}

impl World {
    /// `bits` are the saved unlock bitsets by data type.
    pub fn load(objects: &[Object], clock: u32, board_draws: u32, level: u32, bits: &Value, own_farm: bool) -> Self {
        // The client copies the clock into the RNG on its first tick (0x12d451),
        // so everything drawn while loading still comes from seed zero.
        let mut rng = LogicRandom::new(0);
        let habitats: Vec<_> = objects.iter().filter(|o| class(o) == 11).filter_map(farm::Habitat::load).collect();
        let mut farm = Vec::new();
        let mut ambient = Vec::new();
        let mut has_box_spawner = false;
        let mut mystery = mystery::Spawner::load(objects, level, &bits["80"]);
        for object in objects {
            let v = &object.value;
            match class(object) {
                13 => farm.extend(farm::Animal::load(object, &habitats, &mut rng)),
                45 => ambient.extend(Self::load_ambient(object, &mut rng)),
                54 => {
                    has_box_spawner = true;
                    rng.draw(box_time(false, true).1);
                    rng.draw(box_time(true, true).1);
                    mystery.redraw(truthy(&v["LastOpened"]), &mut rng);
                    rng.draw(box_time(true, truthy(&v["LastOpenedFriend"])).1);
                    mystery.counter = v["Timer"].as_u64().unwrap_or(0);
                }
                _ => {}
            }
        }
        // Animals look up the truck on their first tick, when it is not yet
        // available to those loaded with the farm. They never avoid it.
        for animal in &mut ambient { animal.sees_truck = false; }
        let truck = objects.iter().find(|o| class(o) == 2);
        // The load draws initialize animation state. The stream is then reset.
        let pets = pets::Area::load(objects, &bits["80"], &mut rng, own_farm);
        let mut world = Self {
            rng: LogicRandom::new(clock as i32), clock, board_draws, defer_board: false, voucher_rolls: None, vouchers: Vec::new(), tick: 0,
            pets, pet_land: bits["80"].clone(), habitats, farm, ambient, next_ambient: 4500000, landmarks: landmarks(objects),
            spawner: spawner::Spawner::default(), has_box_spawner, mystery,
            boat_blocks_fish: boat_blocks_fish(objects),
            truck: truck::Truck::load(truck.map_or(1, |o| o.value["State"].as_i64().unwrap_or(1))),
            visitors: visitors::Spawner::default(),
            tom: tom::Tom::load(objects.iter().map(|o| &o.value)),
            wheel: wheel::Wheel::load(objects.iter().map(|o| &o.value)),
            wheel_player: wheel::Player { level, needs_keys: wheel::needs_keys(bits) },
            mailbox: mailbox::Mailbox::find(objects, level), reputation: 0,
            own_farm, railcar_repaired: own_farm && objects.iter().any(|o| o.value["ID"] == 13000001),
            builder: None, editing: false, box_away: false,
            helpers: helpers::Helpers::load(objects), helper_inputs: Default::default(),
        };
        world.number_ambient();
        world
    }

    /// Gives new ambient animals the next client instance IDs.
    fn number_ambient(&mut self) {
        for animal in self.ambient.iter_mut().filter(|a| a.client_id.is_none()) {
            animal.client_id = Some(self.next_ambient);
            self.next_ambient += 1;
        }
    }

    fn load_ambient(object: &Object, rng: &mut LogicRandom) -> Option<ambient::Animal> {
        let v = &object.value;
        let row = definition(v["ID"].as_u64()? as u32).ok()?;
        let kind = integer(row, "Behavior") as usize;
        if kind >= 5 { return None; }
        let mut animal = ambient::Animal::new(kind, integer(row, "SpeedMultiplier"),
            Point::new(coordinate(v, "AccurateX"), coordinate(v, "AccurateY")), rng);
        animal.instance = Some(object.instance);
        Some(animal)
    }

    pub fn advance_to(&mut self, tick: u32) -> bool {
        // Bound work for abnormally large tick jumps in untrusted packets.
        // Recovery can still establish a forward anchor at the turn boundary.
        if tick.saturating_sub(self.tick) > 108_000 {
            if let Some(tom) = &mut self.tom { tom.catch_up(u64::from(tick - self.tick) / 2); }
            self.tick = tick;
            return false;
        }
        while self.tick < tick { self.step(); }
        true
    }

    // Commands are executed between tick steps. Carry forward known changes
    // to the animation inputs without reloading the session or resetting RNG.
    pub fn update_objects(&mut self, before: &[Object], after: &[Object], command: &TurnCommand, from_storage: bool) {
        let command_type = command.command_type();
        let field = |i: usize| match command {
            TurnCommand::Schema { fields, .. } => fields.get(i).and_then(Value::as_i64).unwrap_or(0) as i32,
            _ => 0,
        };
        match command {
            TurnCommand::TutorialStarted { data_id, .. } => self.visitors.start_tutorial(*data_id as u32),
            TurnCommand::People { data_id, .. } => self.visitors.leave(*data_id as u32, false),
            _ if command_type == 40 => self.visitors.leave(field(0) as u32, true),
            _ => {}
        }
        self.mystery.update_objects(after);
        self.helpers.update_objects(after);
        // Only these commands make the client rebuild its lists (callers of
        // 0x406106); planting, or moving a decoration to or from storage, does not.
        if matches!(command_type, 3 | 4 | 20 | 54 | 61 | 268) && !from_storage {
            self.spawner.dirty = true;
        }
        // Setting the position of a decoration that birds land on startles all
        // birds, wherever they are (0x49436e). So does using a tool on a tree
        // or rock (18).
        let placed = match command_type {
            3 => after.iter().find(|o| o.instance == field(0) as u32).and_then(|o| o.value["ID"].as_u64()),
            4 => u64::try_from(field(0)).ok(),
            _ => None,
        };
        if command_type == 18
            || placed.is_some_and(|id| id / 100000 == 3 && definition(id as u32).is_ok_and(|row| flag(row, "BirdsLand")))
        {
            for animal in &mut self.ambient { animal.startle(); }
        }
        self.landmarks = landmarks(after);
        self.boat_blocks_fish = boat_blocks_fish(after);
        self.farm.retain(|a| after.iter().any(|o| o.instance == a.instance));
        self.ambient.retain(|a| a.instance.is_none_or(|id| after.iter().any(|o| o.instance == id)));
        self.habitats.retain(|h| after.iter().any(|o| o.instance == h.instance));
        for object in after.iter().filter(|o| class(o) == 11) {
            if !self.habitats.iter().any(|h| h.instance == object.instance) {
                self.habitats.extend(farm::Habitat::load(object));
            }
        }
        for habitat in &mut self.habitats {
            habitat.retain_reservations(&self.farm);
        }
        for object in after.iter().filter(|o| matches!(class(o), 13 | 45)) {
            let old = before.iter().find(|o| o.instance == object.instance);
            match class(object) {
                13 => {
                    if let Some(animal) = self.farm.iter_mut().find(|a| a.instance == object.instance) {
                        if let Some((old, habitat)) = old.zip(self.habitats.iter_mut().find(|h| h.instance == animal.habitat)) {
                            animal.update(old, object, habitat, &mut self.rng);
                        }
                    } else if old.is_none() {
                        let origin = after.iter().find(|o| o.instance == field(3) as u32)
                            .map(|o| Point::new(coordinate(&o.value, "X") * 512, coordinate(&o.value, "Y") * 512))
                            .unwrap_or_default();
                        self.farm.extend(farm::Animal::buy(object, &self.habitats,
                            Point::new(field(1), field(2)) - origin, &mut self.rng));
                    }
                }
                45 if old.is_none() => {
                    if let Some(mut animal) = Self::load_ambient(object, &mut self.rng) {
                        animal.give_lists();
                        animal.aim(Point::new(field(3), field(4)));
                        self.ambient.push(animal);
                    }
                }
                _ => {}
            }
        }
        match command_type {
            6 => {
                if let Some(habitat) = self.habitats.iter_mut().find(|h| h.instance == field(0) as u32) {
                    habitat.clear_reservations();
                }
                self.each_animal(field(0) as u32, |animal, habitat, rng| animal.panic(habitat, rng));
            }
            15 => self.select_next(field(0) as u32),
            17 => {
                // The dock brings the boat (58) with it.
                if let Some(building) = after.iter()
                    .rfind(|o| class(o) != 58 && !before.iter().any(|b| b.instance == o.instance))
                {
                    if let Some(center) = object_center(building) { self.celebrate(center); }
                }
            }
            21 => self.select(field(0) as u32, field(1) as u32),
            28 => self.truck.leave(),
            33 => {
                if let Some(tom) = &mut self.tom { tom.unlock(); }
                if let Some(wheel) = &mut self.wheel { wheel.unlock(); }
            }
            42 => {
                if let Some(animal) = self.ambient.iter_mut().find(|a| a.client_id == Some(field(0) as u32)) {
                    animal.tap();
                }
            }
            // `update_home` records the new plot after this.
            90 if field(0) / 100000 == 80 && !self.mystery.owns_plot(field(0) as u32 % 100000) => {
                if let Some(center) = mystery::plot_center(field(0) as u32 % 100000) { self.celebrate(center); }
            }
            _ => {}
        }
        self.number_ambient();
    }

    /// The client visits the animals of a habitat last to first.
    fn each_animal(&mut self, habitat: u32, mut action: impl FnMut(&mut farm::Animal, &mut farm::Habitat, &mut LogicRandom)) {
        if let Some(habitat) = self.habitats.iter_mut().find(|h| h.instance == habitat) {
            let instance = habitat.instance;
            for animal in self.farm.iter_mut().rev().filter(|a| a.habitat == instance) {
                action(animal, habitat, &mut self.rng);
            }
        }
    }

    fn select(&mut self, habitat: u32, selected: u32) {
        self.each_animal(habitat, |animal, habitat, rng| animal.select(animal.instance == selected, habitat, rng));
    }

    /// After an instant completion the client selects the other growing
    /// animal in the habitat with the lowest progress (0x6e6f1c).
    fn select_next(&mut self, completed: u32) {
        let Some(habitat) = self.farm.iter().find(|a| a.instance == completed).map(|a| a.habitat) else { return };
        let next = self.farm.iter().rev()
            .filter(|a| a.habitat == habitat && a.instance != completed)
            .filter_map(|a| a.progress().map(|progress| (progress, a.instance)))
            .min_by_key(|(progress, _)| *progress);
        if let Some((_, instance)) = next { self.select(habitat, instance); }
    }

    /// Finishing a building or buying land releases 100 butterflies around it (0x16c8de).
    fn celebrate(&mut self, center: Point) {
        for _ in 0..100 {
            if self.ambient.len() > 1000 { break; }
            let x = self.rng.draw(1024);
            let y = self.rng.draw(1024);
            let position = center + Point::new(x - 512, y - 512);
            spawner::Spawner::spawn(0, (position, true), Point::default(), &mut self.ambient, &mut self.rng);
        }
        self.spawner.end_wave();
    }

    /// Ambient animals now in the world, saved or not.
    pub fn ambient_count(&self) -> usize { self.ambient.len() }
    pub fn has_ambient(&self, instance: u32) -> bool { self.ambient.iter().any(|a| a.instance == Some(instance)) }

    /// Picks the table row for an ambient animal of this behavior (0x9ba60).
    pub fn ambient_row(&mut self, behavior: i32) -> Option<u32> {
        let rows: Vec<_> = tables()["ambient_animals"].iter().filter(|r| r.get("Name").is_some_and(|n| !n.is_empty())).collect();
        let start = self.rng.draw(rows.len() as i32) as usize;
        (0..rows.len()).map(|i| (start + i) % rows.len())
            .find(|&i| integer(rows[i], "Behavior") == behavior).map(|i| i as u32)
    }

    /// Level, goods and land decide what spawns next.
    pub fn update_home(&mut self, stats: &BTreeMap<u32, u32>, bits: &Value) {
        self.pet_land.clone_from(&bits["80"]);
        self.mystery.update_context(stats.get(&1900002).copied().unwrap_or(1), &bits["80"]);
        self.visitors.stats.clone_from(stats);
        self.create_tom(stats, true);
        self.level_up(stats);
        self.wheel_player.needs_keys = wheel::needs_keys(bits);
    }

    /// A level-up during play adds the wheel at once, so its draws come before
    /// any others of the same command. The client has not unlocked the new
    /// level's items at that point, and they cannot be prizes yet.
    pub fn level_up(&mut self, stats: &BTreeMap<u32, u32>) {
        let before = self.wheel_player;
        self.wheel_player.level = stats.get(&1900002).copied().unwrap_or(1);
        self.reputation = stats.get(&1900105).copied().unwrap_or(0);
        if self.own_farm && self.wheel_player.level >= builder::LEVEL {
            // Unlocking also takes achievement points, but the spawner does not.
            self.builder.get_or_insert_default().unlocked = super::feature_unlocked("FarmCustomization", stats).unwrap_or(false);
        }
        if self.tick > 0 && self.own_farm && self.mailbox.is_none() && self.wheel_player.level >= 15 {
            self.mailbox = Some(mailbox::Mailbox::new(self.rng.state));
        }
        // At tick 0 the client adds a missing wheel itself; see `step`.
        if self.tick == 0 || self.wheel.is_some() || !super::feature_unlocked("SpinWheelCar", stats).unwrap_or(false) { return; }
        self.wheel = Some(wheel::Wheel::new(clock_at(self.clock, self.tick), true, before, &mut self.rng));
    }

    /// Call after changing what stands on the farm.
    pub fn rebuild_grid(&mut self, land: &Value) {
        self.pets.rebuild(land, &mut self.rng);
        self.helpers.replan(&mut self.pets, land);
        if let Some(builder) = &mut self.builder { builder.replan(&mut self.pets, land); }
    }

    pub(super) fn owns_land(&self, tile: Point) -> bool { self.mystery.owns_tile(tile) }

    /// Whether objects of these corners and sizes can stand together on the
    /// farm with `fixed`.
    pub(super) fn fits(&self, fixed: &[Object], land: &Value, rects: &[(Point, Point)]) -> bool {
        self.pets.fits(fixed, land, rects)
    }

    /// See [`layouts::Step`]. The client rebuilds its walk grid at each of
    /// these points, which can send running pets on a new path.
    pub(super) fn layout_step(&mut self, step: &layouts::Step, land: &Value) {
        use layouts::Step;
        match step {
            Step::Open => {
                self.take_box(land);
                self.editing = true;
            }
            Step::Ground(objects) => self.set_ground(objects, land),
            Step::Close(objects) => {
                self.editing = false;
                self.set_ground(objects, land);
                self.return_box(objects, land);
            }
            Step::Activate(objects) => {
                self.take_box(land);
                self.set_ground(objects, land);
                self.spawner.dirty = true;
                self.return_box(objects, land);
            }
        }
    }

    fn set_ground(&mut self, objects: &[Object], land: &Value) {
        let ground: Vec<_> = objects.iter().filter(|o| class(o) != 53).cloned().collect();
        for habitat in ground.iter().filter(|o| class(o) == 79) {
            self.pets.update_habitat(habitat, false, &mut self.rng);
        }
        self.pets.remember(&ground);
        self.rebuild_grid(land);
    }

    fn take_box(&mut self, land: &Value) {
        if !std::mem::take(&mut self.mystery.active) { return; }
        self.box_away = true;
        self.pets.remove_box();
        self.rebuild_grid(land);
    }

    fn return_box(&mut self, objects: &[Object], land: &Value) {
        if !std::mem::take(&mut self.box_away) { return; }
        self.mystery.active = true;
        self.mystery.update_objects(objects);
        if let Some(tile) = self.mystery.find_tile(&mut self.rng) {
            self.pets.spawn_box(tile, land, &mut self.rng);
            self.helpers.replan(&mut self.pets, land);
            if let Some(builder) = &mut self.builder { builder.replan(&mut self.pets, land); }
        }
    }

    /// The client adds a missing Tom to an unlocked farm. When that happens on
    /// reaching the unlock level during play, he waits for command 33.
    pub fn create_tom(&mut self, stats: &BTreeMap<u32, u32>, playing: bool) {
        if self.tom.is_some() || !super::feature_unlocked("Boy", stats).unwrap_or(false) { return; }
        let unlock = tables()["features"].iter().find(|r| r.get("Name").is_some_and(|n| n == "Boy"))
            .map_or(0, |row| integer(row, "UnlockLevel"));
        let level = stats.get(&1900002).copied().unwrap_or(1);
        self.tom = Some(tom::Tom::new(playing && level == unlock as u32));
    }

    pub fn disable_generated_visitors(&mut self) { self.visitors.disabled = true; }

    pub fn visitor_offer(&self, instance: u32) -> Option<Offer> { self.visitors.offer_of(instance) }

    /// What visitors add to the turn checksum: themselves and then most of
    /// the farm. A farm without visitors adds nothing.
    pub fn checksum(&self, objects: &[Object]) -> Vec<Step> {
        let mut steps = Vec::new();
        if self.visitors.is_empty() { return steps; }
        self.visitors.checksum(&mut steps);
        for kind in OWN_FARM_CHECKSUM {
            let before = steps.len();
            self.class_checksum(kind, objects, &mut steps);
            if steps.len() == before { break; }
        }
        steps
    }

    fn class_checksum(&self, kind: u32, objects: &[Object], steps: &mut Vec<Step>) {
        let mut of_kind: Vec<_> = objects.iter().filter(|o| class(o) == kind).collect();
        of_kind.sort_by_key(|o| o.instance);
        match kind {
            // The client always has a roadside shop.
            35 if of_kind.is_empty() => hash_object(&Object {
                instance: 3500000, value: serde_json::json!({"ID": 3500000}), harvested: false, state: Value::Null,
            }, steps),
            13 => {
                for object in of_kind {
                    let Some(animal) = self.farm.iter().find(|a| a.instance == object.instance) else { continue };
                    animal.checksum(object.value["ID"].as_u64().unwrap_or(0) as u32, steps);
                }
            }
            // Habitat pieces are not saved: the client makes them on load.
            12 => {
                let mut habitats: Vec<_> = objects.iter().filter(|o| class(o) == 11).collect();
                habitats.sort_by_key(|o| o.instance);
                let mut next = 0;
                for object in habitats { farm::piece_checksum(object, &mut next, steps); }
            }
            11 => {
                for object in of_kind {
                    let Some(habitat) = self.habitats.iter().find(|h| h.instance == object.instance) else { continue };
                    hash_object(object, steps);
                    steps.extend(habitat.checksum_counts(object, &self.farm).map(Step::Int));
                }
            }
            // The truck is not saved either; it is checked where it drives.
            2 => {
                if self.wheel_player.level < TRUCK_LEVEL { return; }
                let Ok(row) = definition(200000) else { return };
                let position = self.truck.position().unwrap_or_else(truck::Truck::parked);
                let size = Point::new(integer(row, "TileWidth").max(1), integer(row, "TileHeight").max(1));
                steps.extend(object_checksum(200000, 200000, position, size, false, 0));
            }
            _ => {
                for object in of_kind { hash_object(object, steps); }
            }
        }
    }

    pub fn mystery_removed(&mut self, opened: bool) {
        self.mystery.redraw(opened, &mut self.rng);
        self.mystery.active = false;
    }

    /// Whether a checked box was already expected by this prediction.
    pub fn mystery_checked(&mut self) -> bool {
        std::mem::replace(&mut self.mystery.active, true)
    }

    fn wheel_unlocked(&self) -> bool {
        super::feature_unlocked("SpinWheelCar", &BTreeMap::from([(1900002, self.wheel_player.level)])).unwrap_or(false)
    }

    /// Draws for the vouchers of truck orders made in the odd pass of `tick`.
    pub(super) fn roll_vouchers(&mut self, tick: u32, bound: i32, count: usize) {
        self.voucher_rolls = Some((tick, bound, count));
        self.vouchers.clear();
    }

    pub(super) fn defer_board(&mut self) {
        self.defer_board = self.tick < 2;
    }

    pub(super) fn finish_board(&mut self) {
        if std::mem::take(&mut self.defer_board) {
            for _ in 0..self.board_draws {
                self.rng.step();
            }
        }
    }

    pub(in crate::replay) fn helper_inputs(&mut self, inputs: [helpers::HelperInput; 2]) {
        self.helper_inputs = inputs;
    }

    fn step(&mut self) {
        self.begin_step();
        self.finish_step();
    }

    /// Run through class 178's position in the odd pass. Replay then advances
    /// the house and its work before class 181 makes its slow decisions.
    pub(in crate::replay) fn begin_step(&mut self) {
        if self.tick == 0 {
            let (early, late) = pets::STARTUP_FIXED.split_at(pets::BEFORE_SPAWNER);
            for &kind in early { self.pets.add_fixed(kind, &self.pet_land, &mut self.rng); }
            self.spawner.roll = self.rng.draw(100);
            self.spawner.rebuild(&self.landmarks, &mut self.rng);
            self.visitors.redraw(&mut self.rng);
            if !self.has_box_spawner {
                self.mystery.redraw(true, &mut self.rng);
                self.rng.draw(box_time(true, true).1);
            }
            for &kind in late {
                if kind == 74 && self.wheel.is_none() && self.wheel_unlocked() {
                    self.wheel = Some(wheel::Wheel::new(self.clock, false, self.wheel_player, &mut self.rng));
                }
                let enabled = match kind {
                    71 => self.wheel_player.level >= 14,
                    91 => self.wheel_player.level >= 15,
                    74 => self.wheel.is_some(),
                    pets::TOWN_REQUEST_BOARD => self.railcar_repaired,
                    _ => true,
                };
                if kind == 91 && enabled && self.own_farm && self.mailbox.is_none() {
                    // Seeded with the state of the world stream (0x4d2840).
                    self.mailbox = Some(mailbox::Mailbox::new(self.rng.state));
                }
                if enabled { self.pets.add_fixed(kind, &self.pet_land, &mut self.rng); }
            }
        }
        let truck_was_driving = self.truck.position().is_some();
        self.truck.tick();
        if truck_was_driving && self.truck.position().is_none() {
            let land = self.pet_land.clone();
            self.rebuild_grid(&land);
        }
        if let Some(tom) = &mut self.tom { tom.walk(); }
        for animal in &mut self.farm {
            if let Some(habitat) = self.habitats.iter_mut().find(|h| h.instance == animal.habitat) {
                animal.fast(habitat, &mut self.rng);
            }
        }
        if !self.editing {
            for animal in &mut self.ambient {
                animal.tick(&self.spawner.lists[animal.kind], self.truck.position(), &mut self.rng);
            }
            self.spawner.tick(&self.landmarks, &mut self.ambient, &mut self.rng, self.boat_blocks_fish);
        }
        self.number_ambient();
        self.visitors.tick(&mut self.rng);
        if let Some(tile) = self.mystery.tick(self.editing, &mut self.rng) {
            self.pets.spawn_box(tile, &self.pet_land, &mut self.rng);
            self.helpers.replan(&mut self.pets, &self.pet_land);
            if let Some(builder) = &mut self.builder { builder.replan(&mut self.pets, &self.pet_land); }
        }
        if let Some(wheel) = &mut self.wheel { wheel.tick(clock_at(self.clock, self.tick), self.wheel_player, &mut self.rng); }
        self.pets.step(false, &mut self.rng);
        self.helpers.fast(self.helper_inputs, &mut self.pets, &self.pet_land, &mut self.rng);
        let now = clock_at(self.clock, self.tick);
        if let Some(builder) = &mut self.builder { builder.tick(now, &mut self.pets, &self.pet_land, &mut self.rng); }
        self.ambient.retain(|a| !a.leaving);
        if self.tick & 1 != 0 {
            for animal in &mut self.farm {
                if let Some(habitat) = self.habitats.iter_mut().find(|h| h.instance == animal.habitat) {
                    animal.odd(habitat, &mut self.rng);
                }
            }
            if let Some((_, bound, count)) = self.voucher_rolls.take_if(|roll| roll.0 == self.tick) {
                self.vouchers = (0..count).map(|_| self.rng.draw(bound)).collect();
            }
            if let Some(tom) = &mut self.tom { tom.tick(&mut self.rng); }
            self.pets.step(true, &mut self.rng);
            if let Some(mailbox) = &mut self.mailbox { mailbox.tick(self.wheel_player.level, self.reputation, &mut self.rng); }
        }
    }

    pub(in crate::replay) fn finish_step(&mut self) {
        if self.tick & 1 != 0 {
            self.helpers.odd(self.helper_inputs, &mut self.pets, &self.pet_land, &mut self.rng);
            let now = clock_at(self.clock, self.tick);
            if let Some(builder) = &mut self.builder { builder.odd(self.tick, now, &mut self.rng); }
            if self.tick == 1 && !self.defer_board {
                // All board-game bounds are positive. Their results are unused.
                for _ in 0..self.board_draws { self.rng.step(); }
            }
        }
        self.tick += 1;
    }
}

#[cfg(test)]
mod command_tests {
    use super::*;
    use serde_json::json;

    fn object(instance: u32, value: Value) -> Object {
        Object { instance, value, harvested: false, state: Value::Null }
    }
    fn command(command_type: u32, fields: Vec<Value>) -> TurnCommand {
        super::super::tests::schema_command(command_type, fields)
    }

    #[test]
    fn prediction_follows_commands_the_server_rejects() {
        let mut home = crate::game::starter::new_home().unwrap();
        let mut replay = super::super::Replay::new(&home).unwrap();
        // Tick 20, one truck order for slot 0 at tick 10.
        let body = [20, 0, 1, 28, 0, 10];
        let turn = crate::protocol::messages::EndClientTurn::parse(&body).unwrap();
        let notes = replay.apply(&mut home, &turn, &body);
        assert!(notes.iter().any(|note| note.contains("type=28")), "{notes:?}");
        assert!(replay.worlds.iter().all(|world| world.truck.position().is_some()));
    }

    #[test]
    fn departed_animals_do_not_block_a_new_one() {
        let mut home = crate::game::starter::new_home().unwrap();
        let animal = json!({"ID":4500000,"X":10,"Y":10,"AccurateX":5120,"AccurateY":5120});
        let objects = home.c["Objects"].as_array_mut().unwrap();
        objects.retain(|o| o["ID"].as_u64().unwrap() / 100000 != 45);
        objects.extend(std::iter::repeat_n(animal, 50));
        let spawn = |home: &mut crate::game::home::HomeData, departed: usize| {
            let mut replay = super::super::Replay::new(home).unwrap();
            for world in &mut replay.worlds { world.ambient.drain(..departed); }
            // Behavior 0 at tick 0.
            let mut w = crate::protocol::stream::Writer::new();
            w.vint(0).vint(0).vint(1).vint(50).vint(0).vint(9698).signed_vint(-30).vint(0).vint(0).u8(0).vint(0);
            let body = w.into_bytes();
            let turn = crate::protocol::messages::EndClientTurn::parse(&body).unwrap();
            assert_eq!(turn.decoded.len(), 1);
            replay.apply(home, &turn, &body)
        };
        let saved = |home: &crate::game::home::HomeData| home.c["Objects"].as_array().unwrap().iter()
            .filter(|o| o["ID"].as_u64().unwrap() / 100000 == 45).count();
        assert!(spawn(&mut home.clone(), 0).iter().any(|note| note.contains("ambient list full")));
        assert!(spawn(&mut home, 20).is_empty());
        // The 20 that left are no longer saved.
        assert_eq!(saved(&home), 31);
    }

    #[test]
    fn wheel_resets_when_the_farm_clock_reaches_eight() {
        let reset = |clock: u32, tick: u32| {
            let mut world = World::load(&[], clock, 13, 11, &Value::Null, true);
            world.step();
            world.tick = tick;
            world.step();
            world.wheel.unwrap().state == wheel::State::Arriving
        };
        // Recorded live with a farm clock that started at zero.
        assert!(!reset(0, 872_727) && reset(0, 872_728));
        let seven = 20_809 * 86_400 + 7 * 3600;
        assert!(!reset(seven, 109_090) && reset(seven, 109_091));
    }

    #[test]
    fn moving_a_birdhouse_startles_resting_birds() {
        let mut world = World::load(&[], 0, 13, 11, &Value::Null, true);
        let bird = |kind| {
            let mut animal = ambient::Animal::new(kind, 100, Point::new(29687, 32548), &mut LogicRandom::new(1));
            animal.rest_for(17);
            animal
        };
        world.ambient = vec![bird(1), bird(0)];
        let timers = |world: &World| world.ambient.iter().map(|a| a.rest_left()).collect::<Vec<_>>();
        let deco = |id: u32| object(300024, json!({"ID":id,"X":10,"Y":10}));
        let command = command(3, vec![json!(300024), json!(-4608), json!(2560), json!(false), json!(24), json!(24), json!(300011), json!(6)]);
        world.update_objects(&[deco(300000)], &[deco(300000)], &command, false);
        assert_eq!(timers(&world), [17, 17]);
        world.update_objects(&[deco(300011)], &[deco(300011)], &command, false);
        assert_eq!(timers(&world), [0, 17]);
    }

    #[test]
    fn using_a_tool_on_a_tree_startles_resting_birds() {
        let mut world = World::load(&[], 0, 13, 11, &Value::Null, true);
        let mut bird = ambient::Animal::new(1, 100, Point::new(29687, 32548), &mut LogicRandom::new(1));
        bird.rest_for(17);
        world.ambient = vec![bird];
        world.update_objects(&[], &[], &command(20, vec![json!(500115), json!(5)]), false);
        assert_eq!(world.ambient[0].rest_left(), 17);
        world.update_objects(&[], &[], &command(18, vec![json!(500115), json!(6)]), false);
        assert_eq!(world.ambient[0].rest_left(), 0);
    }

    #[test]
    fn only_listed_commands_rebuild_the_landmark_lists() {
        let deco = object(300000, json!({"ID":300024,"X":10,"Y":10}));
        let mut world = World::load(&[deco.clone()], 0, 13, 11, &Value::Null, true);
        world.spawner.dirty = false;
        world.update_objects(&[deco.clone()], &[], &command(93, vec![json!(300000), json!(5)]), false);
        assert!(!world.spawner.dirty);
        let place = command(4, vec![json!(300000), json!(-1), json!(5120), json!(5120), json!(true), json!(false), json!(6)]);
        world.update_objects(&[], &[deco.clone()], &place, true);
        assert!(!world.spawner.dirty);
        world.update_objects(&[], &[deco], &place, false);
        assert!(world.spawner.dirty);
    }

    #[test]
    fn missing_shop_and_mailbox_are_landmarks() {
        let corners: Vec<_> = landmarks(&[]).iter().map(|o| (o.class, o.corner)).collect();
        assert_eq!(corners, [(35, Point::new(12 * 512, 32 * 512)), (40, Point::new(19 * 512, 32 * 512))]);
    }

    #[test]
    fn tapped_butterfly_speeds_up_and_turns() {
        let butterfly = |id| object(id, json!({"ID":4500000,"X":10,"Y":10,"AccurateX":5120,"AccurateY":5120}));
        let mut world = World::load(&[butterfly(4500000), butterfly(4500001)], 0, 13, 11, &Value::Null, true);
        for animal in &mut world.ambient { animal.speed = 10; }
        world.update_objects(&[], &[butterfly(4500000), butterfly(4500001)], &command(42, vec![json!(4500001), json!(5)]), false);
        let speed = |id| world.ambient.iter().find(|a| a.client_id == Some(id)).unwrap().speed;
        assert_eq!((speed(4500000), speed(4500001)), (10, 44));
    }

    // The RNG words in these tests come from the client's own code.
    #[test]
    fn finished_building_releases_butterflies_and_command_50_aims_its_animal() {
        let site = object(2100000, json!({"ID":2100000,"X":26,"Y":17}));
        let built = object(600000, json!({"ID":600001,"X":26,"Y":17}));
        let mut world = World::load(&[site.clone()], 0, 13, 11, &Value::Null, true);
        world.advance_to(10);
        world.ambient.clear();
        assert!(!world.spawner.wave_over());
        world.rng = LogicRandom::new(0x21aa4cb8);
        world.update_objects(&[site], &[built], &command(17, vec![json!(2100000), json!(7961)]), false);
        assert_eq!((world.rng.state as u32, world.rng.draws), (0xf379cfb4, 500));
        assert_eq!(world.ambient.len(), 100);
        assert!(world.ambient.iter().all(|a| a.kind == 0));
        // The current wave ends with it.
        assert!(world.spawner.wave_over());

        world.rng = LogicRandom::new(0xb44a19bbu32 as i32);
        let row = world.ambient_row(0).unwrap();
        assert!(row < 4);
        let bird = object(4500000, json!({"ID":4500000+row,"X":17,"Y":9,"AccurateX":9186,"AccurateY":5090}));
        world.update_objects(&[], &[bird], &command(50, vec![json!(0), json!(9186), json!(5090), json!(0), json!(0), json!(false)]), false);
        assert_eq!((world.rng.state as u32, world.rng.draws), (0xe2d7eb83, 3));
        let spawned = world.ambient.last().unwrap();
        assert_eq!(spawned.position, Point::new(9186, 5090));
        assert_eq!(spawned.heading, Point::new(-9186, -5090).angle() * 8);
    }

    /// The client replans a walking pet for every fixed object it adds on tick
    /// 1. Two of them come before the first draw of the animal spawner, and a
    /// repaired railcar adds the town request board.
    #[test]
    fn startup_objects_replan_walking_pets_in_client_order() {
        let first_tick = |railcar: bool, own_farm: bool| {
            let mut objects = vec![
                object(7900000, json!({"ID":7900001,"X":24,"Y":28,"Bowls":[false,false,false]})),
                object(7800000, json!({"ID":7800000,"X":30,"Y":30,"Habitat":0,"State":4,"SubState":3,
                    "T":{"StartSeconds":3600,"TicksLeft":50000}})),
            ];
            if railcar { objects.push(object(13000000, json!({"ID":13000001,"X":20,"Y":42}))); }
            let mut world = World::load(&objects, 1, 13, 25, &json!({"80":[-1,-1,-1,-1,-1,-1,-1,-1]}), own_farm);
            super::super::rng::TEST_DRAWS.with(|draws| *draws.borrow_mut() = Some(Vec::new()));
            world.begin_step();
            super::super::rng::TEST_DRAWS.with(|draws| draws.borrow_mut().take().unwrap())
        };
        // Each replan draws a tile, a time and two offsets.
        let broken = first_tick(false, true);
        assert_eq!(broken.iter().position(|&bound| bound == 100), Some(2 * 4), "{broken:?}");
        assert_eq!(first_tick(true, true).len(), broken.len() + 4);
        assert_eq!(first_tick(true, false).len(), first_tick(false, false).len());
    }

    #[test]
    fn buying_a_plot_releases_butterflies_at_its_centre_once() {
        // A captured purchase of plot 8 matches the client's RNG with this centre.
        assert_eq!(mystery::plot_center(8), Some(Point::new(17664, 15360)));
        assert_eq!(mystery::plot_center(9999), None);
        let mut world = World::load(&[], 0, 13, 25, &Value::Null, true);
        world.ambient.clear();
        let buy = command(90, vec![json!(8000008), json!(5)]);
        let before = world.rng.draws;
        world.update_objects(&[], &[], &buy, false);
        assert_eq!((world.ambient.len(), world.rng.draws - before), (100, 500));
        assert!(world.ambient.iter().all(|a| (a.position.x - 17664).abs() <= 512 && (a.position.y - 15360).abs() <= 512));
        // Town plots and plots that are already owned have no burst.
        world.update_objects(&[], &[], &command(90, vec![json!(13300000), json!(6)]), false);
        world.update_home(&BTreeMap::from([(1900002, 25)]), &json!({"80": [1 << 8]}));
        world.update_objects(&[], &[], &buy, false);
        assert_eq!(world.ambient.len(), 100);
    }
}

#[cfg(test)]
mod external_fixture_check {
    use super::*;
    use std::{io::{BufRead, BufReader}, fs::File, path::Path};
    #[test]
    #[ignore = "requires the external world RNG reference fixtures"]
    fn verify_external_fixtures() {
        let root = std::env::var("WORLD_RNG_FIXTURES").unwrap();
        let root = Path::new(&root);
        let index: Value = serde_json::from_reader(File::open(root.join("index.json")).unwrap()).unwrap();
        for (name, info) in index.as_object().unwrap() {
            let farm: Value = serde_json::from_reader(File::open(root.join(format!("{name}.farm.json"))).unwrap()).unwrap();
            let mut next = std::collections::BTreeMap::new();
            let objects: Vec<_> = farm["Objects"].as_array().unwrap().iter().map(|value| {
                let class = value["ID"].as_u64().unwrap() as u32 / 100000;
                let serial = next.entry(class).or_insert(0);
                let instance = class * 100000 + *serial;
                *serial += 1;
                Object { instance, value: value.clone(), harvested: false, state: Value::Null }
            }).collect();
            super::super::rng::TEST_DRAWS.with(|draws| *draws.borrow_mut() = Some(Vec::new()));
            let level = info["level"].as_u64().unwrap_or_else(|| match name.as_str() {
                "r85-idle" => 12,
                "waves-timers-a" | "waves-timers-b" => 10,
                "early-frogs" => 8,
                "early-fish" => 7,
                _ => panic!("{name}: missing fixture level"),
            }) as u32;
            let mut world = World::load(&objects, 0,
                info["tick1_bounds"].as_array().unwrap().len() as u32, level, &Value::Null, true);
            super::super::rng::TEST_DRAWS.with(|draws| {
                assert_eq!(draws.borrow().as_ref().unwrap().len() as u64, info["load_draws"].as_u64().unwrap(), "{name} load draws");
            });
            let reader = BufReader::new(flate2::read::GzDecoder::new(File::open(root.join(format!("{name}.ticks.tsv.gz"))).unwrap()));
            for line in reader.lines().skip(1) {
                let line = line.unwrap();
                let mut cols = line.split('\t');
                let tick = cols.next().unwrap();
                let state = u32::from_str_radix(cols.next().unwrap(),16).unwrap();
                let mut expected: Vec<i32> = cols.next().unwrap().split(',').filter(|v| !v.is_empty()).map(|v| v.parse().unwrap()).collect();
                // The board stand uses only its draw count in the model.
                // Compare all other bounds, and the final word including the board.
                if tick == "1" {
                    expected.truncate(expected.len() - world.board_draws as usize);
                }
                super::super::rng::TEST_DRAWS.with(|draws| draws.borrow_mut().as_mut().unwrap().clear());
                world.step();
                super::super::rng::TEST_DRAWS.with(|draws| assert_eq!(*draws.borrow().as_ref().unwrap(), expected, "{name} bounds tick {tick}"));
                assert_eq!(world.rng.state as u32, state, "{name} tick {tick}");
            }
            assert_eq!(u64::from(world.tick), info["ticks"].as_u64().unwrap(), "{name} tick count");
            eprintln!("{name}: {} ticks exact", world.tick);
        }
        super::super::rng::TEST_DRAWS.with(|draws| *draws.borrow_mut() = None);
    }
}

#[cfg(test)]
mod external_command_check {
    use crate::{protocol::messages::EndClientTurn, replay::{ChecksumCheck, Replay}};
    use serde_json::Value;

    /// Replays recorded sessions, with commands, against client checksums.
    #[test]
    #[ignore = "requires external recorded command sessions"]
    fn verify_recorded_command_sessions() {
        let root = std::env::var("COMMAND_RNG_FIXTURES").unwrap();
        let mut failures = Vec::new();
        for entry in std::fs::read_dir(root).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_stem().unwrap().to_string_lossy().into_owned();
            let data: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            let mut home = crate::game::starter::new_home().unwrap();
            home.c = data["farm"].clone();
            home.avatar_stats = serde_json::from_value(data["avatar_stats"].clone()).unwrap();
            home.replay_state["Bits"] = serde_json::json!({"80": data["expansions"]});
            home.clock = data["clock"].as_u64().unwrap_or(0) as u32;
            home.predefined_orders = data["predefined_orders"].as_u64().unwrap_or(0) as u32;
            let mut replay = Replay::with_visitor_policy(&home, data["visitors_disabled"] == true).unwrap()
                .for_account(data["account_id"].as_u64().unwrap());
            let mut drops = Vec::new();
            for turn in data["turns"].as_array().unwrap() {
                let body: Vec<u8> = turn["body"].as_str().unwrap().as_bytes().chunks(2)
                    .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap()).collect();
                let parsed = EndClientTurn::parse(&body).unwrap();
                let notes = replay.apply(&mut home, &parsed, &body);
                drops.extend(replay.turn_drops.iter().copied());
                // Sessions made by running the client's code offline give the
                // RNG word instead of a full checksum.
                let client = match turn["state"].as_u64() {
                    Some(state) => {
                        let visitors = replay.worlds[0].checksum(&replay.objects);
                        crate::replay::checksum::estimate_for(&home, home.clock, parsed.a, state as u32 as i32, &visitors, &replay.land_tools, data["account_id"].as_u64().unwrap()).unwrap()
                    }
                    None => parsed.b,
                };
                let check = replay.check_checksum(&home, parsed.a, client).unwrap();
                let matched = matches!(check, Some(ChecksumCheck::Matched { synchronized: true, .. }));
                replay.settle_drops(&mut home, matched).unwrap();
                let (pets, habitats) = replay.worlds[0].pets.snapshot();
                for (key, actual) in [("pets", pets), ("habitats", habitats)] {
                    if let Some(expected) = turn.get(key) && actual != *expected {
                        failures.push(format!("{name} tick {}: {key} {actual}, client {expected}", parsed.a));
                    }
                }

                if let Some(expected) = turn["wheel"].as_object() {
                    let wheel = home.c["Objects"].as_array().unwrap().iter().find(|o| o["ID"] == 7400000);
                    for (key, expected) in expected {
                        let Some(wheel) = wheel else { failures.push(format!("{name} tick {}: no wheel", parsed.a)); break };
                        let actual = if key == "WheelPrizes" { wheel[key][0].clone() } else { Value::from(wheel[key].as_i64().unwrap_or(0)) };
                        // The client reports what it holds, not what it would save.
                        if key != "ticks" && actual != *expected && !(key == "State" && *expected == 2 && actual == 4) {
                            failures.push(format!("{name} tick {}: wheel {key} {actual}, client {expected}", parsed.a));
                        }
                    }
                }
                if !matched {
                    let commands: Vec<_> = parsed.decoded.iter().map(|c| c.command_type()).collect();
                    failures.push(format!("{name} tick {}: {check:?}\n  {commands:?}\n  {notes:?}", parsed.a));
                    break;
                }
            }
            eprintln!("{name}: matched to tick {:?}, drops {drops:?}", replay.last_turn);
            if failures.is_empty() {
                assert_eq!(serde_json::json!(drops), data["drops"], "{name}");
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }
}
