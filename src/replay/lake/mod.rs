//! Own-fishing replay. The lake snapshot is stored in the account's replay
//! extensions, independently of the farm map and its object serials.
use super::*;
use extended::{continuation_rows, int};
use crate::protocol::messages::OwnHomeData;

mod lure;
mod nets;

pub(crate) const DOCUMENT: &str = "Lake";
pub(super) const SAVED_AT: &str = "LakeSavedAtMs";
const PAID_TOOLS: &str = "UpgradeCollectionToolReadyDatas";

#[derive(Clone, Debug, Default)]
pub(super) struct Run {
    casts: BTreeMap<u32, lure::Cast>,
    checksum: Option<LakeChecksum>,
    animal_phases: BTreeMap<u32, u32>,
}

pub(super) fn seed() -> Result<i32> {
    let mut bytes = [0; 4];
    getrandom::fill(&mut bytes).map_err(|error| anyhow::anyhow!("could not draw a seed: {error}"))?;
    let value = i32::from_ne_bytes(bytes);
    Ok(if value == 0 { -1 } else { value })
}

/// The lake's layout in the resources, which only the first visit reads.
/// Resources from hd-dumper 0.3.0 and older do not have it.
pub(crate) const LAYOUT: &str = "fishing_0.csv";

#[derive(Debug)]
pub(crate) struct MissingLayout;

impl std::fmt::Display for MissingLayout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{LAYOUT} is missing from the resources")
    }
}

impl std::error::Error for MissingLayout {}

fn initial_document() -> Result<Value> {
    read_layout(&crate::data::resource_data::path(LAYOUT))
}

fn read_layout(path: &std::path::Path) -> Result<Value> {
    ensure!(path.is_file(), MissingLayout);
    let mut reader = csv::ReaderBuilder::new().has_headers(false).flexible(true)
        .from_path(path).with_context(|| format!("opening {LAYOUT}"))?;
    let mut section = String::new();
    let mut name = String::new();
    let mut spots = BTreeMap::new();
    let mut buildings = BTreeMap::new();
    for row in reader.records() {
        let row = row?;
        if let Some(marker) = row.get(0).filter(|s| !s.is_empty()) {
            section = marker.to_owned();
            name.clear();
            continue;
        }
        let cell = row.get(1).unwrap_or_default();
        let coords = row.get(2).zip(row.get(3)).and_then(|(x, y)| {
            Some((x.parse::<i32>().ok()?, y.parse::<i32>().ok()?))
        });
        match section.as_str() {
            "SpecialObjects" => {
                if let Some(position) = coords { buildings.insert(cell.to_owned(), position); }
            }
            "Objects" if !cell.is_empty() => name = cell.to_owned(),
            "Objects" => {
                if let Some(position) = coords { spots.insert(name.clone(), position); }
            }
            _ => {}
        }
    }
    let mut objects = Vec::new();
    let rows = tables().get("fishing_spots").context("fishing spot definitions missing")?;
    for (index, row) in named_data_rows(rows).enumerate() {
        let (x, y) = spots.get(&row["Name"]).with_context(|| format!("lake position missing for {}", row["Name"]))?;
        let state = u32::from(row.get("CollectionTool").is_none_or(String::is_empty));
        objects.push(json!({"ID": 9600000 + index, "X": x, "Y": y, "State": state,
            "RandomSeed": seed()?, "RandomSeedFix": 2, "Net": {"RandomSeed": seed()?}}));
    }
    ensure!(!objects.is_empty(), "lake has no spot definitions");
    for (name, id) in [("FishingHut", 9900000), ("BaitMaker", 10000000), ("TackleBox", 10200000),
        ("NetMaker", 10600000), ("LobsterPool", 10700000), ("DuckSalon", 15400000),
        ("FishingBoat", 9500002)]
    {
        let (x, y) = buildings.get(name).with_context(|| format!("lake position missing for {name}"))?;
        objects.push(json!({"ID": id, "X": x, "Y": y}));
    }
    Ok(json!({"Objects": objects}))
}

pub(crate) fn boat_claimed(home: &HomeData) -> bool {
    home.c["Objects"].as_array().into_iter().flatten().any(|o| o["ID"] == 9500001)
}

