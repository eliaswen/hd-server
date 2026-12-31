//! The own town while the player is in it: visitors, their services, the
//! visitor train and building upgrades. The farm is not touched.
use super::*;
use super::visitors::{block, reputation_row};
use extended::int;

/// 30 ticks per second, like every game mode.
const TICKS: u64 = 30;
/// Average waits before the first visitor and between two visitors leaving the
/// train. The client draws them (up to 90 ticks) from its world generator,
/// which the server cannot follow here.
const FIRST_SPAWN_TICKS: u64 = 35;
const SPAWN_TICKS: u64 = 60;
/// Average time a visitor stays after their last service was collected. The
/// client makes the draws for their departure only then.
const HAPPY_TICKS: u32 = 45;
const VILLAGE_CAPACITY: u32 = 1900117;
const VISITOR_COUNT: u32 = 1900118;
const REPUTATION_POINTS: u32 = 1900106;
const VISITORS_COMPLETED: u32 = 1900109;

const SPAWNER: u32 = 13200000;
const TRAIN: u32 = 13500000;
const STATION: u32 = 13700000;
const HALL: u32 = 13800000;
const PERSONAL_TRAIN: u32 = 13900001;
const BOOKSTAND: u32 = 18900001;

// Train states.
const AWAY: u64 = 1;
const ARRIVING: u64 = 2;
const STOPPED: u64 = 3;
const DEPARTING: u64 = 4;

// Visitor states.
const WALKING: u64 = 1;
const QUEUED: u64 = 5;
const SERVED: u64 = 6;
const FINISHED: u64 = 7;
const LEAVING: u64 = 9;

/// The visitor's service at a building, and its places in that building's
/// queue and finished list. -1 means none; the client omits zeros.
const TARGET: &str = "TargetPassengerServiceIndex";
const QUEUE_PLACE: &str = "ServiceIndex";
const FINISHED_PLACE: &str = "FinishedServiceIndex";

#[derive(Clone, Debug)]
pub(in crate::replay) struct Run {
    /// Draws what the client takes from its world generator: the looks and
    /// name of a new visitor. They may differ until the town is loaded again.
    looks: rng::LogicRandom,
    /// Ticks at which served visitors leave.
    departures: std::collections::VecDeque<u32>,
}

impl Run {
    pub(in crate::replay) fn new(clock: u32) -> Self {
        Self { looks: rng::LogicRandom::new(clock as i32), departures: Default::default() }
    }
}

fn index(value: &Value, key: &str) -> i64 {
    value[key].as_i64().unwrap_or(0)
}

fn set_index(value: &mut Value, key: &str, index: i64) {
    if index == 0 {
        value.as_object_mut().unwrap().remove(key);
    } else {
        value[key] = json!(index);
    }
}

fn data_id(value: &Value) -> u32 {
    value["ID"].as_u64().unwrap_or(0) as u32
}

fn class(value: &Value) -> u32 {
    data_id(value) / 100000
}

/// The service a visitor is at a building for.
fn target(visitor: &Value) -> Option<&Value> {
    if class(visitor) != 131 || visitor["State"] == LEAVING { return None; }
    visitor["PassengerServices"].get(usize::try_from(index(visitor, TARGET)).ok()?)
}

fn at_building(visitor: &Value) -> bool {
    target(visitor).is_some() && (index(visitor, QUEUE_PLACE) >= 0 || index(visitor, FINISHED_PLACE) >= 0)
}

/// Rows of a building, one per rank.
fn rows(id: u32) -> Result<Vec<&'static Row>> {
    let table = type_tables().get(&(id / 100000)).and_then(|name| tables().get(name)).context("town building table missing")?;
    Ok(block(table, definition(id)?)?.collect())
}

fn rank(value: &Value) -> usize {
    value["Rank"].as_u64().unwrap_or(1).max(1) as usize
}

/// A bonus in percent, rounded up as the client does.
fn with_bonus(value: u32, percent: u32) -> Result<u32> {
    value.checked_add(u32::try_from((u64::from(value) * u64::from(percent)).div_ceil(100))?).context("town reward overflow")
}

fn speed_up(home: &mut HomeData, price: u32, left: u64, total: u64) -> Result<()> {
    let level = home.avatar_stats.get(&1900002).copied().unwrap_or(1);
    if level < replay_config()["FREE_DIAMOND_SPEED_UP_BEFORE_LEVEL"] { return Ok(()); }
    let cost = (u64::from(price) * left).div_ceil(total.max(1)).max(1);
    spend_diamonds(&mut home.avatar_stats, u32::try_from(cost)?)
}

