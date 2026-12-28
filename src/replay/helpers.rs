//! Caretaker and Miller orders, hire states, and work on the own farm.
use super::*;

const HOUSE: u32 = 17800000;
const AREA: u32 = 18200000;
const NAMES: [&str; 2] = ["Caretaker", "Miller"];
const WORK_UNITS: u32 = 5000 / 66;

/// Whether a hired helper walks around the farm. Their walks draw from the world
/// RNG and are not simulated, so its predictions are wrong meanwhile.
pub(crate) fn hired(home: &HomeData) -> bool {
    home.c["Objects"].as_array().into_iter().flatten()
        .filter(|object| object["ID"] == HOUSE)
        .any(|house| NAMES.iter().any(|name| house[*name]["State"] == 2))
}

fn helper_row(index: usize) -> &'static Row {
    tables()["helpers"].iter().find(|row| row["Name"] == NAMES[index]).expect("farm helper row")
}

fn capacity(home: &HomeData, helper: usize) -> Result<u32> {
    let level = home.avatar_stats.get(&1900002).copied().unwrap_or(1);
    number(level_row(level)?, if helper == 0 { "CaretakerStorageCapacity" } else { "MillerStorageCapacity" })
}

fn has_room(home: &HomeData, helper: usize) -> Result<bool> {
    let used: u64 = home.helper_inventory[helper].iter()
        .filter(|&(&id, _)| id / 100000 != 16)
        .map(|(_, &amount)| u64::from(amount)).sum();
    Ok(used < u64::from(capacity(home, helper)?))
}

fn goods(helper: usize) -> Vec<u32> {
    let kinds: &[u32] = if helper == 0 { &[15] } else { &[23, 27] };
    kinds.iter().flat_map(|&kind| {
        named_data_rows(&tables()[&type_tables()[&kind]]).enumerate()
            .map(move |(index, _)| kind * 100000 + index as u32)
    }).collect()
}

fn inventory_map(item: u32) -> Option<usize> {
    match item / 100000 {
        15 | 16 => Some(0),
        23 | 27 => Some(1),
        _ => None,
    }
}

pub(super) fn available(home: &HomeData, item: u32) -> u32 {
    let helper = inventory_map(item).and_then(|index| home.helper_inventory[index].get(&item)).copied().unwrap_or(0);
    home.avatar_stats.get(&item).copied().unwrap_or(0).saturating_add(helper)
}

pub(super) fn spend_stock(home: &mut HomeData, item: u32, amount: u32) -> Result<()> {
    ensure!(available(home, item) >= amount, "insufficient stock for item {item}");
    let from_helper = inventory_map(item).map_or(0, |index| {
        let map = &mut home.helper_inventory[index];
        let held = map.get(&item).copied().unwrap_or(0);
        let spent = held.min(amount);
        if spent > 0 { map.insert(item, held - spent); }
        spent
    });
    if amount > from_helper { remove(&mut home.avatar_stats, item, amount - from_helper)?; }
    Ok(())
}

pub(super) fn advance_house(house: &mut Value, elapsed: u64) {
    for (index, key) in NAMES.into_iter().enumerate() {
        let Some(helper) = house.get_mut(key).filter(|v| v.is_object()) else { continue; };
        let row = helper_row(index);
        let mut left = elapsed;
        match helper["State"].as_u64() {
            Some(2) => {
                let previous = timers::remaining(&helper["Timer"]);
                timers::decrement(&mut helper["Timer"], left);
                if timers::remaining(&helper["Timer"]) > 0 { continue; }
                left = left.saturating_sub(previous);
                let state = match helper["BoosterPendingState"].as_i64() {
                    Some(0) => 0,
                    Some(4) => 4,
                    _ => 3,
                };
                helper["State"] = json!(state);
                helper["OfferDeclined"] = json!(false);
                helper["BoosterPendingState"] = json!(-1);
                if state == 3 { helper["Timer"] = timers::new(number(row, "OfferMinutes").unwrap_or(60) * 60); }
            }
            _ => {}
        }
        if helper["State"] == 3 {
            let previous = timers::remaining(&helper["Timer"]);
            timers::decrement(&mut helper["Timer"], left);
            if timers::remaining(&helper["Timer"]) > 0 { continue; }
            left = left.saturating_sub(previous);
            helper["FreeTimer"] = timers::new(number(row, "FreeUseDelayDays").unwrap_or(30) * 86400);
            helper["Offer"] = json!(0);
            helper["State"] = json!(1);
        }
        if helper["State"] == 1 {
            timers::decrement(&mut helper["FreeTimer"], left);
            if timers::remaining(&helper["FreeTimer"]) == 0 {
                helper["State"] = json!(4);
                helper["OfferDeclined"] = json!(false);
            }
        }
        for key in ["Timer", "FreeTimer"] {
            if helper[key].is_null() { helper.as_object_mut().unwrap().remove(key); }
        }
    }
}

