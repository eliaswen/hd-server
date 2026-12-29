//! Recipe and production replay. JSON nesting, entry time fields and queued
//! timer start are deliberately documented hypotheses, not runtime evidence.
use super::*;

mod construction;
mod mining;
#[cfg(test)]
mod tests;

pub(super) fn recipe(id: u32) -> Result<Vec<(u32, u32)>> {
    let table = type_tables()
        .get(&(id / 100000))
        .context("recipe table missing")?;
    let rows = &tables()[table];
    let start = rows
        .iter()
        .enumerate()
        .filter(|(_, r)| r.get("Name").is_some_and(|n| !n.is_empty()))
        .nth((id % 100000) as usize)
        .map(|(i, _)| i)
        .context("recipe row missing")?;
    let mut needs = BTreeMap::<u32, u32>::new();
    for (i, row) in rows[start..].iter().enumerate() {
        if i > 0 && row.get("Name").is_some_and(|s| !s.is_empty()) {
            break;
        }
        if let Some(name) = row.get("Requirement").filter(|s| !s.is_empty()) {
            let (id, _) = crate::game::starter::resolve(name)?;
            let amount = number(row, "RequirementAmount")?;
            let held = needs.entry(id).or_default();
            *held = held.checked_add(amount).context("recipe amount overflow")?;
        }
    }
    Ok(needs.into_iter().collect())
}

fn queue(building: &mut Value) -> Result<&mut serde_json::Map<String, Value>> {
    if building.get("ProductionList").is_none_or(Value::is_null) {
        building["ProductionList"] = json!({});
    }
    let list = building["ProductionList"]
        .as_object_mut()
        .context("unrecognized ProductionList nesting")?;
    for key in ["Productions", "FinishedProductions"] {
        if !list.contains_key(key) {
            list.insert(key.into(), json!([]));
        }
        ensure!(list[key].is_array(), "unrecognized {key} nesting");
    }
    Ok(list)
}

pub(super) fn units(row: &Row) -> Result<u32> {
    if row.get("Units").is_some_and(|v| !v.is_empty()) {
        number(row, "Units")
    } else {
        Ok(1)
    }
}

/// Capacity at the avatar's storage rank. The named row starts the item and
/// unnamed continuation rows are its higher ranks. Missing and zero ranks
/// select the first row; out-of-range ranks select the last.
pub(super) fn storage_capacity(
    home: &HomeData,
    table: &str,
    item: &str,
    rank_stat: &str,
) -> Result<u32> {
    let rows = tables()
        .get(table)
        .with_context(|| format!("storage table {table} missing"))?;
    let base = rows
        .iter()
        .find(|row| row.get("Name").is_some_and(|name| name == item))
        .with_context(|| format!("storage item {item} missing"))?;
    let rank = home
        .avatar_stats
        .get(&extended::stat(rank_stat)?)
        .copied()
        .unwrap_or(0)
        .max(1);
    let row = std::iter::once(base)
        .chain(extended::continuation_rows(rows, base)?)
        .take(rank as usize)
        .last()
        .unwrap_or(base);
    number(row, "Capacity")
}

// Item type lists from the native silo (0x14c154) and barn (0x6b1150)
// usage functions. Decorations, currencies and other special storage are
// outside these lists.
const SILO_TYPES: &[u32] = &[4, 61];

const BARN_TYPES: &[u32] = &[
    15, 16, 22, 23, 24, 25, 26, 27, 28, 29, 30, 38, 60, 64, 65, 66, 69, 75, 82, 84,
    101, 109, 117, 118, 119, 121, 129, 145, 150, 152, 153, 166, 167, 168, 169, 176, 177, 202,
];