fn add_reputation(home: &mut HomeData, amount: u32) -> Result<()> {
    let mut level = home.avatar_stats.get(&REPUTATION_LEVEL).copied().unwrap_or(1);
    let mut points = home.avatar_stats.get(&REPUTATION_POINTS).copied().unwrap_or(0) + amount;
    loop {
        let needed = number(reputation_row(level)?, "RepToNextLevel")?;
        if needed == 0 || points < needed || reputation_row(level + 1).is_err() { break; }
        points -= needed;
        level += 1;
        let table = &tables()["reputation_levels"];
        let start = table.iter().position(|row| std::ptr::eq(row, reputation_row(level).unwrap())).unwrap();
        for (i, row) in table[start..].iter().enumerate() {
            if i > 0 && !row["Level"].is_empty() { break; }
            let Some(name) = row.get("GoodReward").filter(|name| !name.is_empty()) else { continue };
            let (item, _) = crate::game::starter::resolve(name)?;
            let amount = number(row, "GoodAmount")?;
            if item / 100000 == 17 {
                boosters::credit(home, item, amount)?;
            } else {
                grant(&mut home.avatar_stats, item, amount)?;
            }
        }
    }
    home.avatar_stats.insert(REPUTATION_LEVEL, level);
    home.avatar_stats.insert(REPUTATION_POINTS, points);
    Ok(())
}

/// Adds the objects the client creates in a town that lacks them. Commands
/// refer to these, and their saved seeds decide what visitors ask for.
pub(super) fn add_fixed_objects(home: &mut HomeData) -> Result<()> {
    let day = now_ms() / 86_400_000;
    let station = definition(STATION)?;
    let fixed = [
        json!({"ID": SPAWNER, "LastHelpRequestDayIndex": day, "ServiceRandomizer": lake::seed()?}),
        json!({"ID": TRAIN, "X": -28, "Y": 21, "State": AWAY, "RandomSeed": lake::seed()?,
            "Passengers": number(station, "NPCTrainMinPassengers")?}),
        json!({"ID": STATION, "X": 19, "Y": 16, "BrokenParts": vec![true; number(station, "BrokenPartCount")? as usize]}),
        json!({"ID": 13900000, "X": 27, "Y": 18, "State": 6}),
        json!({"ID": 18900000, "X": 34, "Y": 3}),
    ];
    let objects = home.replay_state[DOCUMENT]["Objects"].as_array_mut().context("town has no Objects array")?;
    for object in fixed {
        let kind = class(&object);
        if !objects.iter().any(|o| class(o) == kind || o["TargetData"].as_u64().is_some_and(|id| id / 100000 == u64::from(kind))) {
            objects.push(object);
        }
    }
    Ok(())
}

/// Moves a town on by the time since it was saved, before it is sent.
pub(crate) fn catch_up(home: &mut HomeData, now: u64) -> Result<()> {
    let saved = home.replay_state[SAVED_AT].as_u64().unwrap_or(now);
    let now = now.max(saved);
    let mut town = Replay::new_town(home)?;
    town.advance(home, now * TICKS / 1000 - saved * TICKS / 1000, now / 66 - saved / 66)?;
    town.save_town(home, now);
    let count = town.objects.iter().filter(|o| class(&o.value) == 131 && o.value["State"] != LEAVING).count();
    home.avatar_stats.insert(VISITOR_COUNT, u32::try_from(count)?);
    let hall = town.objects.iter().find(|o| data_id(&o.value) == HALL).context("town has no Town Hall")?;
    let capacity = number(rows(HALL)?.get(rank(&hall.value) - 1).context("Town Hall rank out of range")?, "VillageCapacity")?;
    home.avatar_stats.insert(VILLAGE_CAPACITY, capacity);
    Ok(())
}

/// Development action: finishes running services and construction.
pub(in crate::replay) fn finish_timers(home: &mut HomeData) {
    if home.replay_state[DOCUMENT].is_null() { return; }
    let result = Replay::new_town(home).and_then(|mut town| {
        town.advance(home, 0, u64::MAX)?;
        let saved = home.replay_state[SAVED_AT].as_u64().unwrap_or_else(now_ms);
        town.save_town(home, saved);
        Ok(())
    });
    if let Err(error) = result { tracing::warn!(%error, "could not finish town timers"); }
}

impl Replay {
    pub(crate) fn new_town(home: &HomeData) -> Result<Self> {
        Self::load_area(home, true, 6)
    }

    pub(crate) fn is_town(&self) -> bool {
        self.town.is_some()
    }

    fn town_object(&self, id: u32) -> Result<usize> {
        self.objects.iter().position(|o| data_id(&o.value) == id).with_context(|| format!("town has no {id}"))
    }

    fn service_building(&self, instance: i32) -> Result<usize> {
        let i = self.position(instance)?;
        ensure!(class(&self.objects[i].value) == 134, "service building required");
        Ok(i)
    }