impl Replay {
    pub(super) fn helper_command(&mut self, home: &mut HomeData, kind: u32, fields: &[Value]) -> Result<()> {
        ensure!(feature_enabled("FarmHelpers", home)?, "farm helpers are locked");
        let value = |index: usize| fields.get(index).and_then(Value::as_u64)
            .and_then(|n| usize::try_from(n).ok()).context("invalid helper argument");
        if kind == 206 {
            let index = self.objects.iter().position(|o| o.value["ID"] == AREA).context("helper collection area missing")?;
            let list = &mut self.objects[index].value["ItemList"];
            let first = list["Donations"].as_array().and_then(|items| items.first()).and_then(Value::as_u64)
                .context("helper collection area empty")? as u32;
            market::item_unlocked(home, first)?;
            let item = list["Donations"].as_array_mut().and_then(Vec::pop).and_then(|id| id.as_u64())
                .context("invalid helper collection item")? as u32;
            ensure!(production::storage_room(home, item, 1)?, "storage is full");
            if let Some(amounts) = list["Amounts"].as_array_mut() { amounts.pop(); }
            return add(&mut home.avatar_stats, item, 1);
        }
        let index = if kind == 208 { 0 } else { value(0)? };
        let name = NAMES.get(index).context("invalid helper")?;
        let house = self.objects.iter_mut().find(|o| o.value["ID"] == HOUSE).context("helper house missing")?;
        let helper = &mut house.value[*name];
        match kind {
            205 => {
                let orders = fields.get(1).and_then(Value::as_array).context("missing helper orders")?;
                ensure!(orders.len() == goods(index).len(), "wrong number of helper orders");
                let orders = orders.iter().map(|order| {
                    order.as_u64().or_else(|| order.as_array()?.first()?.as_u64()).context("invalid target stock")
                }).collect::<Result<Vec<_>>>()?;
                ensure!(orders.iter().sum::<u64>() <= u64::from(capacity(home, index)?), "helper order exceeds capacity");
                helper["Orders"] = json!(orders);
            }
            208 => {
                let mode = value(0)?;
                ensure!(mode < 3, "invalid caretaker mode");
                helper["Mode"] = json!(mode);
            }
            209 => {
                ensure!(matches!(helper["State"].as_u64(), Some(3 | 4)), "no helper offer");
                helper["OfferDeclined"] = json!(true);
            }
            _ => unreachable!("helper command dispatch"),
        }
        Ok(())
    }

    pub(super) fn helper_drop(&mut self, item: u32, amount: u32, certain: bool) -> Option<bool> {
        let area = self.objects.iter_mut().find(|o| o.value["ID"] == AREA)?;
        let list = &mut area.value["ItemList"];
        let len = list["Donations"].as_array().map_or(0, Vec::len);
        if len.saturating_add(amount as usize) > replay_config()["MaxHelperDrops"] as usize {
            return Some(false);
        }
        if certain {
            if !list["Donations"].is_array() { list["Donations"] = json!([]); }
            if !list["Amounts"].is_array() { list["Amounts"] = json!(vec![1; len]); }
            list["Donations"].as_array_mut()?.extend(std::iter::repeat_n(json!(item), amount as usize));
            list["Amounts"].as_array_mut()?.extend(std::iter::repeat_n(json!(1), amount as usize));
        }
        Some(true)
    }

    pub(super) fn next_helper_work(&self) -> Option<u32> {
        let house = self.objects.iter().find(|o| o.value["ID"] == HOUSE)?;
        NAMES.into_iter().enumerate().filter(|&(_, name)| house.value[name]["State"] == 2)
            .map(|(index, _)| self.helper_work[index].max(1)).min()
    }

    pub(super) fn run_helpers(&mut self, home: &mut HomeData, elapsed: u32, notes: &mut Vec<ReplayNote>) {
        if elapsed == 0 { return; }
        let Some(house) = self.objects.iter().find(|o| o.value["ID"] == HOUSE).map(|o| o.value.clone()) else { return; };
        for (index, name) in NAMES.into_iter().enumerate() {
            let helper = &house[name];
            self.helper_work[index] = self.helper_work[index].saturating_sub(elapsed);
            if helper["State"] != 2 || self.helper_work[index] != 0 { continue; }
            self.helper_work[index] = WORK_UNITS;
            let ids = goods(index);
            let stock = &home.helper_inventory[index];
            let mut demand: Vec<_> = ids.iter().enumerate().map(|(i, &id)| {
                let target = helper["Orders"][i].as_u64().unwrap_or(0) as u32;
                (id, target.saturating_sub(stock.get(&id).copied().unwrap_or(0)))
            }).collect();
            let result = if index == 0 {
                self.caretaker(home, &mut demand, helper["Mode"].as_u64().unwrap_or(0))
            } else {
                self.miller(home, &mut demand)
            };
            if let Err(error) = result { notes.push(ReplayNote::simulation(format!("farm helper {name}: {error:#}"))); }
        }
    }