/// Checks ordinary inventory against the player's avatar capacity and usage,
/// including during visits. Special item types have their own storage rules.
pub(super) fn storage_room(home: &HomeData, id: u32, amount: u32) -> Result<bool> {
    let kind = id / 100000;
    let (types, capacity) = if SILO_TYPES.contains(&kind) {
        (SILO_TYPES, storage_capacity(home, "silos", "Silo", "SiloRank")?)
    } else if BARN_TYPES.contains(&kind) {
        (
            BARN_TYPES,
            storage_capacity(home, "warehouses", "Shed", "WarehouseRank")?,
        )
    } else if [98, 105].contains(&kind) {
        (&[98, 105][..], storage_capacity(home, "tackle_box", "TackleBox", "TackleBoxRank")?)
    } else {
        return Ok(true);
    };
    let held: u64 = home
        .avatar_stats
        .iter()
        .filter(|(id, _)| types.contains(&(**id / 100000)))
        .map(|(_, n)| u64::from(*n))
        .sum();
    Ok(held + u64::from(amount) <= u64::from(capacity))
}

/// Slot purchases and queue validation use the same clamped building rank.
pub(super) fn production_rank(building: &Value, max_rank: usize) -> usize {
    building["Rank"]
        .as_u64()
        .unwrap_or(1)
        .clamp(1, max_rank as u64) as usize
}

fn production_capacity(building: &Value, base: &'static Row) -> Result<usize> {
    let id = building["ID"]
        .as_u64()
        .and_then(|id| u32::try_from(id).ok())
        .context("production building ID missing or invalid")?;
    let table = type_tables()
        .get(&(id / 100000))
        .context("production building table missing")?;
    let rows = tables()
        .get(table)
        .context("production building rows missing")?;
    // The CSV block's row count is the same inferred maximum used by slot purchases.
    let max_rank = extended::continuation_rows(rows, base)?.count() + 1;
    Ok(number(base, "Slots")? as usize + production_rank(building, max_rank) - 1)
}

impl Replay {
    fn building(&self, id: i32, collect: bool) -> Result<usize> {
        let i = self.position(id)?;
        let kind = self.objects[i].instance / 100000;
        ensure!(
            [6, 100, 106].contains(&kind) || (collect && kind == 63),
            "instance is not a production building"
        );
        Ok(i)
    }

    /// Moves entries without time left to the finished products.
    pub(super) fn settle_production(&mut self, home: &HomeData, i: usize) {
        let mut mastery = self.mastery(home);
        timers::advance_object(&mut self.objects[i].value, 0, &mut mastery);
    }

    /// False means no space; callers such as instant-complete keep the finished
    /// item in FinishedProductions and still commit the completed timer/cost.
    fn collect_finished(&mut self, home: &mut HomeData, i: usize, slot: usize) -> Result<bool> {
        self.collect_finished_to(home, i, slot, None)
    }

    pub(super) fn collect_finished_to(&mut self, home: &mut HomeData, i: usize, slot: usize, helper: Option<usize>) -> Result<bool> {
        let entry = queue(&mut self.objects[i].value)?["FinishedProductions"]
            .as_array()
            .unwrap()
            .get(slot)
            .cloned()
            .context("no finished product at requested slot")?;
        let id = u32::try_from(
            entry["ID"]
                .as_u64()
                .context("finished product ID missing")?,
        )?;
        let row = definition(id)?;
        let level = home.avatar_stats.get(&1900002).copied().unwrap_or(1);
        ensure!(number(row, "UnlockLevel")? <= level, "product is locked");
        let amount = units(row)?;
        if let Some(helper) = helper {
            add(&mut home.helper_inventory[helper], id, amount)?;
        } else {
            if !storage_room(home, id, amount)? { return Ok(false); }
            add(&mut home.avatar_stats, id, amount)?;
        }
        award_home_xp(home, number(row, "ExpCollect")?)?;
        achievements::count_product(home, id); // ores and bars, one per collection (0x628175)
        queue(&mut self.objects[i].value)?["FinishedProductions"]
            .as_array_mut()
            .unwrap()
            .remove(slot);
        // Every collection path (commands 10, 12 and 13) checks for a drop,
        // but none of them raises the counter (0x6280ff passes 0).
        if self.lake.is_none() {
            self.drop_counter_to(home, "CounterProcessingBuildingCollect", 0, helper.is_some())?;
        }
        Ok(true)
    }