pub(crate) fn prepare(home: &mut HomeData, now: u64) -> Result<()> {
    if home.replay_state[DOCUMENT].is_null() {
        home.replay_state[DOCUMENT] = initial_document()?;
    }
    let saved = home.replay_state[SAVED_AT].as_u64().unwrap_or(now);
    let aged_at = saved.max(now);
    let elapsed = aged_at / 66 - saved / 66;
    let animal_seconds = aged_at / 1000 - saved / 1000;
    let rules = mastery::Rules::of(home);
    let objects = home.replay_state.pointer_mut("/Lake/Objects").and_then(Value::as_array_mut)
        .context("lake has no Objects array")?;
    let mut mastery = rules.progress(&*objects).offline();
    for object in objects {
        ensure!(object.is_object(), "invalid lake object");
        if object_id(object)? / 100000 == 96 {
            if object["State"].is_null() { object["State"] = json!(0); }
            if object["State"] == 2 { object["State"] = json!(1); }
            ensure!(object["Net"].is_null() || object["Net"].is_object(), "invalid saved net");

            if object["RandomSeed"].is_null() || lure::saved_seed(&object["RandomSeed"])? == 0 {
                object["RandomSeed"] = json!(seed()?);
            }
            if object["Net"]["RandomSeed"].is_null() || lure::saved_seed(&object["Net"]["RandomSeed"])? == 0 {
                object["Net"]["RandomSeed"] = json!(seed()?);
            }
            object["RandomSeedFix"] = json!(2);
        }
        advance_object(object, elapsed, &mut mastery);
        advance_animal(object, animal_seconds);
    }
    home.replay_state[SAVED_AT] = json!(aged_at);
    home.clock = u32::try_from(now / 1000).unwrap_or(0);
    Ok(())
}

pub(super) fn finish_timers(home: &mut HomeData) {
    let rules = mastery::Rules::of(home);
    if let Some(objects) = home.replay_state.pointer_mut("/Lake/Objects").and_then(Value::as_array_mut) {
        let mut mastery = rules.progress(&*objects).offline();
        for object in objects {
            advance_object(object, u64::MAX, &mut mastery);
            advance_animal(object, u64::MAX);
        }
    }
}

pub(crate) fn message(home: &HomeData, mut avatar: OwnHomeData) -> OwnHomeData {
    let common = home.a.pointer("/AvatarDataObjects/Common").cloned().unwrap_or_else(|| json!({}));
    let fishing = home.a.pointer("/AvatarDataObjects/Fishing").cloned().unwrap_or_else(|| json!([]));
    avatar.blobs = [json!({"AvatarDataObjects": {"Fishing": fishing, "Common": common}}),
        json!({}), home.replay_state[DOCUMENT].clone()];
    avatar
}

fn advance_object(value: &mut Value, elapsed: u64, mastery: &mut mastery::Progress) {
    timers::advance_object(value, elapsed, mastery);
    let kind = value["ID"].as_u64().unwrap_or(0) / 100000;
    if kind == 96 && matches!(value["State"].as_u64(), Some(3 | 4)) {
        timers::decrement(&mut value["CooldownTimer"], elapsed);
        if value["CooldownTimer"].is_null() {
            finish_spot(value);
        }
    }
    if matches!(kind, 107 | 154) && value["UpgradeTimer"].is_object() {
        timers::decrement(&mut value["UpgradeTimer"], elapsed);
        if value["UpgradeTimer"].is_null() {
            value.as_object_mut().unwrap().remove("UpgradeTimer");
            value["UpgradeReady"] = json!(true);
        }
    }
}

fn finish_spot(spot: &mut Value) {
    spot["State"] = if spot["State"] == 4 { json!(5) } else { json!(1) };
    spot.as_object_mut().unwrap().remove("CooldownTimer");
}

fn record_day(hut: &mut Value, home: &mut HomeData, clock: u32) -> Result<()> {
    let day = u64::from(clock / 86400);
    let previous = hut["LastFishingDayIndex"].as_u64().unwrap_or(0);
    match day.saturating_sub(previous) {
        0 => {}
        days @ 1..=2 => add(&mut home.avatar_stats, 1900081, days as u32)?,
        _ => { home.avatar_stats.insert(1900081, 1); }
    }
    hut["LastFishingDayIndex"] = json!(day);
    Ok(())
}

fn minutes(row: &Row, key: &str) -> Result<u32> {
    number(row, key)?.checked_mul(60).context("lake timer duration overflow")
}

