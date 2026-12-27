use super::*;

fn roll_net(row: &'static Row, rng: &mut rng::LogicRandom, unlocked: impl Fn(&str, u32) -> bool) -> Result<Vec<u32>> {
    let rows = tables().get("nets").context("net definitions missing")?;
    let mut all = BTreeMap::new();
    for row in std::iter::once(row).chain(continuation_rows(rows, row)?) {
        if let Some(name) = row.get("DropType").filter(|s| !s.is_empty()) {
            let item = crate::game::starter::resolve(name)?.0;
            let weight = i32::try_from(number(row, "DropTypeProbability")?)?;
            let limit = number(row, "DropTypeMax")?;
            all.insert(name.as_str(), (item, weight, if limit == 0 { 1000 } else { limit }));
        }
    }
    let mut pool: BTreeMap<_, _> = all.iter().filter(|(name, (id, _, _))| unlocked(name, *id))
        .map(|(&name, &entry)| (name, entry)).collect();
    if pool.is_empty() { pool = all; }
    let min = number(row, "DropCountMin")?;
    let max = number(row, "DropCountMax")?;
    let width = max.checked_sub(min).and_then(|value| value.checked_add(1)).context("invalid net drop range")?;
    let count = min + rng.draw(i32::try_from(width)?) as u32;
    let mut drops = Vec::new();
    for _ in 0..count {
        if pool.is_empty() { break; }
        let total = pool.values().try_fold(0i32, |sum, &(_, weight, _)| sum.checked_add(weight))
            .context("net drop weight overflow")?;
        let mut ticket = rng.draw(total).abs();
        let (name, (item, _, limit)) = pool.iter_mut().find(|(_, (_, weight, _))| {
            ticket -= *weight;
            ticket < 0
        }).context("net has no weighted drops")?;
        drops.push(*item);
        *limit -= 1;
        if *limit == 0 {
            let name = *name;
            pool.remove(name);
        }
    }
    Ok(drops)
}

#[derive(Clone, Copy)]
struct Habitat {
    class: u32,
    building: u32,
    capacity_table: &'static str,
    name: &'static str,
    rank: &'static str,
    max_stat: u32,
    harvest_stat: u32,
}

impl Habitat {
    fn for_class(class: u32) -> Option<Self> {
        Some(match class {
            107 | 108 => Self { class: 108, building: 10700001, capacity_table: "lobster_pool", name: "LobsterPool",
                rank: "LobsterPoolRank", max_stat: 1900098, harvest_stat: 1900097 },
            154 | 155 => Self { class: 155, building: 15400001, capacity_table: "duck_salon", name: "DuckSalon",
                rank: "DuckSalonRank", max_stat: 1900142, harvest_stat: 1900141 },
            _ => return None,
        })
    }

    fn rank(self, home: &HomeData) -> Result<usize> {
        Ok(home.avatar_stats.get(&extended::stat(self.rank)?).copied().unwrap_or(0).max(1) as usize)
    }

    fn row(self, rank: usize) -> Result<&'static Row> {
        ensure!(rank > 0, "invalid building rank");
        let base = definition(self.building)?;
        let rows = tables().get(self.capacity_table).context("lake building definitions missing")?;
        std::iter::once(base).chain(continuation_rows(rows, base)?).nth(rank - 1)
            .context("lake building rank out of range")
    }
}

fn busy(building: &Value) -> bool {
    building["UpgradeReady"] == true || building["UpgradeTimer"].is_object()
}