    /// Draws from the spawner's saved generator of visitor requests.
    fn draw<T>(&mut self, draw: impl FnOnce(&mut rng::LogicRandom) -> Result<T>) -> Result<T> {
        let spawner = self.town_object(SPAWNER)?;
        let value = &mut self.objects[spawner].value;
        // The client starts an unset generator from the clock of the message.
        let seed = value["ServiceRandomizer"].as_i64().unwrap_or(i64::from(self.clock));
        let mut rng = rng::LogicRandom::new(seed as i32);
        let request = draw(&mut rng)?;
        value["ServiceRandomizer"] = json!(rng.state);
        Ok(request)
    }

    /// Lets one more visitor off the stopped train. Returns false when all
    /// have left it or the town is full.
    fn spawn_visitor(&mut self, home: &mut HomeData) -> Result<bool> {
        let (train, spawner) = (self.town_object(TRAIN)?, self.town_object(SPAWNER)?);
        let spawned = index(&self.objects[spawner].value, "Spawn");
        let stat = |id| home.avatar_stats.get(&id).copied().unwrap_or(0);
        if self.objects[train].value["State"] != STOPPED
            || spawned >= index(&self.objects[train].value, "Passengers")
            || stat(VISITOR_COUNT) >= stat(VILLAGE_CAPACITY) { return Ok(false); }
        let built = self.objects.iter().map(|o| data_id(&o.value)).filter(|id| id / 100000 == 134).collect();
        let request = self.draw(|rng| visitors::generate(rng, &home.avatar_stats, &built))?;
        self.objects[spawner].value["Spawn"] = json!(spawned + 1);

        let kinds = named_data_rows(&tables()["passenger"]).count() as u32;
        let free: Vec<u32> = (0..kinds).map(|row| 13100000 + row)
            .filter(|id| !self.objects.iter().any(|o| data_id(&o.value) == *id)).collect();
        let hid = self.clock.wrapping_mul(1000).wrapping_add(self.clock_tick).wrapping_add(spawned as u32) as i32;
        let looks = &mut self.town.as_mut().unwrap().looks;
        let id = match free.len() {
            0 => 13100000 + looks.draw(i32::try_from(kinds)?) as u32,
            n => free[looks.draw(i32::try_from(n)?) as usize],
        };
        let x = 17 + looks.draw(4);
        let mut visitor = json!({"ID": id, "X": x, "Y": 23, "TargetAccurateX": x * 512, "TargetAccurateY": 23 * 512,
            "State": WALKING, "HID": hid, "NameIndex": looks.draw(70), TARGET: -1,
            "PassengerServices": request.services, "BonusID2": request.bonus.0, "BonusAmount": request.bonus.1});
        if let Some((animal, reward)) = request.animal {
            visitor["DesiredAnimalID"] = json!(animal);
            visitor["AnimalBonusID"] = json!(reward);
        }
        self.create(visitor)?;
        add(&mut home.avatar_stats, VISITOR_COUNT, 1)?;
        Ok(true)
    }

    /// Finds a visitor. The client may let one off the train sooner than the
    /// server did: they always appear in the same order, so catch up.
    fn visitor(&mut self, home: &mut HomeData, instance: i32) -> Result<usize> {
        ensure!(instance / 100000 == 131, "town visitor required");
        while self.next.get(&131).copied().unwrap_or(0) <= (instance % 100000) as u32 {
            if !self.spawn_visitor(home)? { break; }
        }
        let i = self.position(instance)?;
        ensure!(self.objects[i].value["State"] != LEAVING, "visitor is leaving");
        Ok(i)
    }

    /// Sends a visitor away, for which the client draws at once.
    fn dismiss_visitor(&mut self, home: &mut HomeData, i: usize) -> Result<()> {
        self.draw(|rng| visitors::draw_departure(rng, &home.avatar_stats))?;
        self.objects[i].value["State"] = json!(LEAVING);
        remove(&mut home.avatar_stats, VISITOR_COUNT, 1)
    }

    /// The visitor holding a place in a building's queue or finished list.
    fn visitor_at(&self, building: usize, key: &str, place: i64) -> Result<usize> {
        let id = data_id(&self.objects[building].value);
        self.objects.iter().position(|o| {
            target(&o.value).is_some_and(|service| service["ServiceBuildingData"] == id)
                && index(&o.value, key) == place
                && index(&o.value, if key == QUEUE_PLACE { FINISHED_PLACE } else { QUEUE_PLACE }) < 0
        }).context("no visitor for this service")
    }

    /// Takes an entry off a building's queue or finished list, moving the
    /// visitors behind it up. Returns the entry and its visitor.
    fn leave_place(&mut self, building: usize, key: &'static str, place: i32) -> Result<(Value, usize)> {
        let place = usize::try_from(place)?;
        let list = if key == QUEUE_PLACE { "Services" } else { "FinishedServices" };
        let visitor = self.visitor_at(building, key, place as i64)?;
        let services = &mut self.objects[building].value["ServiceList"];
        let entries = services[list].as_array_mut().context("no such town service")?;
        ensure!(place < entries.len(), "no such town service");
        let entry = entries.remove(place);
        let count = entries.len();
        if count == 0 { services.as_object_mut().unwrap().remove(list); }
        set_index(&mut self.objects[visitor].value, key, -1);
        for next in place + 1..=count {
            let i = self.visitor_at(building, key, next as i64)?;
            set_index(&mut self.objects[i].value, key, next as i64 - 1);
        }
        Ok((entry, visitor))
    }