fn speedup(home: &mut HomeData, full_price: u32, remaining: u64, total: u64) -> Result<()> {
    if home.avatar_stats.get(&1900002).copied().unwrap_or(1) < replay_config()["FREE_DIAMOND_SPEED_UP_BEFORE_LEVEL"] {
        return Ok(());
    }
    let price = u64::from(full_price) * remaining.min(total);
    spend_diamonds(&mut home.avatar_stats, u32::try_from(price.div_ceil(total.max(1)).max(1))?)
}

fn object_id(object: &Value) -> Result<u32> {
    Ok(u32::try_from(object["ID"].as_u64().context("lake object ID missing")?)?)
}

pub(super) fn spot_tools(spot: &Value) -> Result<BTreeMap<u32, u32>> {
    let base = definition(object_id(spot)?)?;
    let rows = tables().get("fishing_spots").context("fishing spot definitions missing")?;
    let mut tools = BTreeMap::new();
    for row in std::iter::once(base).chain(continuation_rows(rows, base)?) {
        if let Some(name) = row.get("CollectionTool").filter(|s| !s.is_empty()) {
            let item = crate::game::starter::resolve(name)?.0;
            let amount = number(row, "CollectionToolAmount")?;
            add(&mut tools, item, amount)?;
        }
    }
    Ok(tools)
}

impl Replay {
    pub(crate) fn new_lake(home: &HomeData, message: &OwnHomeData) -> Result<Self> {
        let mut replay = Self::load_area(home, true, 4)?;
        replay.lake.as_mut().unwrap().checksum = Some(LakeChecksum::new(message));
        Ok(replay)
    }

    pub(crate) fn check_lake_checksum(&mut self, home: &HomeData, turn: &EndClientTurn) -> Result<Option<u32>> {
        let checksum = self.lake.as_mut().and_then(|lake| lake.checksum.as_mut()).context("lake checksum missing")?;
        checksum.update_stats(&home.message().avatar_stats);
        checksum.check(turn.a, turn.b)
    }

    pub(crate) fn is_lake(&self) -> bool {
        self.lake.is_some()
    }

    fn lake_object(&self, instance: i32, class: u32) -> Result<usize> {
        let index = self.position(instance)?;
        ensure!(self.objects[index].instance / 100000 == class, "wrong lake object class");
        Ok(index)
    }

    fn fishing_day(&mut self, home: &mut HomeData) -> Result<()> {
        let hut = self.lake_object(9900000, 99)?;
        let clock = self.now();
        record_day(&mut self.objects[hut].value, home, clock)
    }

    fn unlock_spot(&mut self, home: &mut HomeData, instance: i32) -> Result<()> {
        let index = self.lake_object(instance, 96)?;
        let spot = &mut self.objects[index].value;
        ensure!(spot["State"] == 0, "fishing spot is already unlocked");
        for (item, amount) in spot_tools(spot)? {
            if !spot[PAID_TOOLS].as_array().is_some_and(|paid| paid.contains(&json!(item))) {
                remove(&mut home.avatar_stats, item, amount)?;
            }
        }
        spot.as_object_mut().unwrap().remove(PAID_TOOLS);
        spot["State"] = json!(1);
        add(&mut home.avatar_stats, 1900080, 1)
    }

    fn finish_fishing_timer(&mut self, home: &mut HomeData, instance: i32, net: bool) -> Result<()> {
        let i = self.lake_object(instance, 96)?;
        let spot = &mut self.objects[i].value;
        let (row, duration, price) = if net {
            ensure!(spot["State"] == 4, "net timer is not running");
            let id = u32::try_from(spot["Net"]["Data"].as_u64().context("net data missing")?)?;
            (definition(id)?, "FishingDurationMinutes", "InstantCompleteFishingPrice")
        } else {
            ensure!(spot["State"] == 3, "spot cooldown is not running");
            (definition(object_id(spot)?)?, "CooldownMinutes", "CooldownInstantCompletePrice")
        };
        let total = timers::remaining(&timers::new(minutes(row, duration)?));
        speedup(home, number(row, price)?, timers::remaining(&spot["CooldownTimer"]), total)?;
        finish_spot(spot);
        Ok(())
    }

