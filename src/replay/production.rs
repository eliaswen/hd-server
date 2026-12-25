//! Recipe and production replay. JSON nesting, entry time fields and queued
//! timer start are deliberately documented hypotheses, not runtime evidence.
use super::*;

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
            ensure!(
                id / 100000 != 77,
                "voucher recipe requirement is not modeled"
            );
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
        self.drop_counter_to(home, "CounterProcessingBuildingCollect", 0, helper.is_some())?;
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
        timers::advance_object(&mut self.objects[i].value, 0);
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
            helpers::spend_stock(home, id, amount)?;
        }
        let seconds = duration(row)?;
        let value = &mut self.objects[i].value;
        let reduced = boosters::start_timer(value, home, "FasterProcessingBuilding", producer, seconds)?;
        let mut entry = json!({"ID":product,"Timer":timers::new(reduced),
            "ProductionTime":seconds,"ReducedProductionTime":reduced});
        if let Some(helper) = helper { entry["HelperType"] = json!(helper); }
        queue(&mut self.objects[i].value)?["Productions"]
            .as_array_mut()
            .unwrap()
            .push(entry);
        timers::advance_object(&mut self.objects[i].value, 0);
        Ok(())
    }
    pub(super) fn collect_production(&mut self, home: &mut HomeData, building: i32) -> Result<()> {
        let i = self.building(building, true)?;
        timers::advance_object(&mut self.objects[i].value, 0);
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
        let list = queue(&mut self.objects[i].value)?;
        let mut entry = list["Productions"].as_array_mut().unwrap().remove(slot);
        entry["Timer"] = Value::Null;
        let finished = list["FinishedProductions"].as_array_mut().unwrap();
        finished.push(entry);
        let completed = finished.len() - 1;
        // Command 12 auto-collects the just-completed entry, not an older one.
        self.collect_finished(home, i, completed)?;
        timers::advance_object(&mut self.objects[i].value, 0);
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
    /// Command 4 repairs a fixed building, including older homes where the
    /// client creates the broken object at its map position after loading.
    pub(super) fn repair_fixed_building(
        &mut self,
        home: &mut HomeData,
        repaired_id: u32,
        instance: i32,
        x: i32,
        y: i32,
        mirrored: bool,
    ) -> Result<()> {
        let (broken_id, feature, label) = match repaired_id {
            6300001 => (6300000, "Mine", "mine"),
            12400001 => (12400000, "Neighborhood", "neighborhood building"),
            _ => anyhow::bail!("unsupported fixed building repair"),
        };
        let class = broken_id / 100000;
        ensure!(feature_enabled(feature, home)?, "{label} locked at current level");
        ensure!(instance / 100000 == class as i32, "repair requires a {label}");
        ensure!(x % 512 == 0 && y % 512 == 0, "repair position is not tile-aligned");
        ensure!(!self.objects.iter().any(|o|
            o.value["ID"] == repaired_id || o.value["TargetData"] == repaired_id
        ), "{label} already repaired or under construction");

        let old = self.objects.iter().position(|o| o.instance == instance as u32);
        let (expected_x, expected_y) = if let Some(i) = old {
            let object = &self.objects[i].value;
            ensure!(object["ID"] == broken_id, "repair target is not the broken {label}");
            (object["X"].as_i64().unwrap_or(0), object["Y"].as_i64().unwrap_or(0))
        } else {
            ensure!(instance == broken_id as i32 && !self.objects.iter().any(|o| o.value["ID"] == broken_id),
                "broken {label} instance missing");
            let (x, y) = crate::game::special_objects::position(broken_id)
                .context("fixed building position missing")?;
            (i64::from(x), i64::from(y))
        };
        ensure!((i64::from(x / 512), i64::from(y / 512)) == (expected_x, expected_y),
            "{label} repair must use the existing building position");

        let broken = definition(broken_id)?;
        let repaired = definition(repaired_id)?;
        let site = construction_site(repaired)?;
        let seconds = duration(repaired)?;
        spend(&mut home.avatar_stats, number(broken, "RepairPrice")?)?;
        if let Some(i) = old {
            self.objects.remove(i);
        } else {
            // The first instance already exists on the client. A later
            // claim must allocate the next serial in this loaded session.
            self.next.entry(class).and_modify(|next| *next = (*next).max(1)).or_insert(1);
        }
        let mut object = json!({
            "ID": site, "TargetData": repaired_id,
            "X": expected_x, "Y": expected_y,
            "ConstructionTimer": timers::new(seconds),
        });
        if mirrored {
            object["Mirrored"] = json!(true);
        }
        self.create(object)?;
        Ok(())
    }

    /// Command 64 rolls the mine's private RNG once for diamonds and once per
    /// ore. The first reward uses a one-second timer; all later rewards queue
    /// behind it with zero duration.
    pub(super) fn start_mining(&mut self, home: &mut HomeData, tool: i32) -> Result<()> {
        let tool = u32::try_from(tool)?;
        ensure!(tool / 100000 == 22, "mine requires a tool");
        let tool_row = definition(tool)?;
        ensure!(feature_enabled("Mine", home)?, "mine locked at current level");
        let i = self.objects.iter().position(|o| o.instance / 100000 == 63)
            .context("mine not repaired")?;
        let mine = &mut self.objects[i].value;
        let row = definition(u32::try_from(mine["ID"].as_u64().context("mine ID missing")?)?)?;
        ensure!(number(row, "RepairPrice")? == 0, "mine not repaired");
        let seed = mine["RandomSeed"].as_i64().unwrap_or(0) as i32;
        let mut rng = rng::LogicRandom::new(seed);
        let list = queue(mine)?;
        ensure!(list["FinishedProductions"].as_array().unwrap().len()
            < replay_config()["MaxSurplusProductionGoods"] as usize, "finished mine surplus full");
        remove(&mut home.avatar_stats, tool, 1)?;

        let rows = &tables()["mines"];
        let tool_data = std::iter::once(row).chain(extended::continuation_rows(rows, row)?)
            .find(|r| r.get("Tool") == tool_row.get("Name"));
        let (base, chance) = match tool_data {
            Some(r) => (number(r, "NumOres")?, number(r, "DiamondChance")?),
            None => (0, 0),
        };
        let level = home.avatar_stats.get(&1900002).copied().unwrap_or(1);
        let mut pool = Vec::new();
        let mut weight = 0i32;
        for (index, ore) in named_data_rows(&tables()["mine_goods"]).enumerate() {
            if number(ore, "UnlockLevel")? <= level {
                weight = weight.checked_add(i32::try_from(number(ore, "Probability")?)?)
                    .context("mine ore pool weight overflow")?;
                pool.push((6400000 + index as u32, weight));
            }
        }
        ensure!(base == 0 || weight > 0, "mine has no unlocked ore rewards");
        let mut rewards = Vec::new();
        if rng.draw(100) < i32::try_from(chance)? {
            rewards.push(1900015);
        }
        let extra = boosters::bonus(1, boosters::percentage(home, "MiningMoreOres", None)?);
        for _ in 0..base.saturating_add(extra) {
            let roll = rng.draw(weight);
            let &(ore, _) = pool.iter().find(|(_, cumulative)| roll < *cumulative)
                .context("mine ore roll out of range")?;
            rewards.push(ore);
        }
        let active = list["Productions"].as_array_mut().unwrap();
        for (index, id) in rewards.into_iter().enumerate() {
            active.push(json!({"ID": id, "Timer": timers::new(u32::from(index == 0))}));
        }
        mine["RandomSeed"] = json!(rng.state);
        Ok(())
    }

    pub(super) fn instant_construction(&mut self, home: &mut HomeData, site: i32) -> Result<()> {
        let i = self.position(site)?;
        ensure!(
            self.objects[i].instance / 100000 == 21,
            "speed-up requires construction site"
        );
        if timers::remaining(&self.objects[i].value["ConstructionTimer"]) == 0 {
            return Ok(());
        }
        let target = u32::try_from(
            self.objects[i].value["TargetData"]
                .as_u64()
                .context("construction has no target")?,
        )?;
        // Static trace: construction uses the shared instant-complete formula
        // with the target building's first CSV row, including the free-level rule.
        let cost = instant_cost(home, target, &self.objects[i].value["ConstructionTimer"])?;
        spend_diamonds(&mut home.avatar_stats, cost)?;
        self.objects[i].value["ConstructionTimer"] = Value::Null;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{messages::OwnHomeData, Message};
    fn farm(level: u32) -> HomeData {
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.extend([
            (1900002, level),
            (1900001, 10),
            (1900015, 0),
            (400001, 20),
            (400002, 10),
        ]);
        let objects = home.c["Objects"].as_array_mut().unwrap();
        for o in objects.iter_mut() {
            if o["ID"] == 2100003 {
                o["ID"] = json!(1100000);
                o.as_object_mut().unwrap().remove("TargetData");
            }
        }
        objects.extend([
            json!({"ID":1300000,"X":14,"Y":22,"AnimalHabitatIndex":0,"Fed":false}),
            json!({"ID":600000,"X":25,"Y":25}),
            json!({"ID":600001,"X":28,"Y":25}),
        ]);
        home
    }
    fn apply(
        state: &mut Replay,
        home: &mut HomeData,
        tick: u32,
        commands: &[Vec<u32>],
    ) -> Vec<String> {
        let bytes = crate::replay::tests::turn(tick, commands);
        let turn = EndClientTurn::parse(&bytes).unwrap();
        assert_eq!(turn.decoded.len(), commands.len());
        state.apply(home, &turn, &bytes)
    }
    fn object(home: &HomeData, id: u32) -> &Value {
        home.c["Objects"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["ID"] == id)
            .unwrap()
    }
    #[test]
    fn neighborhood_repair_charges_once_and_survives_reconnect() {
        use crate::game::home::{CASH, DIAMONDS, FREE_CASH};
        let mut home = farm(10);
        home.avatar_stats.extend([(CASH, 199), (FREE_CASH, 0), (DIAMONDS, 30), (1900003, 0)]);
        let mut state = Replay::with_visitor_policy(&home, true).unwrap();
        let repair = |tick| vec![4, 12400001, 12400000, 4608, 18944, 0, tick];
        assert!(!apply(&mut state, &mut home, 1, &[repair(1)]).is_empty());
        assert_eq!(home.avatar_stats[&CASH], 199);
        home.avatar_stats.insert(FREE_CASH, 401);
        let notes = apply(&mut state, &mut home, 2, &[repair(2)]);
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(home.avatar_stats[&CASH], 0);
        assert_eq!(home.avatar_stats[&FREE_CASH], 400);
        let site = object(&home, 2100001);
        assert_eq!(site["TargetData"], 12400001);
        assert_eq!(site["ConstructionTimer"]["StartSeconds"], 7200);
        assert_eq!(home.avatar_stats[&1900003], 0);
        assert!(!apply(&mut state, &mut home, 3, &[repair(3)]).is_empty());
        assert!(!apply(&mut state, &mut home, 4, &[vec![17, 2100000, 4]]).is_empty());
        let mut state = Replay::with_visitor_policy(&home, true).unwrap();
        let notes = apply(&mut state, &mut home, 5, &[vec![16, 2100000, 5]]);
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(home.avatar_stats[&DIAMONDS], 11);
        assert_eq!(home.avatar_stats[&1900003], 0);
        let notes = apply(&mut state, &mut home, 6, &[vec![17, 2100000, 6]]);
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(object(&home, 12400001)["X"], 9);
        assert_eq!(object(&home, 12400001)["Y"], 37);
        assert_eq!(home.avatar_stats[&1900003], 8);
        assert!(!apply(&mut state, &mut home, 7, &[repair(7)]).is_empty());
        assert_eq!(home.avatar_stats[&FREE_CASH], 400);
        let message = home.message();
        assert_eq!(OwnHomeData::from_bytes(&message.to_bytes()).unwrap(), message);
    }

    #[test]
    fn mine_repair_charges_once_and_claims_xp_without_building_count() {
        use crate::game::home::{CASH, DIAMONDS, FREE_CASH};
        for saved_broken_mine in [false, true] {
            let mut home = farm(23);
            let start_clock = 1455532212;
            home.clock = start_clock;
            home.avatar_stats.extend([(CASH, 21000), (FREE_CASH, 0), (DIAMONDS, 71), (1900003, 0), (1900029, 3)]);
            if saved_broken_mine {
                home.c["Objects"].as_array_mut().unwrap().push(json!({"ID":6300000,"X":18,"Y":-3}));
            }
            let mut state = Replay::with_visitor_policy(&home, true).unwrap();
            let repair = |tick| vec![4, 6300001, 6300000, 18 * 512, (-3i32 * 512) as u32, 0, tick];
            assert!(!apply(&mut state, &mut home, 1, &[repair(1)]).is_empty());
            home.avatar_stats.insert(1900002, 24);
            home.avatar_stats.insert(CASH, 20999);
            assert!(!apply(&mut state, &mut home, 2, &[repair(2)]).is_empty());
            home.avatar_stats.insert(CASH, 21000);
            let notes = apply(&mut state, &mut home, 3, &[repair(3)]);
            assert!(notes.is_empty(), "{notes:?}");
            assert_eq!(home.avatar_stats[&CASH], 0);
            let site = object(&home, 2100006);
            assert_eq!(site["TargetData"], 6300001);
            assert_eq!((site["X"].as_i64(), site["Y"].as_i64()), (Some(18), Some(-3)));
            assert_eq!(site["ConstructionTimer"], timers::new(2160 * 60));
            assert!(!apply(&mut state, &mut home, 4, &[repair(4)]).is_empty());
            assert!(!apply(&mut state, &mut home, 5, &[vec![17, 2100000, 5]]).is_empty());
            let notes = apply(&mut state, &mut home, 6, &[vec![16, 2100000, 6], vec![17, 2100000, 6]]);
            assert!(notes.is_empty(), "{notes:?}");
            assert_eq!(home.avatar_stats[&DIAMONDS], 0);
            assert_eq!(home.avatar_stats[&1900003], 28);
            assert_eq!(home.avatar_stats[&1900029], 3);
            assert_eq!(object(&home, 6300001)["RandomSeed"], start_clock);
            assert!(state.position(6300001).is_ok());
            assert!(!apply(&mut state, &mut home, 7, &[repair(7)]).is_empty());
        }
    }

    fn mining_home(level: u32, seed: i32) -> HomeData {
        let mut home = farm(level);
        home.clock = 1455532212;
        home.avatar_stats.insert(1900003, 0);
        home.c["Objects"].as_array_mut().unwrap().push(json!({
            "ID":6300001,"X":18,"Y":-3,"RandomSeed":seed,"ProductionList":{}
        }));
        home
    }

    #[test]
    fn mine_rolls_follow_table_order_unlocks_and_private_seed() {
        for (level, tool, seed, expected_seed, rewards) in [
            (24, 2200000, 1455532212, 340684589, vec![6400000, 6400002]),
            (24, 2200001, 1455532212, -321889032, vec![6400000, 6400002, 6400000]),
            (33, 2200004, 1455532212, 245712063, vec![6400003, 6400002, 6400000, 6400003]),
            (34, 2200005, 1455532212, 1617134438, vec![6400000, 6400004, 6400000, 6400001, 6400004]),
            (24, 2200000, 30, 352567675, vec![1900015, 6400002, 6400000]),
            (24, 2200000, 0, 340684589, vec![6400000, 6400002]),
        ] {
            let mut home = mining_home(level, seed);
            home.avatar_stats.insert(tool, 1);
            let mut state = Replay::with_visitor_policy(&home, true).unwrap();
            let world_rng = state.worlds[0].rng.state;
            let notes = apply(&mut state, &mut home, 0, &[vec![64, tool, 0]]);
            assert!(notes.is_empty(), "{notes:?}");
            assert_eq!(state.worlds[0].rng.state, world_rng);
            assert_eq!(home.avatar_stats[&tool], 0);
            let mine = object(&home, 6300001);
            assert_eq!(mine["RandomSeed"], expected_seed);
            let entries = mine["ProductionList"]["Productions"].as_array().unwrap();
            assert_eq!(entries.iter().map(|e| e["ID"].as_u64().unwrap() as u32).collect::<Vec<_>>(), rewards);
            for (index, entry) in entries.iter().enumerate() {
                assert_eq!(timers::remaining(&entry["Timer"]), if index == 0 { 15 } else { 0 });
            }
        }
    }

    #[test]
    fn mine_collection_and_next_roll_survive_reconnect() {
        let mut home = mining_home(24, 1455532212);
        home.avatar_stats.insert(2200000, 2);
        let mut state = Replay::with_visitor_policy(&home, true).unwrap();
        assert!(apply(&mut state, &mut home, 0, &[vec![64, 2200000, 0]]).is_empty());
        assert!(!apply(&mut state, &mut home, 1, &[vec![13, 6300000, 1]]).is_empty());
        home.timer_saved_at_ms = Some(1000);
        let mut home = elapsed_home(serde_json::from_slice(&serde_json::to_vec(&home).unwrap()).unwrap(), 2000);
        let mut state = Replay::with_visitor_policy(&home, true).unwrap();
        let notes = apply(&mut state, &mut home, 0, &[vec![13, 6300000, 0], vec![13, 6300000, 0], vec![64, 2200000, 0]]);
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(home.avatar_stats[&6400000], 1);
        assert_eq!(home.avatar_stats[&6400002], 1);
        assert_eq!(home.avatar_stats[&1900003], 12);
        assert_eq!(home.c["MineProducts"], json!([1,0,1]));
        assert_eq!(object(&home, 6300001)["RandomSeed"], 1617134438);
        assert_eq!(object(&home, 6300001)["ProductionList"]["Productions"][0]["ID"], 6400001);
    }

    #[test]
    fn mine_diamond_collects_with_full_barn_and_ore_waits_for_space() {
        let mut home = mining_home(24, 30);
        home.avatar_stats.extend([(2200000, 1), (1600000, 50)]);
        let mut state = Replay::with_visitor_policy(&home, true).unwrap();
        let notes = apply(&mut state, &mut home, 30, &[vec![64, 2200000, 0], vec![13, 6300000, 30]]);
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(home.avatar_stats[&1900001], 11);
        assert_eq!(home.avatar_stats[&1900003], 0);
        assert!(home.c["MineProducts"].is_null());
        assert!(!apply(&mut state, &mut home, 31, &[vec![13, 6300000, 31]]).is_empty());
        assert_eq!(object(&home, 6300001)["ProductionList"]["FinishedProductions"][0]["ID"], 6400002);
        home.avatar_stats.insert(1600000, 49);
        assert!(apply(&mut state, &mut home, 32, &[vec![13, 6300000, 32]]).is_empty());
        assert_eq!(home.avatar_stats[&6400002], 1);
        assert_eq!(home.avatar_stats[&1900003], 7);
        assert_eq!(home.c["MineProducts"], json!([0,0,1]));
    }

    #[test]
    fn mine_rejects_broken_or_missing_mine_and_consumes_zero_yield_tool() {
        for broken in [false, true] {
            let mut home = farm(24);
            if broken {
                home.c["Objects"].as_array_mut().unwrap().push(json!({"ID":6300000,"X":18,"Y":-3}));
            }
            home.avatar_stats.insert(2200000, 1);
            let mut state = Replay::with_visitor_policy(&home, true).unwrap();
            assert!(!apply(&mut state, &mut home, 0, &[vec![64, 2200000, 0]]).is_empty());
            assert_eq!(home.avatar_stats[&2200000], 1);
        }
        let mut home = mining_home(24, 1455532212);
        home.avatar_stats.insert(2200002, 1);
        let mut state = Replay::with_visitor_policy(&home, true).unwrap();
        assert!(!apply(&mut state, &mut home, 0, &[vec![64, 2200999, 0]]).is_empty());
        assert!(apply(&mut state, &mut home, 1, &[vec![64, 2200002, 1]]).is_empty());
        assert_eq!(home.avatar_stats[&2200002], 0);
        let mut rng = rng::LogicRandom::new(1455532212);
        rng.draw(100);
        let mine = object(&home, 6300001);
        assert_eq!(mine["RandomSeed"], rng.state);
        assert_eq!(mine["ProductionList"]["Productions"], json!([]));
    }

    #[test]
    fn mine_surplus_and_tool_checks_precede_the_roll() {
        let mut home = mining_home(24, 30);
        home.avatar_stats.insert(2200000, 2);
        let limit = replay_config()["MaxSurplusProductionGoods"] as usize;
        let mut state = Replay::with_visitor_policy(&home, true).unwrap();
        let index = state.position(6300000).unwrap();
        state.objects[index].value["ProductionList"] = json!({
            "Productions":[], "FinishedProductions": vec![json!({"ID":6400000,"Timer":null}); limit]
        });
        state.save_objects(&mut home);
        let before = object(&home, 6300001).clone();
        assert!(!apply(&mut state, &mut home, 0, &[vec![64, 2200000, 0]]).is_empty());
        assert_eq!(object(&home, 6300001), &before);
        assert_eq!(home.avatar_stats[&2200000], 2);
        state.objects[index].value["ProductionList"]["FinishedProductions"].as_array_mut().unwrap().pop();
        home.avatar_stats.insert(1900002, 23);
        assert!(!apply(&mut state, &mut home, 1, &[vec![64, 2200000, 1]]).is_empty());
        home.avatar_stats.insert(1900002, 24);
        assert!(!apply(&mut state, &mut home, 2, &[vec![64, 2200001, 2]]).is_empty());
        assert_eq!(object(&home, 6300001)["RandomSeed"], 30);
        assert_eq!(home.avatar_stats[&2200000], 2);
        assert!(apply(&mut state, &mut home, 3, &[vec![64, 2200000, 3]]).is_empty());
        assert!(apply(&mut state, &mut home, 33, &[]).is_empty());
        let mine = object(&home, 6300001);
        assert_eq!(mine["ProductionList"]["FinishedProductions"].as_array().unwrap().len(), limit + 2);
        assert_eq!(mine["RandomSeed"], 352567675);
        assert!(!apply(&mut state, &mut home, 34, &[vec![64, 2200000, 34]]).is_empty());
        assert_eq!(home.avatar_stats[&2200000], 1);
    }

    #[test]
    fn storage_capacity_uses_avatar_ranks_and_exact_item_categories() {
        let mut home = HomeData::default();
        home.avatar_stats.clear();
        // Contradictory building ranks must have no effect on avatar capacity.
        home.c["Objects"] = json!([{"ID":1800000,"Rank":10},{"ID":1400000,"Rank":99}]);
        home.avatar_stats.extend([
            (400001, 30), (6100000, 19), // Both silo categories.
            (1600000, 20), (3800000, 28), (20200000, 1), // Barn goods, tools, flowers.
            (300164, 100), (5900000, 100), (1900000, 100), // Decoration, achievement, coins.
        ]);
        home.helper_inventory[0].insert(1600000, 100);
        home.helper_inventory[1].insert(2300000, 100);
        assert!(storage_room(&home, 400001, 1).unwrap());
        assert!(!storage_room(&home, 6100000, 2).unwrap());
        assert!(storage_room(&home, 1600000, 1).unwrap());
        assert!(!storage_room(&home, 2200000, 2).unwrap());
        assert!(storage_room(&home, 300164, 100).unwrap());

        // Avatar ranks are authoritative even without any storage objects.
        home.c["Objects"] = json!([]);
        home.avatar_stats.insert(1900006, 2);
        home.avatar_stats.insert(1900007, 3);
        assert!(storage_room(&home, 6100000, 26).unwrap());
        assert!(!storage_room(&home, 400001, 27).unwrap());
        assert!(storage_room(&home, 1600000, 51).unwrap());
        assert!(!storage_room(&home, 20200000, 52).unwrap());

        home.avatar_stats.insert(1900006, 0);
        home.avatar_stats.insert(1900007, u32::MAX);
        assert!(storage_room(&home, 400001, 1).unwrap());
        assert!(!storage_room(&home, 400001, 2).unwrap());
        assert!(storage_room(&home, 1600000, 14951).unwrap());
        assert!(!storage_room(&home, 1600000, 14952).unwrap());
    }

    #[test]
    fn production_queue_limit_follows_purchase_and_survives_reload() {
        let mut home = farm(3);
        let mut state = Replay::new(&home).unwrap();
        let bread = vec![10, 2400000, 600000, 0];
        let notes = apply(&mut state, &mut home, 0, &[bread.clone(), bread.clone(), bread]);
        assert_eq!(notes.len(), 1);
        assert!(notes[0].contains("production queue full (2/2)"), "{notes:?}");
        assert_eq!(home.avatar_stats[&400001], 14);
        assert_eq!(object(&home, 600000)["ProductionList"]["Productions"].as_array().unwrap().len(), 2);

        // A successful slot purchase immediately permits one more entry.
        assert!(apply(&mut state, &mut home, 1, &[vec![11, 600000, 0, 1], vec![10, 2400000, 600000, 1]]).is_empty());
        assert_eq!(home.avatar_stats[&1900001], 4);
        assert_eq!(home.avatar_stats[&400001], 11);
        assert_eq!(object(&home, 600000)["Rank"], 2);

        let mut state = Replay::new(&home).unwrap();
        let notes = apply(&mut state, &mut home, 0, &[vec![10, 2400000, 600000, 0]]);
        assert_eq!(notes.len(), 1);
        assert!(notes[0].contains("production queue full (3/3)"), "{notes:?}");
        assert_eq!(home.avatar_stats[&400001], 11);
        // When an active entry finishes, its slot becomes available and
        // the next command can auto-collect the finished good.
        assert!(apply(&mut state, &mut home, 9000, &[vec![10, 2400000, 600000, 9000]]).is_empty());
        assert_eq!(home.avatar_stats[&2400000], 1);
        assert_eq!(home.avatar_stats[&400001], 8);
        assert_eq!(object(&home, 600000)["ProductionList"]["Productions"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn finished_production_has_a_separate_surplus_limit() {
        let mut home = farm(3);
        let limit = replay_config()["MaxSurplusProductionGoods"] as usize;
        let mut state = Replay::new(&home).unwrap();
        let i = state.position(600000).unwrap();
        let finished = json!({"ID":2400000,"Timer":null});
        state.objects[i].value["ProductionList"] = json!({
            "Productions": [],
            "FinishedProductions": vec![finished; limit]
        });
        state.save_objects(&mut home);
        let before = home.avatar_stats.clone();
        let notes = apply(&mut state, &mut home, 0, &[vec![10, 2400000, 600000, 0]]);
        assert_eq!(notes.len(), 1);
        assert!(notes[0].contains("finished production surplus full"), "{notes:?}");
        assert_eq!(home.avatar_stats, before);

        // One fewer waiting product allows another queue entry, even with
        // a full barn preventing automatic collection.
        state.objects[i].value["ProductionList"]["FinishedProductions"].as_array_mut().unwrap().pop();
        home.avatar_stats.insert(1600000, 50);
        state.save_objects(&mut home);
        assert!(apply(&mut state, &mut home, 1, &[vec![10, 2400000, 600000, 1]]).is_empty());
        let list = &object(&home, 600000)["ProductionList"];
        assert_eq!(list["Productions"].as_array().unwrap().len(), 1);
        assert_eq!(list["FinishedProductions"].as_array().unwrap().len(), limit - 1);
    }

    #[test]
    fn production_capacity_uses_the_building_table_and_clamps_legacy_ranks() {
        for (id, slots) in [(600000, 2), (600001, 3), (10000000, 2), (10600001, 2)] {
            let base = definition(id).unwrap();
            assert_eq!(production_capacity(&json!({"ID":id}), base).unwrap(), slots);
            assert_eq!(production_capacity(&json!({"ID":id,"Rank":0}), base).unwrap(), slots);
            assert_eq!(production_capacity(&json!({"ID":id,"Rank":2}), base).unwrap(), slots + 1);
            assert_eq!(production_capacity(&json!({"ID":id,"Rank":999}), base).unwrap(), slots + 7);
        }
    }

    #[test]
    fn feed_wait_collect_and_visual_selection() {
        let mut home = farm(3);
        let mut state = Replay::new(&home).unwrap();
        assert!(apply(
            &mut state,
            &mut home,
            0,
            &[vec![9, 1300000, 0], vec![21, 1100000, 1300000, 0]]
        )
        .is_empty());
        assert_eq!(home.avatar_stats[&1600000], 8);
        assert_eq!(object(&home, 1300000)["Fed"], true);
        assert_eq!(timers::remaining(&object(&home, 1300000)["Timer"]), 18181);
        assert!(apply(&mut state, &mut home, 300, &[]).is_empty());
        assert_eq!(timers::remaining(&object(&home, 1300000)["Timer"]), 18030);
        assert!(!apply(&mut state, &mut home, 301, &[vec![14, 1300000, 301]]).is_empty());
        assert!(!home.avatar_stats.contains_key(&1500000));
        assert!(apply(&mut state, &mut home, 36000, &[vec![14, 1300000, 36000]]).is_empty());
        assert_eq!(home.avatar_stats[&1500000], 1);
        assert_eq!(home.avatar_stats[&1900003], 2);
        assert_eq!(object(&home, 1300000)["Fed"], false);
        assert_eq!(object(&home, 1300000)["Timer"], Value::Null);
        let before = home.clone();
        assert!(apply(
            &mut state,
            &mut home,
            36001,
            &[vec![21, 1100000, 1300000, 36001]]
        )
        .is_empty());
        // Timer snapshot clock is metadata, not a gameplay change.
        assert_eq!(home.c, before.c);
        assert_eq!(home.avatar_stats, before.avatar_stats);
    }
    #[test]
    fn instant_animal_is_free_below_three_and_collection_is_separate() {
        for level in [2, 3] {
            let mut home = farm(level);
            let mut state = Replay::new(&home).unwrap();
            assert!(apply(&mut state, &mut home, 0, &[vec![9, 1300000, 0]]).is_empty());
            // Half of the 20-minute egg timer has elapsed: cost 1 at level 3.
            assert!(apply(&mut state, &mut home, 18000, &[vec![15, 1300000, 18000]]).is_empty());
            assert_eq!(home.avatar_stats[&1900001], if level == 2 { 10 } else { 9 });
            assert_eq!(object(&home, 1300000)["Fed"], true);
            assert_eq!(object(&home, 1300000)["Timer"], Value::Null);
            assert!(!home.avatar_stats.contains_key(&1500000));
            assert!(apply(&mut state, &mut home, 18001, &[vec![14, 1300000, 18001]]).is_empty());
            assert_eq!(home.avatar_stats[&1500000], 1);
        }
    }
    #[test]
    fn full_recipe_feed_units_and_auto_collect_before_next_recipe() {
        let mut home = farm(3);
        let mut state = Replay::new(&home).unwrap();
        assert_eq!(recipe(1600000).unwrap(), [(400001, 2), (400002, 1)]);
        assert!(apply(&mut state, &mut home, 0, &[vec![10, 1600000, 600001, 0]]).is_empty());
        assert_eq!(home.avatar_stats[&400001], 18);
        assert_eq!(home.avatar_stats[&400002], 9);
        assert!(apply(&mut state, &mut home, 9000, &[vec![13, 600001, 9000]]).is_empty());
        assert_eq!(home.avatar_stats[&1600000], 12);
        assert_eq!(home.avatar_stats[&1900003], 1);
        assert!(apply(
            &mut state,
            &mut home,
            9001,
            &[vec![10, 2400000, 600000, 9001]]
        )
        .is_empty());
        assert!(apply(
            &mut state,
            &mut home,
            18002,
            &[vec![10, 2400000, 600000, 18002]]
        )
        .is_empty());
        assert_eq!(home.avatar_stats[&2400000], 1);
        assert_eq!(home.avatar_stats[&1900003], 4);
        assert_eq!(home.avatar_stats[&400001], 12);
        assert_eq!(
            object(&home, 600000)["ProductionList"]["Productions"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }
    #[test]
    fn queue_runs_only_head_and_reconnect_preserves_json() {
        let mut home = farm(3);
        let mut state = Replay::new(&home).unwrap();
        assert!(apply(
            &mut state,
            &mut home,
            0,
            &[vec![10, 2400000, 600000, 0], vec![10, 2400000, 600000, 0]]
        )
        .is_empty());
        assert!(apply(&mut state, &mut home, 4500, &[]).is_empty());
        let entries = &object(&home, 600000)["ProductionList"]["Productions"];
        for entry in entries.as_array().unwrap() {
            assert!(entry.get("HelperType").is_none());
            assert!(entry.get("BoosterID").is_none());
        }
        assert_eq!(timers::remaining(&entries[0]["Timer"]), 2273);
        assert_eq!(timers::remaining(&entries[1]["Timer"]), 4545);
        assert!(apply(&mut state, &mut home, 9000, &[]).is_empty());
        assert_eq!(
            object(&home, 600000)["ProductionList"]["FinishedProductions"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            timers::remaining(&object(&home, 600000)["ProductionList"]["Productions"][0]["Timer"]),
            4545
        );
        home.timer_saved_at_ms = Some(1000);
        let saved = serde_json::to_vec(&home).unwrap();
        let loaded: HomeData = serde_json::from_slice(&saved).unwrap();
        let entries = &object(&loaded, 600000)["ProductionList"]["Productions"];
        for entry in entries.as_array().unwrap() {
            assert!(entry.get("HelperType").is_none());
            assert!(entry.get("BoosterID").is_none());
        }
        let elapsed = elapsed_home(loaded.clone(), 301000);
        assert_eq!(serde_json::to_vec(&loaded).unwrap(), saved);
        assert!(object(&elapsed, 600000)["ProductionList"]["Productions"]
            .as_array()
            .unwrap()
            .is_empty());
        assert_eq!(
            object(&elapsed, 600000)["ProductionList"]["FinishedProductions"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(elapsed_home(elapsed.clone(), 301000), elapsed);
        let packet = elapsed.message();
        assert_eq!(OwnHomeData::from_bytes(&packet.to_bytes()).unwrap(), packet);
        let mut state = Replay::new(&elapsed).unwrap();
        let mut elapsed = elapsed;
        assert!(apply(&mut state, &mut elapsed, 0, &[vec![13, 600000, 0]]).is_empty());
        assert_eq!(elapsed.avatar_stats[&2400000], 1);
    }
    #[test]
    fn instant_slot_collects_selected_entry_and_keeps_full_storage_reward() {
        for level in [2, 3] {
            let mut home = farm(level);
            let mut state = Replay::new(&home).unwrap();
            assert!(apply(
                &mut state,
                &mut home,
                0,
                &[vec![10, 2400000, 600000, 0], vec![10, 2400000, 600000, 0]]
            )
            .is_empty());
            let i = state.position(600000).unwrap();
            queue(&mut state.objects[i].value).unwrap()["FinishedProductions"]
                .as_array_mut()
                .unwrap()
                .push(json!({"ID":2400000,"Timer":null,"marker":"old"}));
            state.save_objects(&mut home);
            assert!(apply(&mut state, &mut home, 1, &[vec![12, 1, 600000, 1]]).is_empty());
            assert_eq!(home.avatar_stats[&1900001], if level == 2 { 10 } else { 9 });
            assert_eq!(home.avatar_stats[&2400000], 1);
            assert_eq!(home.avatar_stats[&1900003], 3); // One auto-collected Bread.
            assert_eq!(
                object(&home, 600000)["ProductionList"]["FinishedProductions"][0]["marker"],
                "old"
            );
            assert_eq!(
                object(&home, 600000)["ProductionList"]["Productions"]
                    .as_array()
                    .unwrap()
                    .len(),
                1
            );
        }
        let mut home = farm(3);
        home.avatar_stats.insert(1600000, 50);
        let mut state = Replay::new(&home).unwrap();
        assert!(apply(
            &mut state,
            &mut home,
            0,
            &[vec![10, 2400000, 600000, 0], vec![12, 0, 600000, 0]]
        )
        .is_empty());
        assert_eq!(home.avatar_stats[&1900001], 9);
        assert!(!home.avatar_stats.contains_key(&2400000));
        assert_eq!(
            object(&home, 600000)["ProductionList"]["FinishedProductions"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        home.avatar_stats.insert(1600000, 49);
        assert!(apply(&mut state, &mut home, 1, &[vec![13, 600000, 1]]).is_empty());
        assert_eq!(home.avatar_stats[&2400000], 1);
    }
    fn construction_home(name: &str, level: u32, seconds: u32) -> HomeData {
        let mut home = crate::game::starter::new_home().unwrap();
        let (target, _) = crate::game::starter::resolve(name).unwrap();
        let row = definition(target).unwrap();
        home.avatar_stats.insert(1900002, level);
        home.avatar_stats.insert(1900001, 100);
        home.c["Objects"] = json!([{
            "ID": construction_site(row).unwrap(), "TargetData": target,
            "ConstructionTimer": timers::new(seconds), "X": 12, "Y": 21
        }]);
        home
    }
    #[test]
    fn construction_charges_target_row_cost_then_claims_once() {
        for (name, cost) in [
            ("Bakery", 1),
            ("Hammermill", 1),
            ("Dairy", 16),
            ("Sugar_Mill", 25),
            ("Popcorn_Pot", 29),
            ("Pie_Oven", 35),
            ("Loom", 47),
            ("Cake_Oven", 47),
            ("ChickenHabitat", 1),
        ] {
            let (target, _) = crate::game::starter::resolve(name).unwrap();
            let row = definition(target).unwrap();
            let mut home = construction_home(name, 3, duration(row).unwrap().max(1));
            // Legacy overrides must not replace the target row's price.
            home.construction_speed_up_costs.insert(target, 99);
            let mut state = Replay::new(&home).unwrap();
            assert!(apply(&mut state, &mut home, 0, &[vec![16, 2100000, 0]])
                .is_empty(), "{name}");
            assert_eq!(home.avatar_stats[&1900001], 100 - cost, "{name}");
            // Reopening the saved home must retain both the debit and completion.
            let saved = serde_json::to_vec(&home).unwrap();
            let mut home: HomeData = serde_json::from_slice(&saved).unwrap();
            let mut state = Replay::new(&home).unwrap();
            assert!(apply(&mut state, &mut home, 0, &[vec![16, 2100000, 0]])
                .is_empty(), "{name}");
            assert_eq!(home.avatar_stats[&1900001], 100 - cost, "{name}");
            // Claim may award level-up diamonds; check the acceleration debit first.
            assert!(apply(&mut state, &mut home, 0, &[vec![17, 2100000, 0]])
                .is_empty(), "{name}");
            assert!(
                home.c["Objects"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|o| o["ID"] == target),
                "{name}"
            );
        }
    }
    #[test]
    fn construction_proportional_cost_truncates_seconds_and_rounds_price_up() {
        // Dairy: 16 diamonds / 7200 seconds. 6750 whole seconds costs 15;
        // 6751 costs 16. Fractional seconds are discarded.
        for (ticks, cost) in [(102288, 16), (102287, 15), (1, 1)] {
            let mut home = construction_home("Dairy", 3, 7200);
            home.c["Objects"][0]["ConstructionTimer"]["TicksLeft"] = json!(ticks);
            let mut state = Replay::new(&home).unwrap();
            assert!(apply(&mut state, &mut home, 0, &[vec![16, 2100000, 0]]).is_empty());
            assert_eq!(home.avatar_stats[&1900001], 100 - cost);
            assert!(home.c["Objects"][0]["ConstructionTimer"].is_null());
        }
    }
    #[test]
    fn construction_free_below_level_three_and_after_expiry() {
        for (level, seconds) in [(1, 7200), (2, 7200), (3, 0)] {
            let mut home = construction_home("Dairy", level, seconds);
            home.avatar_stats.insert(1900001, 0);
            let mut state = Replay::new(&home).unwrap();
            assert!(apply(&mut state, &mut home, 0, &[vec![16, 2100000, 0]]).is_empty());
            assert_eq!(home.avatar_stats[&1900001], 0);
            assert!(home.c["Objects"][0]["ConstructionTimer"].is_null());
        }
    }
    #[test]
    fn construction_insufficient_diamonds_preserves_site_and_balance() {
        let mut home = construction_home("Dairy", 3, 7200);
        home.avatar_stats.insert(1900001, 15);
        let before = home.c["Objects"].clone();
        let mut state = Replay::new(&home).unwrap();
        let notes = apply(&mut state, &mut home, 0, &[vec![16, 2100000, 0]]);
        assert!(
            notes.iter().any(|n| n.contains("insufficient diamonds")),
            "{notes:?}"
        );
        assert_eq!(home.avatar_stats[&1900001], 15);
        assert_eq!(home.c["Objects"], before);
    }
    #[test]
    fn failed_recipe_rolls_back_ingredients_and_never_stops_following_commands() {
        let mut home = farm(3);
        home.avatar_stats.insert(400002, 0);
        let mut state = Replay::new(&home).unwrap();
        let notes = apply(
            &mut state,
            &mut home,
            0,
            &[
                vec![10, 1600000, 600001, 0],
                vec![21, 1100000, 1300000, 0],
                vec![2, 400000, 0],
            ],
        );
        assert_eq!(notes.len(), 1);
        assert_eq!(home.avatar_stats[&400001], 22);
        assert!(object(&home, 600001).get("ProductionList").is_none());
        assert!(apply(&mut state, &mut home, 1, &[vec![9, 1300000, 1]]).is_empty());
        assert_eq!(object(&home, 1300000)["Fed"], true);
    }
    #[test]
    fn timer_aging_on_reconnect_and_insufficient_diamonds() {
        let mut home = farm(3);
        let mut state = Replay::new(&home).unwrap();
        assert!(apply(&mut state, &mut home, 0, &[vec![9, 1300000, 0]]).is_empty());
        home.timer_saved_at_ms = Some(1000);
        let elapsed = elapsed_home(home.clone(), 601000);
        assert_eq!(timers::remaining(&object(&elapsed, 1300000)["Timer"]), 9091);
        let mut state = Replay::new(&elapsed).unwrap();
        let mut elapsed = elapsed;
        elapsed.avatar_stats.insert(1900001, 0);
        elapsed.avatar_stats.insert(1900015, 0);
        let notes = apply(
            &mut state,
            &mut elapsed,
            0,
            &[vec![15, 1300000, 0], vec![2, 400000, 0]],
        );
        assert_eq!(notes.len(), 1);
        assert!(timers::remaining(&object(&elapsed, 1300000)["Timer"]) > 0);
        assert_eq!(elapsed.avatar_stats[&400001], 22);
    }
}