    fn finish_service(&mut self, building: usize, place: i32, keep_timer: bool) -> Result<()> {
        let (mut entry, visitor) = self.leave_place(building, QUEUE_PLACE, place)?;
        if !keep_timer { entry.as_object_mut().context("invalid town service")?.remove("Timer"); }
        let services = &mut self.objects[building].value["ServiceList"];
        if services["FinishedServices"].is_null() { services["FinishedServices"] = json!([]); }
        let finished = services["FinishedServices"].as_array_mut().context("invalid finished services")?;
        finished.push(entry);
        let last = finished.len() as i64 - 1;
        let value = &mut self.objects[visitor].value;
        set_index(value, FINISHED_PLACE, last);
        value["State"] = json!(FINISHED);
        let service = usize::try_from(index(value, TARGET))?;
        value["PassengerServices"][service]["Completed"] = json!(true);
        Ok(())
    }

    /// Timer units a running service has left. The building's time bonus takes
    /// its share off the end (0x185f0e).
    fn service_left(&self, building: usize, place: usize) -> Result<Option<(u64, u64)>> {
        let value = &self.objects[building].value;
        let entry = &value["ServiceList"]["Services"][place];
        if entry["Started"] != true { return Ok(None); }
        let seconds = entry["Timer"]["StartSeconds"].as_u64().unwrap_or(0);
        let total = seconds * 1000 / 66;
        let row = *rows(data_id(value))?.get(index(value, "TimeBonus") as usize).context("time bonus out of range")?;
        let bonus = total * u64::from(number(row, "TimeBonus")?) / 100;
        Ok(Some((timers::remaining(&entry["Timer"]).saturating_sub(bonus), total)))
    }

    /// Moves the town on by `ticks` for the train and `units` for timers.
    fn advance(&mut self, home: &mut HomeData, ticks: u64, units: u64) -> Result<()> {
        for i in 0..self.objects.len() {
            match class(&self.objects[i].value) {
                21 | 54 => timers::advance_object(&mut self.objects[i].value, units, &mut mastery::Progress::default()),
                134 => {
                    let mut place = 0;
                    while let Some(entry) = self.objects[i].value.pointer_mut("/ServiceList/Services").and_then(|list| list.get_mut(place)) {
                        if entry["Started"] == true { timers::decrement(&mut entry["Timer"], units); }
                        // An expired timer is gone, so nothing is left of it.
                        if self.service_left(i, place)?.is_some_and(|(left, _)| left == 0) {
                            self.finish_service(i, i32::try_from(place)?, false)?;
                        } else {
                            place += 1;
                        }
                    }
                }
                _ => {}
            }
        }
        self.advance_train(home, ticks)
    }

    fn advance_train(&mut self, home: &mut HomeData, mut ticks: u64) -> Result<()> {
        let station = self.town_object(STATION)?;
        // The visitor train only runs to a repaired station.
        if !self.objects[station].value["BrokenParts"].is_null() { return Ok(()); }
        let row = *rows(STATION)?.get(rank(&self.objects[station].value) - 1).context("station rank out of range")?;
        let (min, max) = (number(row, "NPCTrainMinPassengers")?, number(row, "NPCTrainMaxPassengers")?);
        let train = self.town_object(TRAIN)?;
        let moves = definition(TRAIN)?;
        let passengers = index(&self.objects[train].value, "Passengers");
        if !(i64::from(min)..=i64::from(max)).contains(&passengers) { self.draw_passengers(train, min, max)?; }
        loop {
            let state = self.objects[train].value["State"].as_u64().unwrap_or(AWAY);
            let length = match state {
                AWAY => u64::from(number(row, "NPCTrainIntervalSeconds")?) * TICKS,
                STOPPED => u64::from(number(moves, "StoppedTime")?),
                _ => u64::from(number(moves, "MoveTime")?),
            };
            ensure!(length > 0, "train schedule missing");
            let timer = index(&self.objects[train].value, "StateTimer").max(0) as u64;
            let step = ticks.min(length.saturating_sub(timer));
            ticks -= step;
            let timer = timer + step;
            if state == STOPPED {
                let spawner = self.town_object(SPAWNER)?;
                while FIRST_SPAWN_TICKS + index(&self.objects[spawner].value, "Spawn") as u64 * SPAWN_TICKS <= timer
                    && self.spawn_visitor(home)? {}
            }
            if timer < length {
                set_index(&mut self.objects[train].value, "StateTimer", timer as i64);
                return Ok(());
            }
            self.set_train(train, match state { AWAY => ARRIVING, ARRIVING => STOPPED, STOPPED => DEPARTING, _ => AWAY })?;
            if state == DEPARTING { self.draw_passengers(train, min, max)?; }
        }
    }