    fn lake_command(&mut self, home: &mut HomeData, command: &TurnCommand) -> Result<()> {
        // Tutorial rows are saved by the account store, in every area.
        if matches!(command.command_type(), 34 | 35) {
            return Ok(());
        }
        let TurnCommand::Schema { command_type, fields, .. } = command else {
            anyhow::bail!(Unsupported("command unsupported at the lake"));
        };
        let value = |i| int(fields, i);
        let flag = |i: usize| fields.get(i).and_then(Value::as_bool).context("expected command boolean");
        match *command_type {
            4 => {
                ensure!(matches!(value(0)?, 10600001 | 10700001 | 15400001), "invalid lake repair");
                self.run_schema_command(home, *command_type, fields)?;
            }
            10..=13 | 16 | 17 | 30..=32 | 36 | 37 | 39 | 52 | 96 => {
                self.run_schema_command(home, *command_type, fields)?;
            }
            110 => self.finish_cast(home, flag(0)?, value(1)?, value(2)?, value(3)?)?,
            111 => self.cast(home, value(0)?, value(1)?, value(2)?)?,
            109 | 112 => {}
            113 => self.unlock_spot(home, value(0)?)?,
            114 => self.finish_fishing_timer(home, value(0)?, flag(1)?)?,
            115 => self.claim_fish_reward(home, u32::try_from(value(0)?)?)?,
            118 => self.place_net(home, value(0)?, u32::try_from(value(1)?)?)?,
            119 => self.collect_net(home, value(0)?)?,
            120 | 162 => {}
            121 | 122 | 123 | 159 | 160 | 161 => self.lake_animal_command(home, *command_type, value(0)?)?,
            // Positions a new animal inside its building. The position is not saved.
            124 => {
                let class = u32::try_from(value(1)?)?;
                ensure!(matches!(class, 108 | 155), "invalid lake animal class");
                self.lake_object(value(0)?, class)?;
            }
            125 => self.finish_lake_upgrade(home, value(0)?)?,
            126 => self.claim_lake_upgrade(home, value(0)?, usize::try_from(value(1)?)?)?,
            212..=216 => self.booster_command(home, *command_type, fields, 4)?,
            _ => anyhow::bail!(Unsupported("command unsupported at the lake")),
        }
        Ok(())
    }

    fn advance_lake(&mut self, home: &mut HomeData, tick: u32) -> Result<()> {
        let previous = self.clock_tick;
        let elapsed = u64::from(tick / 2 - previous / 2);
        if elapsed > 0 { market::advance(home, elapsed, false); }
        let mut mastery = self.mastery(home);
        let phases = &self.lake.as_ref().unwrap().animal_phases;
        self.clock_tick = tick;
        for object in &mut self.objects {
            advance_object(&mut object.value, elapsed, &mut mastery);
            let phase = phases.get(&object.instance).copied().unwrap_or(0);
            let seconds = tick.saturating_sub(phase) / 30 - previous.saturating_sub(phase) / 30;
            advance_animal(&mut object.value, u64::from(seconds));
        }
        self.advance_bites(tick)
    }

    pub(super) fn apply_lake(&mut self, home: &mut HomeData, turn: &EndClientTurn, body: &[u8]) -> Vec<ReplayNote> {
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
                notes.push(ReplayNote::command(NoteKind::Rejected, index, command, "lake command tick outside turn"));
                continue;
            }
            if let Err(error) = self.advance_lake(home, tick) {
                notes.push(ReplayNote::simulation(format!("lake bite advancement failed: {error:#}")));
            }
            let mut candidate = self.clone();
            let mut snapshot = home.clone();
            match candidate.lake_command(&mut snapshot, command) {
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
        if let Err(error) = self.advance_lake(home, turn.a) {
            notes.push(ReplayNote::simulation(format!("lake bite advancement failed: {error:#}")));
        }
        if turn.decoded.len() != turn.n as usize || !turn.raw_remainder.is_empty() {
            notes.push(ReplayNote::turn(NoteKind::Undecodable, "unknown/truncated command or optional tail retained raw"));
        }
        home.replay_state[DOCUMENT]["Objects"] = json!(self.objects.iter().map(|object| {
            let mut value = object.value.clone();
            if value["ID"].as_u64().is_some_and(|id| id / 100000 == 96) && value["State"] == 2 {
                value["State"] = json!(1);
            }
            value
        }).collect::<Vec<_>>());
        home.replay_state[SAVED_AT] = json!(now);
        if home.roadside_saved_at_ms.is_some() {
            home.roadside_saved_at_ms = Some(now);
        }
        self.seen.insert(body.to_vec());
        if self.seen.len() > 256 { self.seen.pop_first(); }
        self.last_turn = Some(turn.a);
        notes
    }
}