    fn miller(&mut self, home: &mut HomeData, demand: &mut [(u32, u32)]) -> Result<()> {
        let (dairy, sugar) = demand.split_at_mut(demand.partition_point(|(id, _)| id / 100000 == 23));
        let mut collected = false;
        let mut started = false;
        for (group, building) in [(dairy, "Dairy"), (sugar, "Sugar_Mill")] {
            if !has_room(home, 1)? { continue; }
            if !collected {
                collected = self.helper_collect_products(home, group, building, 1)?;
            }
            if !started {
                started = self.helper_start_products(home, group, building, 1, &mut BTreeSet::new())?;
            }
        }
        Ok(())
    }

    fn caretaker(&mut self, home: &mut HomeData, demand: &mut [(u32, u32)], mode: u64) -> Result<()> {
        let mut animals = Vec::new();
        for object in self.objects.iter().filter(|o| o.instance / 100000 == 13) {
            let row = definition(object.value["ID"].as_u64().unwrap_or(0) as u32)?;
            let good = crate::game::starter::resolve(&row["Good"])?.0;
            let feed = crate::game::starter::resolve(&row["Feed"])?.0;
            animals.push((object.instance as i32, good, feed));
        }
        let mut collected = false;
        for (good, count) in &mut *demand {
            for &(id, _, _) in animals.iter().filter(|&&(_, item, _)| item == *good) {
                let obj = &self.objects[self.position(id)?].value;
                if !collected && *count > 0 && obj["Fed"] == true && timers::remaining(&obj["Timer"]) == 0 {
                    *count -= 1;
                    if has_room(home, 0)? {
                        self.collect_animal_to(home, id, true)?;
                        collected = true;
                    }
                }
            }
            for &(id, _, _) in animals.iter().filter(|&&(_, item, _)| item == *good) {
                let obj = &self.objects[self.position(id)?].value;
                if obj["Fed"] == true && timers::remaining(&obj["Timer"]) > 0 { *count = count.saturating_sub(1); }
            }
        }
        let feed_priority = |demand: &[(u32, u32)], good: u32| {
            demand.iter().position(|&(item, count)| item == good && count != 0)
        };
        let mut fed = false;
        for &(id, good, feed) in &animals {
            if let Some(index) = feed_priority(demand, good)
                && self.objects[self.position(id)?].value["Fed"] != true && available(home, feed) > 0
            {
                self.helper_feed(home, id)?;
                demand[index].1 -= 1;
                fed = true;
                break;
            }
        }
        let mut used = BTreeSet::new();
        let mut feeds = self.feed_demand(home, demand, &animals, false);
        if !collected {
            collected = self.helper_collect_products(home, &mut feeds, "Hammermill", 0)?;
        }
        let started = self.helper_start_products(home, &mut feeds, "Hammermill", 0, &mut used)?;
        if mode <= 1 {
            let mut spare = self.feed_demand(home, demand, &animals, true);
            if !collected {
                self.helper_collect_products(home, &mut spare, "Hammermill", 0)?;
            }
            if !started {
                self.helper_start_products(home, &mut spare, "Hammermill", 0, &mut used)?;
            }
        }
        if mode == 0 && !fed {
            for &(id, _, feed) in &animals {
                if self.objects[self.position(id)?].value["Fed"] != true && available(home, feed) > 0 {
                    self.helper_feed(home, id)?;
                    break;
                }
            }
        }
        Ok(())
    }

    fn feed_demand(&self, home: &HomeData, demand: &[(u32, u32)], animals: &[(i32, u32, u32)], spare: bool) -> Vec<(u32, u32)> {
        demand.iter().filter_map(|&(id, count)| {
            let mut matches = animals.iter().filter(|&&(_, item, _)| item == id);
            let &(_, _, feed) = matches.next()?;
            let need = if spare {
                (1 + matches.count() as u32) * number(helper_row(0), "ExcessFeedPerAnimal").unwrap_or(1)
            } else { count };
            Some((feed, need.saturating_sub(available(home, feed))))
        }).collect()
    }

    fn helper_feed(&mut self, home: &mut HomeData, id: i32) -> Result<()> {
        self.feed_animal(home, id)?;
        let command = TurnCommand::Schema { command_type: 15, fields: vec![json!(id)], raw: Vec::new() };
        for world in &mut self.worlds { world.update_objects(&self.objects, &self.objects, &command, false); }
        Ok(())
    }