impl Replay {
    pub(super) fn place_net(&mut self, home: &mut HomeData, instance: i32, id: u32) -> Result<()> {
        let i = self.lake_object(instance, 96)?;
        ensure!(self.objects[i].value["State"] == 1, "fishing spot is not ready");
        ensure!(id / 100000 == 105, "invalid net data");
        let row = definition(id)?;
        let feature = match row.get("NetType").map(String::as_str) {
            Some("LobsterBox") => "LobsterFishing",
            Some("FishingNet") => "NetFishing",
            Some("DuckTrap") => "DuckCatching",
            _ => anyhow::bail!("unknown net feature"),
        };
        let level = home.avatar_stats.get(&1900002).copied().unwrap_or(1);
        ensure!(feature_enabled(feature, home)? && level >= number(row, "UnlockLevel")?, "net is locked");
        remove(&mut home.avatar_stats, id, 1)?;
        let spot = &mut self.objects[i].value;
        let state = match spot["Net"].get("RandomSeed") {
            Some(value) => lure::saved_seed(value)?,
            None => anyhow::bail!("fishing spot has no delivered net seed"),
        };
        let mut rng = rng::LogicRandom::new(state);
        let unlocked = home.message().unlocked;
        let drops = roll_net(row, &mut rng, |_, id| {
            let kind = id / 100000;
            let index = (id % 100000) as usize;
            if !crate::game::starter::layout().iter().any(|entry| entry.0 == kind) { return true; }
            unlocked.get(&kind).and_then(|words| words.get(index / 32))
                .is_some_and(|word| word & (1 << (index % 32)) != 0)
        })?;
        spot["Net"] = json!({"Data": id, "Drops": drops, "RandomSeed": rng.state});
        spot["State"] = json!(4);
        spot["CooldownTimer"] = timers::new(minutes(row, "FishingDurationMinutes")?);
        self.fishing_day(home)
    }

    pub(super) fn collect_net(&mut self, home: &mut HomeData, instance: i32) -> Result<()> {
        let i = self.lake_object(instance, 96)?;
        let spot = &self.objects[i].value;
        ensure!(spot["State"] == 5, "net is not ready");
        let net = u32::try_from(spot["Net"]["Data"].as_u64().context("net data missing")?)?;
        ensure!(net / 100000 == 105, "invalid net data");
        let drops: Vec<u32> = serde_json::from_value(spot["Net"]["Drops"].clone()).context("invalid net drops")?;
        for id in drops {
            ensure!(production::storage_room(home, id, 1)?, "storage is full");
            if let Some(habitat) = Habitat::for_class(id / 100000).filter(|habitat| habitat.class == id / 100000) {
                self.place_lake_animal(home, habitat, id)?;
            }
            add(&mut home.avatar_stats, id, 1)?;
        }
        award_home_xp(home, number(definition(net)?, "ExpCollect")?)?;
        self.fishing_day(home)?;
        let spot = &mut self.objects[i].value;
        spot["State"] = json!(1);
        let net = spot["Net"].as_object_mut().unwrap();
        net.remove("Drops");
        net.remove("Data");
        Ok(())
    }

    fn place_lake_animal(&mut self, home: &mut HomeData, habitat: Habitat, id: u32) -> Result<()> {
        let building = &self.objects.iter().find(|object| object.value["ID"] == habitat.building)
            .context("lake animal building is not repaired")?.value;
        ensure!(!busy(building), "lake animal building is being upgraded");
        let capacity = production::storage_capacity(home, habitat.capacity_table, habitat.name, habitat.rank)?;
        let held: u64 = home.avatar_stats.iter().filter(|(id, _)| **id / 100000 == habitat.class)
            .map(|(_, amount)| u64::from(*amount)).sum();
        ensure!(held < u64::from(capacity), "lake animal inventory is full");
        let used: BTreeSet<_> = self.objects.iter().filter(|object| object.instance / 100000 == habitat.class)
            .filter_map(|object| object.value["Slot"].as_u64()).collect();
        let slot = (0..u64::from(capacity)).find(|slot| !used.contains(slot)).context("lake animal building is full")?;
        let mut animal = json!({"ID": id, "X": building["X"], "Y": building["Y"], "State": 1,
            "Slot": slot, "Timer": number(definition(id)?, "JacuzziTimeSec")?});
        if habitat.class == 155 { animal["ARand"] = json!(0); }
        let instance = self.create(animal)?;
        self.lake.as_mut().unwrap().animal_phases.insert(instance, self.clock_tick % 30);
        let maximum = home.avatar_stats.entry(habitat.max_stat).or_default();
        *maximum = (*maximum).max(used.len() as u32 + 1);
        Ok(())
    }

