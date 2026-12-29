//! Saved booster manager and effects on the timers the farm replays.
use super::*;

const MANAGER: &str = "/AvatarDataObjects/Common/BoosterManager";
const STORAGE: &[&str] = &["BoosterStorage", "BoosterSlots"];
const PENDING: &[&str] = &["PendingBoosters", "PendingBoosterSlots"];
const ACTIVE: &[&str] = &["BoosterList", "Boosters"];
const BOOSTER_ID: &str = "LogicBoosterDataGlobalID";
const PRICES: [u32; 19] = [0, 2, 4, 6, 12, 20, 30, 45, 60, 80, 100, 150, 200, 250, 300, 350, 400, 450, 500];

fn array_mut<'a>(mut value: &'a mut Value, path: &[&str]) -> &'a mut Vec<Value> {
    for key in path {
        if !value.is_object() {
            *value = json!({});
        }
        value = &mut value[*key];
    }
    if !value.is_array() {
        *value = json!([]);
    }
    value.as_array_mut().unwrap()
}

fn manager_mut(home: &mut HomeData) -> &mut Value {
    let mut value = &mut home.a;
    for key in ["AvatarDataObjects", "Common", "BoosterManager"] {
        if !value.is_object() { *value = json!({}); }
        value = &mut value[key];
    }
    value
}

fn id(value: &Value) -> u32 {
    value[BOOSTER_ID].as_u64().unwrap_or(0) as u32
}

fn remove_entry(entries: &mut Vec<Value>, id_: u32) -> Result<Value> {
    let index = entries.iter().position(|v| id(v) == id_).context("booster entry missing")?;
    Ok(entries.remove(index))
}

fn non_free(storage: &[Value]) -> usize {
    storage.iter().filter(|v| v["FreeStorage"] != true).count()
}

pub(super) fn credit(home: &mut HomeData, booster: u32, amount: u32) -> Result<()> {
    ensure!(booster / 100000 == 17, "invalid booster");
    let row = definition(booster)?;
    if data_mode(&row["BoosterType"]) == 4 {
        tracing::debug!(booster, "fishing-specific booster reward skipped");
        return Ok(());
    }
    store_reward(home, booster, amount);
    Ok(())
}

fn store_reward(home: &mut HomeData, booster: u32, amount: u32) {
    let mgr = manager_mut(home);
    for _ in 0..amount.min(6) {
        let storage = array_mut(mgr, STORAGE);
        if non_free(storage) < 3 {
            storage.push(json!({BOOSTER_ID:booster}));
        } else {
            let pending = array_mut(mgr, PENDING);
            if pending.len() >= 3 { break; }
            pending.push(json!({BOOSTER_ID:booster}));
        }
    }
}

pub(crate) fn migrate(home: &mut HomeData) -> Result<()> {
    for key in ["PendingWheelRewards", "PendingMysteryRewards"] {
        let mut boosters = Vec::new();
        if let Some(entries) = home.replay_state.get_mut(key).and_then(Value::as_array_mut) {
            entries.retain(|reward| {
                let item = reward["ID"].as_u64().unwrap_or(0) as u32;
                if item / 100000 == 17 {
                    boosters.push((item, reward["Amount"].as_u64().unwrap_or(1) as u32));
                    false
                } else {
                    true
                }
            });
        }
        for (item, amount) in boosters {
            definition(item)?;
            store_reward(home, item, amount);
        }
    }
    Ok(())
}

fn targets(row: &Row) -> Vec<&'static str> {
    let Some(index) = tables()["boosters"].iter().position(|candidate| std::ptr::eq(candidate, row)) else { return Vec::new(); };
    let rows = &tables()["boosters"][index..];
    rows[..1].iter().chain(rows[1..].iter().take_while(|r| r["Name"].is_empty()))
        .filter_map(|r| r.get("BoosterTarget").filter(|target| !target.is_empty()).map(String::as_str))
        .collect()
}

fn clashes(old: &Row, new: &Row) -> bool {
    if old["BoosterType"] != new["BoosterType"] { return false; }
    let old_targets = targets(old);
    let new_targets = targets(new);
    (old_targets.is_empty() && new_targets.is_empty())
        || old_targets.iter().any(|target| new_targets.contains(target))
}

pub(super) fn percentage(home: &HomeData, kind: &str, target: Option<&str>) -> Result<u32> {
    Ok(active(home, kind, target)?.map_or(0, |(_, pct)| pct))
}