    fn helper_buildings(&self, name: &str) -> Vec<usize> {
        self.objects.iter().enumerate().filter_map(|(index, o)| {
            let id = o.value["ID"].as_u64()? as u32;
            (id / 100000 == 6 && definition(id).is_ok_and(|data| data["Name"] == name)).then_some(index)
        }).collect()
    }

    fn helper_collect_products(&mut self, home: &mut HomeData, demand: &mut [(u32, u32)], name: &str, helper: usize) -> Result<bool> {
        for building in self.helper_buildings(name) {
            timers::advance_object(&mut self.objects[building].value, 0);
            for (id, count) in &mut *demand {
                if *count == 0 { continue; }
                let finished = self.objects[building].value.pointer("/ProductionList/FinishedProductions")
                    .and_then(Value::as_array);
                if let Some(slot) = finished.and_then(|rows| rows.iter().position(|row| row["ID"] == *id))
                    && self.collect_finished_to(home, building, slot, Some(helper))?
                {
                    *count = count.saturating_sub(production::units(definition(*id)?)?);
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn helper_start_products(&mut self, home: &mut HomeData, demand: &mut [(u32, u32)], name: &str, helper: usize, used: &mut BTreeSet<usize>) -> Result<bool> {
        let buildings = self.helper_buildings(name);
        for _ in 0..1000 {
            let Some((id, count)) = demand.iter_mut().rev().max_by_key(|(_, count)| *count) else { break; };
            if *count == 0 { break; }
            let row = definition(*id)?;
            let output = production::units(row)?.max(1);
            let level = home.avatar_stats.get(&1900002).copied().unwrap_or(1);
            *count = count.saturating_sub(output);
            if number(row, "UnlockLevel")? > level { continue; }
            let minimum = number(helper_row(helper), "MinimumCropLimit")?;
            if !production::recipe(*id)?.iter().all(|&(ingredient, count)| {
                let reserve = if matches!(ingredient / 100000, 4 | 61) && ingredient != 400000 { minimum } else { 0 };
                available(home, ingredient) >= count.saturating_add(reserve)
            }) { continue; }
            for &building in &buildings {
                if used.contains(&building) { continue; }
                let queue = self.objects[building].value.pointer("/ProductionList/Productions").and_then(Value::as_array);
                if queue.is_some_and(|slots| slots.iter().any(|slot| slot["HelperType"] == helper)) {
                    used.insert(building);
                    continue;
                }
                if queue.is_some_and(|slots| slots.iter().any(|slot| slot["ID"] == *id)) {
                    used.insert(building);
                    break;
                }
                if self.start_production_for(home, *id as i32, self.objects[building].instance as i32, Some(helper)).is_ok() {
                    used.insert(building);
                    return Ok(true);
                }
            }
            if buildings.iter().all(|index| used.contains(index)) { break; }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_helper_on_duty_counts_as_hired() {
        let mut home = crate::game::starter::new_home().unwrap();
        assert!(!hired(&home));
        for (caretaker, miller, expected) in [(0, 0, false), (2, 0, true), (3, 4, false), (3, 2, true)] {
            let objects = home.c["Objects"].as_array_mut().unwrap();
            objects.retain(|object| object["ID"] != HOUSE);
            objects.push(json!({"ID": HOUSE, "Caretaker": {"State": caretaker}, "Miller": {"State": miller}}));
            assert_eq!(hired(&home), expected);
        }
    }

    #[test]
    fn caretaker_works_on_first_odd_tick_and_keeps_goods_after_hire() {
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.insert(1900002, 45);
        home.c["Objects"].as_array_mut().unwrap().extend([
            json!({"ID":1300000,"X":0,"Y":0,"AnimalHabitatIndex":0,"Fed":true}),
            json!({"ID":17800000,"Caretaker":{"State":2,"Mode":2,"Orders":[1,0,0,0,0],
                "Timer": {"StartSeconds":1,"TicksLeft":2}}, "Miller":{"State":0}}),
        ]);
        let mut replay = Replay::new(&home).unwrap();
        let mut notes = Vec::new();
        replay.advance_farm(&mut home, 1, &mut notes);
        assert!(home.helper_inventory[0].is_empty());
        replay.advance_farm(&mut home, 2, &mut notes);
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(home.helper_inventory[0][&1500000], 1);
        replay.advance_farm(&mut home, 4, &mut notes);
        assert_eq!(home.helper_inventory[0][&1500000], 1);
        assert_eq!(replay.objects.iter().find(|o| o.value["ID"] == HOUSE).unwrap().value["Caretaker"]["State"], 3);
    }
}