    pub(super) fn start_production(
        &mut self,
        home: &mut HomeData,
        product: i32,
        building: i32,
    ) -> Result<()> {
        self.start_production_for(home, product, building, None)
    }

    pub(super) fn start_production_for(
        &mut self, home: &mut HomeData, product: i32, building: i32, helper: Option<usize>,
    ) -> Result<()> {
        let i = self.building(building, false)?;
        let product = u32::try_from(product)?;
        let row = definition(product)?;
        let level = home.avatar_stats.get(&1900002).copied().unwrap_or(1);
        ensure!(number(row, "UnlockLevel")? <= level, "product is locked");
        let producer = row
            .get("ProcessingBuilding")
            .filter(|s| !s.is_empty())
            .context("product has no processing-building recipe")?;
        let building_data = definition(self.objects[i].value["ID"].as_u64().unwrap() as u32)?;
        ensure!(
            building_data.get("Name") == Some(producer),
            "product belongs to a different processing building"
        );
        self.settle_production(home, i);
        let capacity = production_capacity(&self.objects[i].value, building_data)?;
        let list = queue(&mut self.objects[i].value)?;
        let active = list["Productions"].as_array().unwrap().len();
        let finished = list["FinishedProductions"].as_array().unwrap().len();
        // Native validator 0x70ca70 checks active slots and finished surplus
        // separately, before the executor attempts auto-collection.
        ensure!(active < capacity, "production queue full ({active}/{capacity})");
        let surplus_limit = replay_config()
            .get("MaxSurplusProductionGoods")
            .copied()
            .unwrap_or(50) as usize;
        ensure!(
            finished < surplus_limit,
            "finished production surplus full ({finished}/{surplus_limit})"
        );
        if finished != 0 && helper.is_none() {
            self.collect_finished(home, i, 0)?;
        }
        for (id, amount) in recipe(product)? {
            if id == crate::game::home::DIAMONDS {
                spend_diamonds(&mut home.avatar_stats, amount)?;
            } else {
                helpers::spend_stock(home, id, amount)?;
            }
        }
        let building_id = u32::try_from(self.objects[i].value["ID"].as_u64().unwrap())?;
        let seconds = self.mastery(home).duration(building_id, duration(row)?)?;
        let value = &mut self.objects[i].value;
        let reduced = boosters::start_timer(value, home, "FasterProcessingBuilding", producer, seconds)?;
        let mut entry = json!({"ID":product,"Timer":timers::new(reduced),
            "ProductionTime":seconds,"ReducedProductionTime":reduced});
        if let Some(helper) = helper { entry["HelperType"] = json!(helper); }
        queue(&mut self.objects[i].value)?["Productions"]
            .as_array_mut()
            .unwrap()
            .push(entry);
        self.settle_production(home, i);
        Ok(())
    }

    pub(super) fn collect_production(&mut self, home: &mut HomeData, building: i32) -> Result<()> {
        let i = self.building(building, true)?;
        self.settle_production(home, i);
        ensure!(self.collect_finished(home, i, 0)?, "storage is full");
        Ok(())
    }

    pub(super) fn instant_production(
        &mut self,
        home: &mut HomeData,
        slot: i32,
        building: i32,
    ) -> Result<()> {
        let i = self.building(building, false)?;
        let slot = usize::try_from(slot)?;
        let list = queue(&mut self.objects[i].value)?;
        let entry = list["Productions"]
            .as_array()
            .unwrap()
            .get(slot)
            .context("production slot missing")?;
        let id = u32::try_from(entry["ID"].as_u64().context("product ID missing")?)?;
        let cost = instant_cost(home, id, &entry["Timer"])?;
        spend_diamonds(&mut home.avatar_stats, cost)?;
        let mut mastery = self.mastery(home);
        let value = &mut self.objects[i].value;
        let mut active = std::mem::take(queue(value)?["Productions"].as_array_mut().unwrap());
        let mut entry = active.remove(slot);
        mastery.finish(value, &entry, active.first_mut());
        let list = queue(value)?;
        list["Productions"] = json!(active);
        entry["Timer"] = Value::Null;
        let finished = list["FinishedProductions"].as_array_mut().unwrap();
        finished.push(entry);
        let completed = finished.len() - 1;
        // Command 12 auto-collects the just-completed entry, not an older one.
        self.collect_finished(home, i, completed)?;
        self.settle_production(home, i);
        Ok(())
    }