    fn set_train(&mut self, train: usize, state: u64) -> Result<()> {
        let value = &mut self.objects[train].value;
        value["State"] = json!(state);
        value["X"] = json!(if matches!(state, STOPPED | DEPARTING) { 21 } else { -28 });
        set_index(value, "StateTimer", 0);
        let spawner = self.town_object(SPAWNER)?;
        set_index(&mut self.objects[spawner].value, "Spawn", 0);
        Ok(())
    }

    fn draw_passengers(&mut self, train: usize, min: u32, max: u32) -> Result<()> {
        let value = &mut self.objects[train].value;
        let mut rng = rng::LogicRandom::new(index(value, "RandomSeed") as i32);
        value["Passengers"] = json!(min + rng.draw(i32::try_from(max.saturating_sub(min) + 1)?) as u32);
        value["RandomSeed"] = json!(rng.state);
        Ok(())
    }

    pub(in crate::replay) fn advance_town(&mut self, home: &mut HomeData, tick: u32) -> Result<()> {
        while let Some(&leaves) = self.town.as_ref().unwrap().departures.front().filter(|&&leaves| leaves <= tick) {
            self.town.as_mut().unwrap().departures.pop_front();
            self.advance_town_clock(home, leaves)?;
            self.draw(|rng| visitors::draw_departure(rng, &home.avatar_stats))?;
        }
        self.advance_town_clock(home, tick)
    }

    fn advance_town_clock(&mut self, home: &mut HomeData, tick: u32) -> Result<()> {
        let previous = std::mem::replace(&mut self.clock_tick, tick);
        let units = u64::from(tick / 2 - previous / 2);
        if units > 0 { market::advance(home, units, false); }
        self.advance(home, u64::from(tick - previous), units)
    }

    pub(in crate::replay) fn apply_town(&mut self, home: &mut HomeData, turn: &EndClientTurn, body: &[u8]) -> Vec<ReplayNote> {
        if self.seen.contains(body) || self.last_turn.is_some_and(|previous| turn.a < previous) {
            return vec![ReplayNote::duplicate()];
        }
        let now = now_ms();
        *home = clock::elapsed_farm(std::mem::take(home), now);
        self.derby_events.clear();
        achievements::refresh(home);
        let mut notes = Vec::new();
        for (index, command) in turn.decoded.iter().enumerate() {
            let tick = command.tick().unwrap_or(turn.a);
            if tick < self.clock_tick || tick > turn.a {
                notes.push(ReplayNote::command(NoteKind::Rejected, index, command, "town command tick outside turn"));
                continue;
            }
            if let Err(error) = self.advance_town(home, tick) {
                notes.push(ReplayNote::simulation(format!("town advancement failed: {error:#}")));
            }
            let mut candidate = self.clone();
            let mut snapshot = home.clone();
            match candidate.town_command(&mut snapshot, command) {
                Ok(()) => {
                    notes.extend(candidate.warnings.drain(..).map(|(kind, warning)| ReplayNote::command(kind, index, command, warning)));
                    candidate.note_derby_command(home, &snapshot, command);
                    *self = candidate;
                    achievements::refresh(&mut snapshot);
                    *home = snapshot;
                }
                Err(error) => notes.push(ReplayNote::failed(index, command, &error)),
            }
        }
        if let Err(error) = self.advance_town(home, turn.a) {
            notes.push(ReplayNote::simulation(format!("town advancement failed: {error:#}")));
        }
        if turn.decoded.len() != turn.n as usize || !turn.raw_remainder.is_empty() {
            notes.push(ReplayNote::turn(NoteKind::Undecodable, "unknown/truncated command or optional tail retained raw"));
        }
        self.save_town(home, now);
        if home.roadside_saved_at_ms.is_some() {
            home.roadside_saved_at_ms = Some(now);
        }
        self.seen.insert(body.to_vec());
        if self.seen.len() > 256 { self.seen.pop_first(); }
        self.last_turn = Some(turn.a);
        notes
    }