pub(super) fn active_entries(home: &HomeData) -> &[Value] {
    home.a.pointer(MANAGER).and_then(|v| v.pointer("/BoosterList/Boosters"))
        .and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

fn active(home: &HomeData, kind: &str, target: Option<&str>) -> Result<Option<(Value, u32)>> {
    active_in(active_entries(home), kind, target)
}

fn active_in(entries: &[Value], kind: &str, target: Option<&str>) -> Result<Option<(Value, u32)>> {
    for entry in entries {
        if timers::remaining(&entry["Timer"]) == 0 { continue; }
        let row = definition(id(entry))?;
        if row["BoosterType"] == kind && target.is_none_or(|name| {
            let list = targets(row);
            list.contains(&name) || (list.is_empty() && matches!(kind, "FasterTrees" | "FasterBushes"))
        }) {
            return Ok(Some((entry.clone(), number(row, "BoosterPercentage")?)));
        }
    }
    Ok(None)
}

pub(super) fn reduced(seconds: u32, pct: u32) -> u32 {
    seconds.saturating_sub(bonus(seconds, pct))
}

pub(super) fn bonus(value: u32, pct: u32) -> u32 {
    (u64::from(value) * u64::from(pct) / 100).min(u64::from(u32::MAX)) as u32
}

fn age(list: Option<&mut Value>, units: u64) {
    if let Some(entries) = list.and_then(Value::as_array_mut) {
        entries.retain_mut(|entry| {
            if let Some(timer) = entry.get_mut("Timer") { timers::decrement(timer, units); }
            timers::remaining(&entry["Timer"]) > 0
        });
    }
}

pub(super) fn age_manager(home: &mut HomeData, units: u64) {
    age(home.a.pointer_mut("/AvatarDataObjects/Common/BoosterManager/BoosterList/Boosters"), units);
}

pub(super) fn age_manager_in_mode(home: &mut HomeData, units: u64, mode: u32) {
    if let Some(entries) = home.a.pointer_mut("/AvatarDataObjects/Common/BoosterManager/BoosterList/Boosters").and_then(Value::as_array_mut) {
        entries.retain_mut(|entry| {
            let activate_mode = entry["GameMode"].as_u64().unwrap_or(1) as u32;
            let target_mode = definition(id(entry)).map_or(1, |row| data_mode(&row["BoosterType"]));
            if mode == activate_mode || mode == target_mode {
                if let Some(timer) = entry.get_mut("Timer") { timers::decrement(timer, units); }
            }
            timers::remaining(&entry["Timer"]) > 0
        });
    }
}

pub(super) fn start_tree_timer(tree: &mut Value, home: &HomeData) -> Result<()> {
    let row = definition(tree["ID"].as_u64().unwrap_or(0) as u32)?;
    let seconds = tree["GrowTimer"]["StartSeconds"].as_u64().unwrap_or(0) as u32;
    if seconds == 0 { return Ok(()); }
    let kind = if row["IsFruit"].eq_ignore_ascii_case("true") { "FasterTrees" } else { "FasterBushes" };
    let reduced = start_timer(tree, home, kind, &row["Name"], seconds)?;
    if reduced != seconds {
        tree["GrowTimer"] = timers::new(reduced);
        if reduced == 0 { fruit_trees::ripen(tree)?; }
    }
    Ok(())
}

pub(super) fn age_object(object: &mut Value, units: u64) {
    age(object.pointer_mut("/BoosterList/Boosters"), units);
}

pub(super) fn has_active(home: &HomeData) -> bool {
    home.a.pointer("/AvatarDataObjects/Common/BoosterManager/BoosterList/Boosters")
        .and_then(Value::as_array).is_some_and(|entries| !entries.is_empty())
}

fn timer_secs(timer: &Value) -> u32 {
    let units = timers::remaining(timer);
    let seconds = units.saturating_mul(66) / 1000;
    seconds.max(u64::from(units > 0)).min(u64::from(u32::MAX)) as u32
}

fn shorten(object: &mut Value, at: &str, entry: &Value, pct: u32) {
    let Some(timer) = object.pointer_mut(at) else { return; };
    let seconds = timer_secs(timer);
    if seconds == 0 { return; }
    let reduced = reduced(seconds, pct);
    if reduced == seconds { return; }
    *timer = timers::new(reduced);
    let mut copy = entry.clone();
    copy["ProductionTime"] = json!(seconds);
    copy["ReducedProductionTime"] = json!(reduced);
    array_mut(object, ACTIVE).push(copy);
}

pub(super) fn start_timer(object: &mut Value, home: &HomeData, kind: &str, target: &str, seconds: u32) -> Result<u32> {
    let Some((mut entry, pct)) = active(home, kind, Some(target))? else { return Ok(seconds); };
    let reduced = reduced(seconds, pct);
    entry["ProductionTime"] = json!(seconds);
    entry["ReducedProductionTime"] = json!(reduced);
    array_mut(object, ACTIVE).push(entry);
    Ok(reduced)
}

/// Boosted time of a production that moves to the head of its queue. Its copy
/// of the booster replaces those of earlier productions.
pub(super) fn restart_timer(object: &mut Value, entries: &[Value], target: &str, seconds: u32) -> Result<u32> {
    let Some((mut entry, pct)) = active_in(entries, "FasterProcessingBuilding", Some(target))? else { return Ok(seconds); };
    let reduced = reduced(seconds, pct);
    entry["ProductionTime"] = json!(seconds);
    entry["ReducedProductionTime"] = json!(reduced);
    let copies = array_mut(object, ACTIVE);
    copies.retain(|copy| id(copy) != id(&entry));
    copies.push(entry);
    Ok(reduced)
}

fn revert(object: &mut Value, at: &str, booster: u32) {
    let Some(entries) = object.pointer_mut("/BoosterList/Boosters").and_then(Value::as_array_mut) else { return; };
    let Ok(copy) = remove_entry(entries, booster) else { return; };
    let original = copy["ProductionTime"].as_u64().unwrap_or(0) as u32;
    let shorter = copy["ReducedProductionTime"].as_u64().unwrap_or(0) as u32;
    if let Some(timer) = object.pointer_mut(at) {
        let left = timer_secs(timer);
        if left > 0 { *timer = timers::new(left.saturating_add(original.saturating_sub(shorter))); }
    }
}

fn data_mode(kind: &str) -> u32 {
    match kind {
        "FasterFishingBuilding" | "FasterFishingSpots" | "FasterLobsters" | "FasterDucks" => 4,
        "FasterTownBuilding" | "FasterPersonalTrain" => 6,
        _ => 1,
    }
}

impl Replay {
    fn apply_booster(&mut self, entry: &Value, remove: bool) -> Result<()> {
        let booster = id(entry);
        let row = definition(booster)?;
        let kind = row["BoosterType"].as_str();
        let pct = number(row, "BoosterPercentage")?;
        let named = targets(row);
        if kind == "EasierBoat" {
            return self.change_boat_booster(pct / 100, remove);
        }
        for object in &mut self.objects {
            let value = &mut object.value;
            let data_id = value["ID"].as_u64().unwrap_or(0) as u32;
            let class = data_id / 100000;
            let matches_target = || definition(data_id).is_ok_and(|data| named.contains(&data["Name"].as_str()));
            let at = match kind {
                "FasterCrops" if class == 4 && matches_target() => "/Timer",
                "FasterProcessingBuilding" | "FasterFishingBuilding" if class == 6 && matches_target() => "/ProductionList/Productions/0/Timer",
                "FasterBushes" | "FasterTrees" if class == 62 && definition(data_id).is_ok_and(|data| {
                    let is_tree = data["IsFruit"].eq_ignore_ascii_case("true");
                    is_tree == (kind == "FasterTrees") && (named.is_empty() || matches_target())
                }) => "/GrowTimer",
                "FreeRose" | "FreeErnest" if data_id == 17800000 => {
                    let helper = if kind == "FreeRose" { &mut value["Caretaker"] } else { &mut value["Miller"] };
                    let timer = &helper["Timer"];
                    let left = timer_secs(timer);
                    if remove {
                        if helper["State"] == 2 { helper["Timer"] = timers::new(left.saturating_sub(timer_secs(&entry["Timer"]))); }
                    } else {
                        let duration = number(row, "BoosterDurationSeconds")?;
                        if helper["State"] == 2 {
                            helper["Timer"] = timers::new(left.saturating_add(duration));
                        } else {
                            let old = helper["State"].as_i64().unwrap_or(0);
                            helper["BoosterPendingState"] = json!(if matches!(old, 0 | 3 | 4) { old } else { -1 });
                            helper["State"] = json!(2);
                            helper["Version"] = json!(1);
                            if old != 3 { helper["Orders"] = json!([]); }
                            helper["Timer"] = timers::new(duration);
                        }
                    }
                    continue;
                }
                _ => continue,
            };
            if remove { revert(value, at, booster); } else { shorten(value, at, entry, pct); }
        }
        if matches!(kind, "FreeTom" | "FasterTom") {
            let seconds = number(row, "BoosterDurationSeconds")?;
            for world in &mut self.worlds {
                if let Some(tom) = &mut world.tom {
                    tom.apply_booster(kind, seconds, timer_secs(&entry["Timer"]), pct, remove);
                }
            }
        }
        if kind == "FasterBoat" {
            let Some(boat) = self.objects.iter_mut().find(|o| o.value["ID"] == 5800000) else { return Ok(()); };
            let value = &mut boat.value;
            if matches!(value["State"].as_u64(), Some(1 | 2 | 5)) {
                let old_eta = value["Eta"].as_u64().unwrap_or(0) as u32;
                let used = if value["State"] == 1 { value["StateTimer"].as_u64().unwrap_or(0) as u32 } else { 0 };
                if remove {
                    if let Some(entries) = value.pointer_mut("/BoosterList/Boosters").and_then(Value::as_array_mut)
                        && let Ok(copy) = remove_entry(entries, booster)
                    {
                        let original = copy["ProductionTime"].as_u64().unwrap_or(0);
                        let reduced = copy["ReducedProductionTime"].as_u64().unwrap_or(0);
                        value["Eta"] = json!(u64::from(old_eta) + original.saturating_sub(reduced));
                    }
                } else {
                    let left = old_eta.saturating_sub(used);
                    let shorter = reduced(left, pct);
                    value["Eta"] = json!(used + shorter);
                    let mut copy = entry.clone();
                    copy["ProductionTime"] = json!(left);
                    copy["ReducedProductionTime"] = json!(shorter);
                    array_mut(value, ACTIVE).push(copy);
                }
            }
        }
        Ok(())
    }

    pub(super) fn booster_command(&mut self, home: &mut HomeData, kind: u32, fields: &[Value], mode: u32) -> Result<()> {
        ensure!(feature_enabled("Boosters", home)?, "boosters are locked");
        let value = |index: usize| fields.get(index).and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok()).context("invalid booster argument");
        let id_ = value(0)?;
        ensure!(id_ / 100000 == 17, "expected booster ID");
        let row = definition(id_)?;
        match kind {
            212 => {
                let boost_type = row["BoosterType"].as_str();
                let swap = fields.get(1) == Some(&Value::Bool(true));
                let cost = value(2)?;
                ensure!(home.avatar_stats.get(&1900002).copied().unwrap_or(1) >= number(row, "UnlockLevel")?
                    && home.avatar_stats.get(&1900105).copied().unwrap_or(0) >= number(row, "ReputationUnlockLevel")?,
                    "booster level is locked");
                let target_mode = data_mode(boost_type);
                if target_mode != mode {
                    let cache = home.a.pointer(MANAGER).and_then(|mgr| mgr.get("Conditions")).context("missing booster activation status")?;
                    let available = cache["datas"].as_array().zip(cache["values"].as_array())
                        .filter(|(ids, values)| ids.len() == values.len())
                        .is_some_and(|(ids, values)| ids.iter().zip(values).any(|(id, status)| id == &id_ && status == &1));
                    ensure!(available, "booster activation blocked in target mode");
                } else {
                    self.validate_booster_target(home, row)?;
                }
                let mgr = manager_mut(home);
                remove_entry(array_mut(mgr, STORAGE), id_)?;
                let entries = array_mut(mgr, ACTIVE);
                let count = entries.len();
                let old = if swap {
                    ensure!(count <= PRICES.len(), "too many active boosters");
                    Some(remove_entry(entries, id_)?)
                } else {
                    ensure!(count < PRICES.len(), "too many active boosters");
                    ensure!(!entries.iter().any(|entry| definition(id(entry)).is_ok_and(|old| clashes(old, row))), "conflicting active booster");
                    None
                };
                let expected = if row["FreeBooster"].eq_ignore_ascii_case("true") { 0 } else { PRICES[count.min(PRICES.len() - 1)] };
                ensure!(cost == expected, "wrong booster activation price");
                spend_diamonds(&mut home.avatar_stats, cost)?;
                if let Some(old) = old { self.apply_booster(&old, true)?; }
                let entry = json!({BOOSTER_ID:id_, "Timer":timers::new(number(row, "BoosterDurationSeconds")?), "GameMode":mode});
                array_mut(manager_mut(home), ACTIVE).push(entry.clone());
                if target_mode == mode { self.apply_booster(&entry, false)?; }
            }
            213 => {
                let active = fields.get(1) == Some(&Value::Bool(true));
                let entry = remove_entry(array_mut(manager_mut(home), if active { ACTIVE } else { STORAGE }), id_)?;
                if active {
                    if data_mode(row["BoosterType"].as_str()) == mode {
                        self.apply_booster(&entry, true)?;
                    } else {
                        array_mut(manager_mut(home), &["BoosterDeleted", "Boosters"]).push(entry);
                    }
                }
            }
            214 => {
                let pending = value(1)?;
                let mgr = manager_mut(home);
                let entry = remove_entry(array_mut(mgr, PENDING), pending)?;
                let storage = array_mut(mgr, STORAGE);
                remove_entry(storage, id_)?;
                storage.push(entry);
            }
            215 => { remove_entry(array_mut(manager_mut(home), PENDING), id_)?; }
            216 => {
                let cost = value(1)?;
                let mgr = manager_mut(home);
                let entry = remove_entry(array_mut(mgr, PENDING), id_)?;
                let storage = array_mut(mgr, STORAGE);
                let count = non_free(storage);
                let expected = if count < 3 { 0 } else { PRICES[(count - 2).min(PRICES.len() - 1)] };
                ensure!(cost == expected, "wrong booster storage price");
                storage.push(entry);
                spend_diamonds(&mut home.avatar_stats, cost)?;
            }
            _ => unreachable!("booster command dispatch"),
        }
        if has_active(home) { home.timer_saved_at_ms.get_or_insert(now_ms()); }
        Ok(())
    }

    fn validate_booster_target(&self, home: &HomeData, row: &Row) -> Result<()> {
        let kind = row["BoosterType"].as_str();
        let named = targets(row);
        let placed = |id| self.objects.iter().any(|o| o.value["ID"] == id);
        match kind {
            "FasterCrops" => {
                ensure!(named.iter().any(|target| {
                    let level = home.avatar_stats.get(&1900002).copied().unwrap_or(1);
                    tables()["fields"].iter().any(|row| row["Name"] == *target
                        && number(row,"UnlockLevel").is_ok_and(|unlock| level >= unlock))
                }), "no target crops unlocked");
            }
            "FasterProcessingBuilding" | "FasterFishingBuilding" | "FasterTownBuilding" | "FasterPersonalTrain" => {
                ensure!(self.objects.iter().any(|o| {
                    definition(o.value["ID"].as_u64().unwrap_or(0) as u32)
                        .is_ok_and(|data| named.contains(&data["Name"].as_str()))
                }), "booster target is not placed");
            }
            "FreeTom" => ensure!(placed(7000000), "Tom is unavailable"),
            "FasterTom" => ensure!(self.worlds.first().and_then(|world| world.tom.as_ref()).is_some_and(|tom| tom.hired()), "Tom is not hired"),
            "FasterBoat" | "EasierBoat" => ensure!(placed(5800000), "boat is unavailable"),
            "FreeRose" | "FreeErnest" => ensure!(placed(17800000), "helper house is unavailable"),
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn booster_reverts_only_when_discarded_and_ages_offline() {
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.insert(1900002, 45);
        home.c["Objects"].as_array_mut().unwrap().push(json!({
            "ID": crate::game::starter::resolve("Soybean").unwrap().0,
            "X": 5, "Y": 5, "Timer": timers::new(1000)
        }));
        let booster = crate::game::starter::resolve("FasterCrops1_lv1").unwrap().0;
        credit(&mut home, booster, 1).unwrap();
        let mut replay = Replay::new(&home).unwrap();
        replay.booster_command(&mut home, 212, &[json!(booster), json!(false), json!(0)], 1).unwrap();
        let crop = replay.objects.len() - 1;
        let reduced = timers::remaining(&replay.objects[crop].value["Timer"]);
        assert!(reduced < timers::remaining(&timers::new(1000)));
        replay.save_objects(&mut home);
        let saved = home.timer_saved_at_ms.unwrap();
        let aged = elapsed_home(home.clone(), saved + 660);
        let active = aged.a.pointer("/AvatarDataObjects/Common/BoosterManager/BoosterList/Boosters").unwrap();
        assert_eq!(timers::remaining(&active[0]["Timer"]), timers::remaining(&timers::new(7200)) - 10);
        replay.booster_command(&mut home, 213, &[json!(booster), json!(true)], 1).unwrap();
        assert!(timers::remaining(&replay.objects[crop].value["Timer"]) > reduced);
        assert!(!has_active(&home));
    }
}