    pub(super) fn feed_animal(&mut self, home: &mut HomeData, animal: i32) -> Result<()> {
        let i = self.position(animal)?;
        ensure!(
            self.objects[i].instance / 100000 == 13,
            "feed requires an animal"
        );
        ensure!(
            self.objects[i].value.get("Fed").and_then(Value::as_bool) != Some(true),
            "animal is producing or ready"
        );
        let row = definition(self.objects[i].value["ID"].as_u64().unwrap() as u32)?;
        let (feed, _) = crate::game::starter::resolve(row.get("Feed").context("animal feed missing")?)?;
        let (good, _) = crate::game::starter::resolve(row.get("Good").context("animal good missing")?)?;
        helpers::spend_stock(home, feed, 1)?;
        self.objects[i].value["Fed"] = json!(true);
        self.objects[i].value["Timer"] = timers::new(duration(definition(good)?)?);
        Ok(())
    }

    pub(super) fn collect_animal(&mut self, home: &mut HomeData, animal: i32) -> Result<()> {
        self.collect_animal_to(home, animal, false)
    }

    pub(super) fn collect_animal_to(&mut self, home: &mut HomeData, animal: i32, helper: bool) -> Result<()> {
        let i = self.position(animal)?;
        ensure!(
            self.objects[i].instance / 100000 == 13,
            "collect requires an animal"
        );
        ensure!(
            self.objects[i].value["Fed"] == true
                && timers::remaining(&self.objects[i].value["Timer"]) == 0,
            "animal is not ready"
        );
        let row = definition(self.objects[i].value["ID"].as_u64().unwrap() as u32)?;
        let (good, _) = crate::game::starter::resolve(&row["Good"])?;
        let product = definition(good)?;
        ensure!(
            number(product, "UnlockLevel")?
                <= home.avatar_stats.get(&1900002).copied().unwrap_or(1),
            "animal product is locked"
        );
        if helper {
            add(&mut home.helper_inventory[0], good, 1)?;
        } else {
            ensure!(storage_room(home, good, 1)?, "storage is full");
            add(&mut home.avatar_stats, good, 1)?;
        }
        award_home_xp(home, number(product, "ExpCollect")?)?;
        achievements::count_product(home, good);
        achievements::count_timed(home, achievements::Timed::AnimalGoods);
        self.objects[i].value["Fed"] = json!(false);
        self.objects[i].value["Timer"] = Value::Null;
        self.drop_counter_to(home, "CounterAnimalCollect", 1, helper)
    }

    pub(super) fn instant_animal(&mut self, home: &mut HomeData, animal: i32) -> Result<()> {
        let i = self.position(animal)?;
        ensure!(
            self.objects[i].instance / 100000 == 13,
            "instant-complete requires an animal"
        );
        ensure!(
            self.objects[i].value["Fed"] == true
                && timers::remaining(&self.objects[i].value["Timer"]) > 0,
            "animal has no running timer"
        );
        let row = definition(self.objects[i].value["ID"].as_u64().unwrap() as u32)?;
        let (good, _) = crate::game::starter::resolve(&row["Good"])?;
        let cost = instant_cost(home, good, &self.objects[i].value["Timer"])?;
        spend_diamonds(&mut home.avatar_stats, cost)?;
        self.objects[i].value["Timer"] = Value::Null;
        Ok(())
    }
}