    /// Writes the town, without the visitors who are on their way out.
    pub(in crate::replay) fn save_town(&self, home: &mut HomeData, now: u64) {
        let doors: Vec<_> = self.objects.iter().filter(|o| class(&o.value) == 134).filter_map(|o| {
            let row = definition(data_id(&o.value)).ok()?;
            let at = |axis, door| Some(index(&o.value, axis) + i64::from(number(row, door).ok()?));
            Some((data_id(&o.value), at("X", "VisitorDoorTileX")?, at("Y", "VisitorDoorTileY")?))
        }).collect();
        let objects: Vec<_> = self.objects.iter().filter(|o| class(&o.value) != 131 || o.value["State"] != LEAVING).map(|o| {
            let mut value = o.value.clone();
            // Visitors at a building wait at its door, also after a move.
            if at_building(&value)
                && let Some((_, x, y)) = doors.iter().find(|(id, ..)| target(&value).unwrap()["ServiceBuildingData"] == *id)
            {
                for (axis, accurate, tile) in [("X", "TargetAccurateX", x), ("Y", "TargetAccurateY", y)] {
                    value[axis] = json!(tile);
                    value[accurate] = json!(tile * 512);
                }
            }
            value
        }).collect();
        home.replay_state[DOCUMENT]["Objects"] = json!(objects);
        home.replay_state[SAVED_AT] = json!(now);
        // Land expansions and undetermined bonus drops belong to the player.
        for key in ["Bits", "PendingDrops"] {
            if !self.extra[key].is_null() { home.replay_state[key] = self.extra[key].clone(); }
        }
        for key in [mystery::TOWN_OPENINGS, "PendingMysteryRewards"] {
            if let Some(value) = self.extra.get(key) {
                home.replay_state[key] = value.clone();
            } else if let Some(metadata) = home.replay_state.as_object_mut() {
                metadata.remove(key);
            }
        }
    }

    pub(in crate::replay) fn town_command(&mut self, home: &mut HomeData, command: &TurnCommand) -> Result<()> {
        // Tutorial rows are saved by the account store, in every area.
        if matches!(command.command_type(), 34 | 35) {
            return Ok(());
        }
        let TurnCommand::Schema { command_type, fields, .. } = command else {
            anyhow::bail!(Unsupported("command unsupported in the town"));
        };
        let value = |i| int(fields, i);
        match *command_type {
            // Repairs that are not in the farm's list of repairs.
            4 if [PERSONAL_TRAIN, BOOKSTAND].contains(&(value(0)? as u32)) => {
                let mirrored = fields.get(4) == Some(&json!(true));
                self.repair_fixed_building(home, value(0)? as u32, value(1)?, value(2)?, value(3)?, mirrored)?;
            }
            3 | 4 | 11 | 16 | 18..=20 | 30..=32 | 36 | 37 | 39 | 52 | 53 | 90 | 93 => {
                self.run_schema_command(home, *command_type, fields)?;
            }
            17 => {
                self.run_schema_command(home, *command_type, fields)?;
                self.settle_claim(home)?;
            }
            25 => {
                self.run_schema_command(home, *command_type, fields)?;
                self.open_station()?;
            }
            // Ambient animals and taps.
            42 | 50 | 141 => {}
            44..=46 | 48 => self.mystery_command(home, *command_type, value(0)?)?,
            140 => {
                let i = self.visitor(home, value(0)?)?;
                match value(1)? {
                    3 | 4 => {} // Selecting and deselecting is not saved.
                    2 => {
                        ensure!(!at_building(&self.objects[i].value), "visitor is at a building");
                        self.dismiss_visitor(home, i)?;
                    }
                    1 => {}
                    _ => anyhow::bail!(Unsupported("visitor action unsupported")),
                }
            }
            142 => self.start_service(home, value(0)?, value(1)?)?,
            143 => {
                let building = self.service_building(value(1)?)?;
                let place = usize::try_from(value(0)?)?;
                let (left, total) = self.service_left(building, place)?.context("service is not running")?;
                let price = number(definition(data_id(&self.objects[building].value))?, "InstantCompleteService")?;
                if self.objects[building].value["ServiceList"]["Services"][place]["TutorialInstantCompletePrice"] != true {
                    speed_up(home, price, left, total)?;
                }
                self.finish_service(building, value(0)?, true)?;
            }
            144 => self.collect_service(home, value(0)?, value(1)?)?,
            145 => self.assign_visitor(home, value(0)?, value(1)?, value(2)?)?,
            146 => {
                let (station, train) = (self.town_object(STATION)?, self.town_object(TRAIN)?);
                ensure!(self.objects[train].value["State"] == AWAY, "the train is not away");
                ensure!(self.objects[station].value["BrokenParts"].is_null(), "the station is broken");
                let row = *rows(STATION)?.get(rank(&self.objects[station].value) - 1).context("station rank out of range")?;
                let total = u64::from(number(row, "NPCTrainIntervalSeconds")?) * TICKS;
                let left = total.saturating_sub(index(&self.objects[train].value, "StateTimer").max(0) as u64);
                speed_up(home, number(row, "NPCTrainSpeedUpPrice")?, left, total)?;
                self.set_train(train, ARRIVING)?;
            }
            147 => {
                let building = self.service_building(value(1)?)?;
                let place = usize::try_from(value(0)?)?;
                ensure!(self.objects[building].value["ServiceList"]["Services"][place]["Started"] == false,
                    "service has started or does not exist");
                let (_, visitor) = self.leave_place(building, QUEUE_PLACE, value(0)?)?;
                self.dismiss_visitor(home, visitor)?;
            }
            212..=216 => self.booster_command(home, *command_type, fields, 6)?,
            _ => anyhow::bail!(Unsupported("command unsupported in the town")),
        }
        Ok(())
    }