fn advance_animal(value: &mut Value, seconds: u64) {
    if value["ID"].as_u64().is_some_and(|id| matches!(id / 100000, 108 | 155)) && value["State"] == 1 {
        let left = value["Timer"].as_u64().unwrap_or(0).saturating_sub(seconds);
        if left == 0 {
            value["State"] = json!(2);
            value.as_object_mut().unwrap().remove("Timer");
        } else {
            value["Timer"] = json!(left);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home_with_lake() -> HomeData {
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.extend([(1900000, 100000), (1900001, 100), (1900002, 50),
            (9800000, 2), (7700000, 1)]);
        home.replay_state[DOCUMENT] = json!({"Objects": [
            {"ID": 9600000, "State": 1, "RandomSeed": 101, "RandomSeedFix": 2, "Net": {"RandomSeed": 201}},
            {"ID": 9900000},
            {"ID": 10000000},
            {"ID": 10600001},
            {"ID": 10700001, "X": 5, "Y": 6}
        ]});
        home
    }

    fn run(replay: &mut Replay, home: &mut HomeData, tick: u32, commands: &[Vec<u32>]) -> Vec<ReplayNote> {
        let body = crate::replay::tests::turn(tick, commands);
        replay.apply_market_turn(home, &EndClientTurn::parse(&body).unwrap(), &body)
    }

    #[test]
    fn tutorial_commands_are_not_reported() {
        let mut home = home_with_lake();
        let mut replay = Replay::new_lake(&home, &home.message()).unwrap();
        assert!(run(&mut replay, &mut home, 20, &[vec![34, 3600075, 9], vec![35, 3600076, 10]]).is_empty());
    }

    #[test]
    fn escaped_bite_persists_seed_without_cost_or_cooldown() {
        let mut home = home_with_lake();
        let farm = home.c.clone();
        let mut replay = Replay::new_lake(&home, &home.message()).unwrap();
        assert!(run(&mut replay, &mut home, 29, &[vec![111, 9600000, 330, 9800000, 10]]).is_empty());
        assert_eq!(home.replay_state[DOCUMENT]["Objects"][0]["State"], 1);
        assert_eq!(home.replay_state[DOCUMENT]["Objects"][0]["RandomSeed"], 101);
        assert!(run(&mut replay, &mut home, 30, &[vec![110, 0, 9600000, 0, 9800000, 30]]).is_empty());
        let spot = &home.replay_state[DOCUMENT]["Objects"][0];
        assert_ne!(spot["RandomSeed"], 101);
        assert_eq!(spot["State"], 1);
        assert!(spot["CooldownTimer"].is_null());
        assert_eq!(home.avatar_stats[&9800000], 2);
        // The farm retains its own object list.
        assert_eq!(home.c, farm);
    }

    #[test]
    fn a_short_cast_still_uses_up_its_roll() {
        let mut home = home_with_lake();
        let mut replay = Replay::new_lake(&home, &home.message()).unwrap();
        let seed = |home: &HomeData| home.replay_state[DOCUMENT]["Objects"][0]["RandomSeed"].clone();
        // Out of the water after two ticks, long before the bite.
        assert!(run(&mut replay, &mut home, 20, &[
            vec![111, 9600000, 400, 9800000, 10],
            vec![110, 0, 9600000, 0, 0, 12],
        ]).is_empty());
        assert_eq!(seed(&home), 101);
        // The escaped line can't land a fish.
        assert_eq!(run(&mut replay, &mut home, 21, &[vec![110, 1, 9600000, 9700000, 9800000, 21]]).len(), 1);
        assert!(run(&mut replay, &mut home, 60, &[]).is_empty());
        let rolled = seed(&home);
        assert_ne!(rolled, 101);
        assert!(run(&mut replay, &mut home, 200, &[]).is_empty());
        assert_eq!(seed(&home), rolled);
        // A new cast resets the timer, so only the second of these rolls.
        assert!(run(&mut replay, &mut home, 300, &[
            vec![111, 9600000, 400, 9800000, 210],
            vec![110, 0, 9600000, 0, 0, 212],
            vec![111, 9600000, 400, 9800000, 214],
            vec![109, 9600000, 215],
            vec![110, 0, 9600000, 0, 0, 290],
        ]).is_empty());
        let mut twice = home_with_lake();
        twice.replay_state[DOCUMENT]["Objects"][0]["RandomSeed"] = rolled;
        let mut replay = Replay::new_lake(&twice, &twice.message()).unwrap();
        assert!(run(&mut replay, &mut twice, 60, &[vec![111, 9600000, 400, 9800000, 1]]).is_empty());
        assert_eq!(seed(&home), seed(&twice));
    }

    #[test]
    fn railcar_station_repair_charges_coins_and_starts_construction() {
        let mut home = home_with_lake();
        let mut farm = Replay::new(&home).unwrap();
        let (x, y) = crate::game::special_objects::position(13000000).unwrap();
        let repair = [json!(13000001), json!(13000000), json!(x * 512), json!(y * 512), json!(false), json!(false)];
        farm.run_schema_command(&mut home, 4, &repair).unwrap();
        assert_eq!(home.avatar_stats[&1900000], 61000);
        let site = farm.objects.iter().find(|o| o.value["TargetData"] == 13000001).unwrap().instance as i32;
        farm.instant_construction(&mut home, site).unwrap();
        farm.claim_construction(&mut home, site).unwrap();
        assert!(farm.objects.iter().any(|o| o.value["ID"] == 13000001));
    }

    #[test]
    fn barn_can_be_upgraded_from_the_lake() {
        let mut home = home_with_lake();
        let tools = ["Bolt", "Plank", "Duct Tape"].map(|name| crate::game::starter::resolve(name).unwrap().0);
        home.avatar_stats.extend(tools.map(|id| (id, 3)));
        let rank = extended::stat("WarehouseRank").unwrap();
        home.avatar_stats.insert(rank, 2);
        let mut replay = Replay::new_lake(&home, &home.message()).unwrap();
        assert!(run(&mut replay, &mut home, 2, &[vec![11, 1400000, 0, 1]]).is_empty());
        assert_eq!(home.avatar_stats[&rank], 3);
        assert_eq!(tools.map(|id| home.avatar_stats[&id]), [1, 1, 1]);
        let barn = home.c["Objects"].as_array().unwrap().iter()
            .find(|o| o["ID"].as_u64().is_some_and(|id| id / 100000 == 14));
        assert_eq!(barn.unwrap()["Rank"], 3);
    }

    #[test]
    fn lake_timers_and_drops_survive_reload_and_age_offline() {
        let mut home = home_with_lake();
        let mut replay = Replay::new_lake(&home, &home.message()).unwrap();
        home.avatar_stats.insert(10500000, 1);
        assert!(run(&mut replay, &mut home, 1, &[vec![118, 9600000, 10500000, 1]]).is_empty());
        assert_eq!(home.replay_state[DOCUMENT]["Objects"][0]["Net"]["Drops"], json!([10800000]));
        let saved = home.replay_state[SAVED_AT].as_u64().unwrap();
        home = serde_json::from_slice(&serde_json::to_vec(&home).unwrap()).unwrap();
        prepare(&mut home, saved + 6 * 3600 * 1000).unwrap();
        assert_eq!(home.replay_state[DOCUMENT]["Objects"][0]["State"], 5);
        let mut replay = Replay::new_lake(&home, &home.message()).unwrap();
        let notes = run(&mut replay, &mut home, 2, &[
            vec![119, 9600000, 1],
            vec![124, 10800000, 108, 10140, 2076, 1],
            vec![111, 9600000, 33, 9800000, 1],
            vec![110, 1, 9600000, 9700000, 9800000, 2],
        ]);
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(home.avatar_stats[&10800000], 1);
        let objects = &home.replay_state[DOCUMENT]["Objects"];
        assert_eq!(objects[0]["State"], 3);
        assert_eq!(objects[5]["Timer"], 21600);
        let saved = home.replay_state[SAVED_AT].as_u64().unwrap();
        home = serde_json::from_slice(&serde_json::to_vec(&home).unwrap()).unwrap();
        prepare(&mut home, saved + 6 * 3600 * 1000).unwrap();
        assert_eq!(home.replay_state[DOCUMENT]["Objects"][0]["State"], 1);
        assert_eq!(home.replay_state[DOCUMENT]["Objects"][5]["State"], 2);
    }

    #[test]
    fn lake_production_charges_vouchers_and_diamonds_and_checks_tackle_capacity() {
        let mut home = home_with_lake();
        let mut replay = Replay::new_lake(&home, &home.message()).unwrap();
        let notes = run(&mut replay, &mut home, 2, &[
            vec![10, 9800001, 10000000, 1],
            vec![10, 10500002, 10600000, 2],
        ]);
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(home.avatar_stats[&7700000], 0);
        assert_eq!(home.avatar_stats[&1900001], 95);
        let capacity = production::storage_capacity(&home, "tackle_box", "TackleBox", "TackleBoxRank").unwrap();
        home.avatar_stats.insert(9800000, capacity - 1);
        home.avatar_stats.insert(10500000, 1);
        assert!(!production::storage_room(&home, 9800001, 1).unwrap());
        assert!(!production::storage_room(&home, 10500001, 1).unwrap());
    }

    #[test]
    fn fishing_boat_must_be_claimed_and_lake_upgrade_cannot_be_charged_twice() {
        let mut home = home_with_lake();
        let mut farm = Replay::new(&home).unwrap();
        let (x, y) = crate::game::special_objects::position(9500000).unwrap();
        farm.repair_fixed_building(&mut home, 9500001, 9500000, x * 512, y * 512, false).unwrap();
        farm.save_objects(&mut home);
        assert_eq!(home.avatar_stats[&1900000], 65000);
        assert!(!boat_claimed(&home));
        let site = farm.objects.iter().find(|o| o.value["TargetData"] == 9500001).unwrap().instance as i32;
        assert!(farm.claim_construction(&mut home, site).is_err());
        farm.instant_construction(&mut home, site).unwrap();
        farm.claim_construction(&mut home, site).unwrap();
        farm.save_objects(&mut home);
        assert!(boat_claimed(&home));

        let mut lake = Replay::new_lake(&home, &home.message()).unwrap();
        let notes = run(&mut lake, &mut home, 2, &[vec![11, 10700000, 0, 1], vec![11, 10700000, 0, 2]]);
        assert_eq!(notes.len(), 1);
        assert!(notes[0].contains("cannot be upgraded"));
        assert_eq!(home.avatar_stats[&1900000], 20000);
        assert_eq!(home.avatar_stats[&extended::stat("LobsterPoolRank").unwrap()], 2);
        let lobsters = &home.replay_state[DOCUMENT]["Objects"][4];
        assert_eq!(lobsters["Rank"], 2);
        assert_eq!(lobsters["UpgradeTimer"]["StartSeconds"], 43_200);
        let now = home.replay_state[SAVED_AT].as_u64().unwrap() + 43_200_000;
        prepare(&mut home, now).unwrap();
        let mut lake = Replay::new_lake(&home, &home.message()).unwrap();
        let notes = run(&mut lake, &mut home, 2, &[vec![126, 10700000, 2, 1], vec![126, 10700000, 2, 2]]);
        assert_eq!(notes.len(), 1);
        assert!(notes[0].contains("not ready"));
        assert!(home.replay_state[DOCUMENT]["Objects"][4]["UpgradeReady"].is_null());
    }

    #[test]
    fn a_missing_layout_is_told_apart_from_other_errors() {
        let dir = std::env::temp_dir().join(format!("hd-lake-layout-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(LAYOUT);
        assert!(read_layout(&path).unwrap_err().is::<MissingLayout>());
        std::fs::write(&path, "Objects\n").unwrap();
        assert!(!read_layout(&path).unwrap_err().is::<MissingLayout>());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    #[ignore = "requires an authorized fishing_0.csv in the runtime resources"]
    fn first_visit_reads_the_external_layout() {
        let document = initial_document().unwrap();
        let objects = document["Objects"].as_array().unwrap();
        let spots: Vec<_> = objects.iter().filter(|o| object_id(o).unwrap() / 100000 == 96).collect();
        assert_eq!(spots.len(), 15);
        assert_eq!(spots.iter().filter(|o| o["State"] == 1).count(), 2);
        assert!(spots.iter().all(|o| lure::saved_seed(&o["RandomSeed"]).unwrap() != 0
            && lure::saved_seed(&o["Net"]["RandomSeed"]).unwrap() != 0));
    }
}