    pub(super) fn lake_animal_command(&mut self, home: &mut HomeData, command: u32, instance: i32) -> Result<()> {
        let class = if command < 159 { 108 } else { 155 };
        let habitat = Habitat::for_class(class).unwrap();
        let i = self.lake_object(instance, class)?;
        let animal = &mut self.objects[i].value;
        let id = object_id(animal)?;
        if matches!(command, 122 | 161) {
            remove(&mut home.avatar_stats, id, 1)?;
            self.objects.remove(i);
            self.lake.as_mut().unwrap().animal_phases.remove(&(instance as u32));
            return Ok(());
        }
        let row = definition(id)?;
        let good = crate::game::starter::resolve(row.get("Good").context("animal good missing")?)?.0;
        let good_row = definition(good)?;
        if matches!(command, 121 | 159) {
            ensure!(animal["State"] == 2, "lake animal is not ready for harvest");
            ensure!(production::storage_room(home, good, 1)?, "barn is full");
            add(&mut home.avatar_stats, good, 1)?;
            award_home_xp(home, number(good_row, "ExpCollect")?)?;
            add(&mut home.avatar_stats, habitat.harvest_stat, 1)?;
            animal["State"] = json!(3);
        } else {
            ensure!(animal["State"] == 1, "lake animal timer is not running");
            let remaining = animal["Timer"].as_u64().context("lake animal timer missing")?;
            speedup(home, number(good_row, "InstantComplete")?, remaining, u64::from(number(row, "JacuzziTimeSec")?))?;
            animal["State"] = json!(2);
            animal.as_object_mut().unwrap().remove("Timer");
        }
        Ok(())
    }

    pub(in crate::replay) fn start_lake_upgrade(&mut self, home: &mut HomeData, i: usize) -> Result<()> {
        let value = &mut self.objects[i].value;
        let id = object_id(value)?;
        let habitat = Habitat::for_class(id / 100000).context("invalid lake upgrade target")?;
        ensure!(id == habitat.building && !busy(value), "lake building cannot be upgraded");
        let rank = habitat.rank(home)?;
        let next = habitat.row(rank + 1)?;
        spend(&mut home.avatar_stats, number(habitat.row(rank)?, "UpgradeCashPrice")?)?;
        home.avatar_stats.insert(extended::stat(habitat.rank)?, (rank + 1) as u32);
        value["Rank"] = json!(rank + 1);
        value["UpgradeTimer"] = timers::new(duration(next)?);
        Ok(())
    }

    fn lake_upgrade_target(&self, instance: i32) -> Result<(usize, Habitat)> {
        let i = self.position(instance)?;
        let id = object_id(&self.objects[i].value)?;
        let habitat = Habitat::for_class(id / 100000).filter(|habitat| habitat.building == id)
            .context("invalid lake upgrade target")?;
        Ok((i, habitat))
    }

    pub(super) fn finish_lake_upgrade(&mut self, home: &mut HomeData, instance: i32) -> Result<()> {
        let (i, habitat) = self.lake_upgrade_target(instance)?;
        let value = &mut self.objects[i].value;
        let left = timers::remaining(&value["UpgradeTimer"]);
        ensure!(left > 0, "lake upgrade timer is not running");
        let row = habitat.row(habitat.rank(home)?)?;
        let total = timers::remaining(&timers::new(duration(row)?));
        speedup(home, number(row, "InstantComplete")?, left, total)?;
        value.as_object_mut().unwrap().remove("UpgradeTimer");
        value["UpgradeReady"] = json!(true);
        Ok(())
    }

    pub(super) fn claim_lake_upgrade(&mut self, home: &mut HomeData, instance: i32, level: usize) -> Result<()> {
        let (i, habitat) = self.lake_upgrade_target(instance)?;
        let value = &mut self.objects[i].value;
        ensure!(value["UpgradeReady"] == true && habitat.rank(home)? == level, "lake upgrade is not ready at this rank");
        award_home_xp(home, number(habitat.row(level)?, "ExpToBuild")?)?;
        value.as_object_mut().unwrap().remove("UpgradeReady");
        Ok(())
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires an external client-oracle vector file in FISHING_VECTORS"]
fn nets_match_client_vectors() {
    let path = std::env::var_os("FISHING_VECTORS").expect("set FISHING_VECTORS");
    let vectors: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let cases = vectors["nets"].as_array().unwrap();
    assert_eq!(cases.len(), 40);
    for case in cases {
        let value = |key| u32::try_from(case[key].as_u64().unwrap()).unwrap();
        let mut rng = rng::LogicRandom::new(value("seedBefore") as i32);
        let unlocked = case["unlocked"].as_array().unwrap();
        let got = roll_net(definition(value("netId")).unwrap(), &mut rng,
            |name, _| unlocked.iter().any(|entry| entry == name)).unwrap();
        assert_eq!(json!(got), case["dropIds"], "{case}");
        assert_eq!(rng.state as u32, value("seedAfter"), "{case}");
    }
}