    /// Queues a visitor at the building for one of their services.
    fn assign_visitor(&mut self, home: &mut HomeData, instance: i32, service: i32, tutorial: i32) -> Result<()> {
        let visitor = self.visitor(home, instance)?;
        let value = &self.objects[visitor].value;
        ensure!(!at_building(value), "visitor is already at a building");
        let wanted = &value["PassengerServices"][usize::try_from(service)?];
        ensure!(wanted["Completed"] == false, "no such open request");
        if tutorial >= 0 {
            let row = definition(u32::try_from(tutorial)?)?;
            ensure!(tutorial / 100000 == 36 && row["Mode"] == "train" && row["Action"] == "SendGrocery",
                "invalid town service tutorial");
            // Command 145 calls 0x4b9f60 for a tutorial service: replace
            // the generated goods with one Wheat and one Egg, without draws.
            let goods = [crate::game::starter::resolve("Wheat")?.0, crate::game::starter::resolve("Egg")?.0];
            let wanted = &mut self.objects[visitor].value["PassengerServices"][service as usize];
            wanted["RequiredGoods"] = json!(goods);
            wanted["RequiredGoodAmounts"] = json!([1, 1]);
        }
        let wanted = &self.objects[visitor].value["PassengerServices"][service as usize];
        let building = self.town_object(u32::try_from(wanted["ServiceBuildingData"].as_u64().context("request has no building")?)?)?;
        let object = &mut self.objects[building].value;
        let slots = number(rows(data_id(object))?.get(index(object, "ServiceSlots") as usize).context("service slots out of range")?, "ServiceSlots")?;
        if object["ServiceList"]["Services"].is_null() { object["ServiceList"]["Services"] = json!([]); }
        let id = data_id(object);
        let queue = object["ServiceList"]["Services"].as_array_mut().context("invalid service queue")?;
        ensure!(queue.len() < slots as usize, "the building's queue is full");
        queue.push(json!({"ID": id, "Started": false, "TutorialInstantCompletePrice": tutorial >= 0, "EventSpeedUp": false}));
        let place = queue.len() as i64 - 1;
        let value = &mut self.objects[visitor].value;
        set_index(value, TARGET, i64::from(service));
        set_index(value, QUEUE_PLACE, place);
        set_index(value, FINISHED_PLACE, -1);
        value["State"] = json!(QUEUED);
        Ok(())
    }

    fn start_service(&mut self, home: &mut HomeData, place: i32, instance: i32) -> Result<()> {
        let building = self.service_building(instance)?;
        let visitor = self.visitor_at(building, QUEUE_PLACE, i64::from(place))?;
        let entry = &self.objects[building].value["ServiceList"]["Services"][usize::try_from(place)?];
        ensure!(entry["Started"] == false, "service has already started");
        let service = target(&self.objects[visitor].value).unwrap();
        for (good, amount) in requested(service)? { remove(&mut home.avatar_stats, good, amount)?; }
        let row = definition(data_id(&self.objects[building].value))?;
        let seconds = number(row, "ServiceTimeMin")? * 60 + number(row, "ServiceTimeSec")?;
        let faster = boosters::percentage(home, "FasterTownBuilding", Some(&row["Name"]))?;
        let entry = &mut self.objects[building].value["ServiceList"]["Services"][place as usize];
        entry["Started"] = json!(true);
        entry["Timer"] = timers::new(boosters::reduced(seconds, faster));
        self.objects[visitor].value["State"] = json!(SERVED);
        Ok(())
    }

    fn collect_service(&mut self, home: &mut HomeData, instance: i32, place: i32) -> Result<()> {
        let building = self.service_building(instance)?;
        let (_, visitor) = self.leave_place(building, FINISHED_PLACE, place)?;
        let value = &self.objects[building].value;
        let rows = rows(data_id(value))?;
        let percent = |rank: &str, column: &str| -> Result<u32> {
            number(rows.get(index(value, rank) as usize).context("service bonus out of range")?, column)
        };
        let (coin_bonus, exp_bonus) = (percent("CoinBonus", "CoinBonus")?, percent("ExpBonus", "ExpAndRepBonus")?);
        let (mut coins, mut xp) = (0, 0);
        for (good, amount) in requested(target(&self.objects[visitor].value).unwrap())? {
            let row = definition(good)?;
            coins += number(row, "OrderPrice")? * amount;
            xp += number(row, "OrderExp")? * amount;
        }
        grant(&mut home.avatar_stats, crate::game::home::CASH, with_bonus(coins, coin_bonus)?)?;
        award_home_xp(home, with_bonus(xp, exp_bonus)?)?;
        add_reputation(home, with_bonus(number(rows[0], "ReputationPerService")?, exp_bonus)?)?;

        let value = &mut self.objects[visitor].value;
        value["State"] = json!(WALKING);
        if value["PassengerServices"].as_array().is_some_and(|services| services.iter().all(|s| s["Completed"] == true)) {
            let bonus = u32::try_from(value["BonusID2"].as_u64().context("visitor has no bonus")?)?;
            let amount = u32::try_from(value["BonusAmount"].as_u64().unwrap_or(1))?;
            grant(&mut home.avatar_stats, bonus, amount)?;
            add(&mut home.avatar_stats, VISITORS_COMPLETED, 1)?;
            remove(&mut home.avatar_stats, VISITOR_COUNT, 1)?;
            value["State"] = json!(LEAVING);
            self.town.as_mut().unwrap().departures.push_back(self.clock_tick + HAPPY_TICKS);
        }
        Ok(())
    }

    /// The first train arrives as soon as the station is repaired.
    fn open_station(&mut self) -> Result<()> {
        let station = self.town_object(STATION)?;
        let value = &mut self.objects[station].value;
        if value["BrokenParts"].as_array().is_some_and(|parts| parts.iter().all(|part| part == false)) {
            value.as_object_mut().unwrap().remove("BrokenParts");
            let train = self.town_object(TRAIN)?;
            self.set_train(train, ARRIVING)?;
        }
        Ok(())
    }

    /// Adds what the client gives a building when its construction is claimed.
    fn settle_claim(&mut self, home: &mut HomeData) -> Result<()> {
        let value = &mut self.objects.last_mut().context("nothing was built")?.value;
        match data_id(value) {
            id if id / 100000 == 134 => value["ServiceList"] = json!({}),
            PERSONAL_TRAIN => {
                value["X"] = json!(30);
                value["State"] = json!(6);
                let capacity = number(definition(PERSONAL_TRAIN)?, "Capacity")?;
                home.avatar_stats.insert(extended::stat("PersonalTrainManagerMaxCapacity")?, capacity);
                home.avatar_stats.insert(extended::stat("PersonalTrainManagerCurrentLevel")?, 1);
            }
            _ => {}
        }
        Ok(())
    }

    /// Command 11 for the station, the Town Hall and service buildings. Each
    /// upgrade costs the tools of the building's current rank.
    pub(in crate::replay) fn upgrade_town_building(&mut self, home: &mut HomeData, i: usize, kind: i32) -> Result<()> {
        let id = data_id(&self.objects[i].value);
        let rows = rows(id)?;
        let rank = rank(&self.objects[i].value);
        let row = *rows.get(rank - 1).context("building rank out of range")?;
        let (key, column) = match (id / 100000, kind) {
            (134, 1) => ("ServiceSlots", "ServiceSlots"),
            (134, 2) => ("CoinBonus", "CoinBonus"),
            (134, 3) => ("ExpBonus", "ExpAndRepBonus"),
            (134, 4) => ("TimeBonus", "TimeBonus"),
            (137, _) => ("Rank", "NPCTrainMaxPassengers"),
            (138, _) => ("Rank", "VillageCapacity"),
            _ => anyhow::bail!("invalid town upgrade type"),
        };
        let step = if key == "Rank" { rank } else { index(&self.objects[i].value, key) as usize + 1 };
        let next = rows.get(step).map_or(Ok(0), |row| number(row, column))?;
        ensure!(next > 0, "town upgrade already at maximum");
        for tool in ["CollectionTool1", "CollectionTool2", "CollectionTool3"] {
            // Only the first row names the tools of some buildings.
            let name = [row, rows[0]].into_iter().find_map(|row| row.get(tool).filter(|name| !name.is_empty()))
                .context("town upgrade tool missing; regenerate resources")?;
            let amount = number(row, &format!("{tool}Amount"))?;
            ensure!(amount > 0, "town upgrade amounts missing; regenerate resources");
            self.spend_item(home, crate::game::starter::resolve(name)?.0, amount)?;
        }
        let value = &mut self.objects[i].value;
        value[key] = json!(step + usize::from(key == "Rank"));
        value["Rank"] = json!(rank + 1);
        if id == HALL { home.avatar_stats.insert(VILLAGE_CAPACITY, next); }
        Ok(())
    }
}

/// Goods and amounts of a request.
fn requested(service: &Value) -> Result<Vec<(u32, u32)>> {
    let list = |key: &str| -> Result<Vec<u32>> {
        serde_json::from_value(service[key].clone()).with_context(|| format!("invalid {key}"))
    };
    let (goods, amounts) = (list("RequiredGoods")?, list("RequiredGoodAmounts")?);
    ensure!(goods.len() == amounts.len(), "request amounts do not match its goods");
    Ok(goods.into_iter().zip(amounts).collect())
}
