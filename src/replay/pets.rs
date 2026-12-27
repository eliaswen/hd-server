//! Own-farm pet purchases, actions and server-issued names.
use super::{extended::int, world_rng::Point, *};

impl Replay {
    pub(super) fn purchase_pet_object(&mut self, home: &mut HomeData, fields: &[Value], id: u32, row: &'static Row, level: u32) -> Result<()> {
        let pet = id / 100000 == 78;
        let limit_column = if pet { "MaxCountColumnName" } else { "MaxHabitatsColumnName" };
        let limit = number(level_row(level)?, row.get(limit_column).context("pet shop limit missing")?)?;
        ensure!(number(row, "UnlockLevel")? <= level && (pet || limit > 0),
            "purchase locked at current level (client error 10)");
        let count = self.objects.iter().filter(|o| o.value["ID"] == id).count();
        if pet {
            let habitat_name = row.get("Habitat").context("pet habitat definition missing")?;
            let family = |o: &Object, column: &str| {
                o.value["ID"].as_u64().and_then(|id| definition(id as u32).ok())
                    .is_some_and(|r| r.get(column) == Some(habitat_name))
            };
            let capacity = self.objects.iter().filter(|o| o.instance / 100000 == 79 && family(o, "Name"))
                .try_fold(0usize, |total, o| {
                    Ok::<_, anyhow::Error>(total + number(definition(o.value["ID"].as_u64().unwrap() as u32)?, "Capacity")? as usize)
                })?;
            ensure!(capacity > 0, "required pet habitat missing (client error 12)");
            let residents = self.objects.iter().filter(|o| o.instance / 100000 == 78 && family(o, "Habitat")).count();
            ensure!(residents < capacity, "pet habitats are full (client error 12)");
        }
        ensure!(count < limit as usize, "pet shop limit reached (client error 12)");
        ensure!(int(fields, 1)? == -1, "replacement placement unsupported");
        let p = Point::new(int(fields, 2)?, int(fields, 3)?);
        if !pet { ensure!(p.x % 512 == 0 && p.y % 512 == 0, "habitat position is not tile-aligned (client error 13)"); }
        let mirrored = fields.get(4).and_then(Value::as_bool).context("placement mirrored flag missing or invalid")?;
        let (mut width, mut height) = if pet { (1, 1) } else { (number(row, "TileWidth")? as i32, number(row, "TileHeight")? as i32) };
        if mirrored { std::mem::swap(&mut width, &mut height); }
        let tile = p.scaled(1, 512);
        ensure!(p.x >= 0 && p.y >= 0 && self.worlds[0].pets.can_place(&self.objects, &self.extra["Bits"]["80"], tile, Point::new(width, height)),
            "pet shop placement blocked (client error 14)");
        let mut value = json!({"ID":id,"X":tile.x,"Y":tile.y});
        if mirrored { value["Mirrored"] = json!(true); }
        if pet {
            let mut prices = BTreeMap::new();
            for line in std::iter::once(row).chain(extended::continuation_rows(&tables()["pets"], row)?) {
                if let Some(name) = line.get("Vouchers").filter(|name| !name.is_empty()) {
                    let (voucher, _) = crate::game::starter::resolve(name)?;
                    *prices.entry(voucher).or_insert(0u32) += number(line, "VoucherCount")?;
                }
            }
            ensure!(prices.iter().all(|(id, count)| home.avatar_stats.get(id).copied().unwrap_or(0) >= *count),
                "insufficient vouchers (client error 15)");
            for (id, count) in prices { remove(&mut home.avatar_stats, id, count)?; }
            value["Habitat"] = json!(-1);
        } else {
            spend(&mut home.avatar_stats, number(row, "Price")?).context("pet habitat price (client error 17)")?;
            value["Bowls"] = json!(vec![false; number(row, "Capacity")? as usize]);
        }
        self.create(value)?;
        Ok(())
    }

    pub(super) fn update_pets(&mut self, command: &TurnCommand) {
        let kind = command.command_type();
        let field = |i| match command {
            TurnCommand::Schema { fields, .. } => int(fields, i).unwrap_or(0),
            _ => 0,
        };
        let target = self.objects.iter().find(|o| o.instance == field(0) as u32);
        let bought = (kind == 4).then(|| self.objects.last()).flatten()
            .filter(|o| o.value["ID"] == field(0) || o.value["TargetData"] == field(0));
        let land = &self.extra["Bits"]["80"];
        for world in &mut self.worlds {
            if let Some(object) = bought {
                match object.instance / 100000 {
                    78 => {
                        world.pets.buy(object, Point::new(field(2), field(3)), &self.objects, land, &mut world.rng);
                        continue;
                    }
                    79 => world.pets.place_habitat(object),
                    _ => {}
                }
            }
            let rebuilds = match kind {
                1 | 23 => 2,
                3 | 17 | 20 | 61 | 90 | 93 => 1,
                4 if bought.is_some_and(|o| matches!(o.instance / 100000, 3 | 4 | 6 | 11 | 21 | 48 | 62 | 79 | 170)) => 1,
                53 if target.and_then(|o| definition(o.value["ID"].as_u64()? as u32).ok())
                    .is_some_and(|r| r.get("TileWidth") != r.get("TileHeight")) => 1,
                _ => 0,
            };
            if matches!(kind, 3 | 53) && let Some(h) = target.filter(|o| o.instance / 100000 == 79) {
                world.pets.update_habitat(h, kind == 53, &mut world.rng);
            }
            if rebuilds > 0 {
                world.pets.remember(&self.objects);
                for _ in 0..rebuilds { world.pets.rebuild(land, &mut world.rng); }
            }
        }
    }

    pub(crate) fn tap_visited_pet(&mut self, instance: u32) {
        for world in &mut self.worlds {
            if let Err(error) = world.pets.tap(instance, false, &mut world.rng) {
                tracing::trace!(%error, instance, "visited pet tap refused");
            }
        }
    }

    pub(super) fn pet_action(&mut self, home: &mut HomeData, kind: u32, instance: u32) -> Result<()> {
        ensure!(self.away_mode == 1, "action requires own farm (client error 1)");
        match kind {
            86 => {
                self.worlds[0].pets.fill(instance)?;
                let habitat = self.objects.iter().find(|o| o.instance == instance).context("pet habitat missing")?;
                let row = definition(habitat.value["ID"].as_u64().unwrap() as u32)?;
                let (feed, _) = crate::game::starter::resolve(&row["Feed"])?;
                remove(&mut home.avatar_stats, feed, number(row, "FeedAmount")?)?;
                for world in self.worlds.iter_mut().skip(1) { let _ = world.pets.fill(instance); }
                extended::bump(home, "PetFeedCount", 1)?;
            }
            87 | 88 => {
                let wake = kind == 87;
                let first = &mut self.worlds[0];
                let reward = first.pets.tap(instance, wake, &mut first.rng)?;
                for world in self.worlds.iter_mut().skip(1) {
                    let _ = world.pets.tap(instance, wake, &mut world.rng);
                }
                if let Some(row) = reward { self.wake_reward(home, row)?; }
            }
            89 => {
                for pet in self.worlds[0].pets.whistle_candidates(instance)? {
                    let mut reward = None;
                    for (i, world) in self.worlds.iter_mut().enumerate() {
                        let row = world.pets.whistle(instance, pet, &mut world.rng);
                        if i == 0 { reward = row; }
                    }
                    if let Some(row) = reward { self.wake_reward(home, row)?; }
                }
            }
            _ => unreachable!(),
        }
        Ok(())
    }

    fn wake_reward(&mut self, home: &mut HomeData, row: &Row) -> Result<()> {
        award_home_xp(home, number(row, "Exp")?)?;
        self.drop_counter(home, "CounterAnimalCollect", number(row, "SpecialDropCounterIncrease")?)
    }

    pub(crate) fn issue_pet_name(&mut self, instance: u32, command: u32, name: String) -> bool {
        if !self.objects.iter().any(|o| o.instance == instance && instance / 100000 == 78) {
            return false;
        }
        if self.pet_names.len() >= 256 { return false; }
        self.pet_names.insert(command, (instance, name));
        true
    }

    pub(super) fn apply_pet_name(&mut self, fields: &[Value]) -> Result<()> {
        let instance = u32::try_from(int(fields, 0)?)?;
        let sequence = u32::try_from(int(fields, 3)?)?;
        let bytes: Vec<u8> = serde_json::from_value(fields.get(1).context("missing pet name")?.clone())?;
        let name = String::from_utf8(bytes)?;
        ensure!(fields.get(2) == Some(&json!(true)), "unsuccessful pet name echo");
        ensure!(self.pet_names.get(&sequence).is_some_and(|(id, issued)| *id == instance && *issued == name),
            "pet name was not issued by this session");
        let i = self.position(instance as i32)?;
        self.objects[i].value["Name"] = json!(name);
        self.pet_names.remove(&sequence);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay::{extended::stat, rng::TEST_DRAWS};

    const DOG_HOUSE: u32 = 7900001;
    const HORSE_HOUSE: u32 = 7900002;
    const DOGS: [u32; 3] = [7800003, 7800004, 7800005];
    const HORSE: u32 = 7800006;
    const HOUSE: u32 = 7900000;
    const FULL: u32 = 327157;

    fn farm(level: u32, objects: impl IntoIterator<Item = Value>) -> (HomeData, Replay) {
        let mut home = crate::game::starter::new_home().unwrap();
        home.c["Objects"].as_array_mut().unwrap().extend(objects);
        home.avatar_stats.extend([(stat("ExpLevel").unwrap(), level), (1900000, 100_000), (resolve("Bacon"), 20)]);
        home.avatar_stats.extend((7700000..7700004).map(|id| (id, 200)));
        let replay = Replay::new(&home).unwrap();
        (home, replay)
    }

    fn resolve(name: &str) -> u32 { crate::game::starter::resolve(name).unwrap().0 }

    fn house(id: u32, x: i32, bowls: [bool; 3]) -> Value { json!({"ID":id,"X":x,"Y":28,"Bowls":bowls}) }

    fn dog(x: i32, state: u32, fed: u32, habitat: i32) -> Value {
        json!({"ID":DOGS[0],"X":x,"Y":32,"State":state,"Habitat":habitat,"T":{"TicksLeft":fed,"StartSeconds":21600}})
    }

    /// Runs a command, keeping its effects only if it succeeds.
    fn run(home: &mut HomeData, replay: &mut Replay, kind: u32, fields: Vec<Value>) -> Result<()> {
        let (mut next, mut candidate) = (home.clone(), replay.clone());
        candidate.execute(&mut next, &TurnCommand::Schema { command_type: kind, fields, raw: Vec::new() })?;
        (*home, *replay) = (next, candidate);
        Ok(())
    }

    fn buy(home: &mut HomeData, replay: &mut Replay, id: u32, x: i32, y: i32) -> Result<()> {
        run(home, replay, 4, vec![json!(id), json!(-1), json!(x), json!(y), json!(false), json!(false), json!(0)])
    }

    /// Buys on the first free tile, as a player would.
    fn place(home: &mut HomeData, replay: &mut Replay, id: u32) -> Result<()> {
        for (x, y) in (24..40).flat_map(|y| (14..44).step_by(2).map(move |x| (x, y))) {
            match buy(home, replay, id, x * 512, y * 512) {
                Err(error) if error.to_string().contains("error 14)") => {}
                result => return result,
            }
        }
        panic!("no free tile");
    }

    #[track_caller]
    fn refused(result: Result<()>, code: u32) {
        let error = result.unwrap_err().to_string();
        assert!(error.contains(&format!("client error {code})")), "{error}");
    }

    fn saved(home: &HomeData, class: u32) -> Vec<Value> {
        home.c["Objects"].as_array().unwrap().iter()
            .filter(|o| o["ID"].as_u64().unwrap() / 100000 == u64::from(class)).cloned().collect()
    }

    #[test]
    fn purchase_checks_match_the_client() {
        let (mut home, mut replay) = farm(40, []);
        refused(place(&mut home, &mut replay, DOGS[0]), 12);
        refused(buy(&mut home, &mut replay, DOG_HOUSE, 24 * 512 + 1, 28 * 512), 13);
        home.avatar_stats.insert(1900000, 999);
        refused(place(&mut home, &mut replay, DOG_HOUSE), 17);
        home.avatar_stats.insert(1900000, 2000);
        let xp = home.avatar_stats.get(&stat("ExpPoints").unwrap()).copied();
        place(&mut home, &mut replay, DOG_HOUSE).unwrap();
        place(&mut home, &mut replay, DOG_HOUSE).unwrap();
        assert_eq!(home.avatar_stats[&1900000], 0);
        assert_eq!(saved(&home, 79)[0]["Bowls"], json!([false, false, false]));
        refused(place(&mut home, &mut replay, DOG_HOUSE), 12);

        // The limit of two counts each breed on its own.
        for id in [DOGS[0], DOGS[0]] { place(&mut home, &mut replay, id).unwrap(); }
        refused(place(&mut home, &mut replay, DOGS[0]), 12);
        for id in [DOGS[1], DOGS[2], DOGS[1], DOGS[2]] { place(&mut home, &mut replay, id).unwrap(); }
        assert_eq!(home.avatar_stats.get(&stat("ExpPoints").unwrap()).copied(), xp, "pets and habitats give no XP");

        let (mut home, mut replay) = farm(19, [house(DOG_HOUSE, 23, [false; 3])]);
        refused(place(&mut home, &mut replay, DOGS[0]), 10);
        refused(place(&mut home, &mut replay, DOG_HOUSE), 10);
    }

    #[test]
    fn full_houses_refuse_a_pet_whose_breed_limit_is_not_reached() {
        let (mut home, mut replay) = farm(40, [house(DOG_HOUSE, 23, [false; 3])]);
        for id in [DOGS[0], DOGS[0], DOGS[1]] { place(&mut home, &mut replay, id).unwrap(); }
        refused(place(&mut home, &mut replay, DOGS[2]), 12);
    }

    #[test]
    fn every_voucher_line_must_be_held() {
        let row = definition(DOGS[2]).unwrap();
        let lines: Vec<_> = std::iter::once(row).chain(extended::continuation_rows(&tables()["pets"], row).unwrap())
            .filter(|line| line.get("Vouchers").is_some_and(|name| !name.is_empty()))
            .map(|line| (resolve(&line["Vouchers"]), number(line, "VoucherCount").unwrap())).collect();
        assert_eq!(lines.len(), 4);
        let (mut home, mut replay) = farm(40, [house(DOG_HOUSE, 23, [false; 3])]);
        home.avatar_stats.extend(lines.iter().copied());
        for &(id, count) in &lines {
            home.avatar_stats.insert(id, count - 1);
            let before = home.avatar_stats.clone();
            refused(place(&mut home, &mut replay, DOGS[2]), 15);
            assert_eq!(home.avatar_stats, before);
            home.avatar_stats.insert(id, count);
        }
        place(&mut home, &mut replay, DOGS[2]).unwrap();
        assert!(lines.iter().all(|(id, _)| home.avatar_stats[id] == 0));
    }

    #[test]
    fn only_a_missing_habitat_key_means_the_first_habitat() {
        let mut linked = dog(27, 5, FULL, 0);
        linked.as_object_mut().unwrap().remove("Habitat");
        let (mut home, mut replay) = farm(40, [house(DOG_HOUSE, 23, [false; 3]), linked, dog(29, 5, FULL, -1)]);
        replay.sync_world();
        replay.save_objects(&mut home);
        let habitats: Vec<_> = saved(&home, 78).iter().map(|pet| pet["Habitat"].clone()).collect();
        assert_eq!(habitats, [json!(0), json!(-1)]);
        let (_, slots) = replay.worlds[0].pets.snapshot();
        assert_eq!(slots[0]["residents"]["bed"], json!([0, null]));
    }

    #[test]
    fn bowls_are_limited_to_the_resident_pets() {
        let pets = [27, 29, 31].map(|x| dog(x, 5, FULL, 0));
        let (mut home, mut replay) = farm(40, [house(DOG_HOUSE, 23, [false; 3])].into_iter().chain(pets));
        for _ in 0..3 { run(&mut home, &mut replay, 86, vec![json!(HOUSE), json!(0)]).unwrap(); }
        refused(run(&mut home, &mut replay, 86, vec![json!(HOUSE), json!(0)]), 3);
        refused(run(&mut home, &mut replay, 86, vec![json!(HOUSE + 1), json!(0)]), 2);
        assert_eq!(home.avatar_stats[&resolve("Bacon")], 17);
        assert_eq!(home.avatar_stats[&stat("PetFeedCount").unwrap()], 3);

        let (mut home, mut replay) = farm(40, [house(DOG_HOUSE, 23, [false; 3]), dog(27, 5, FULL, 0)]);
        home.avatar_stats.insert(resolve("Bacon"), 0);
        assert!(run(&mut home, &mut replay, 86, vec![json!(HOUSE), json!(0)]).is_err());
        home.avatar_stats.insert(resolve("Bacon"), 5);
        run(&mut home, &mut replay, 86, vec![json!(HOUSE), json!(0)]).unwrap();
        refused(run(&mut home, &mut replay, 86, vec![json!(HOUSE), json!(0)]), 3);
    }

    #[test]
    fn sleeping_pets_do_not_get_hungry_offline() {
        let (mut home, _) = farm(40, [house(DOG_HOUSE, 23, [false; 3]), dog(27, 5, 1000, 0), dog(29, 0, 1000, -1), dog(31, 0, 10, -1)]);
        home.timer_saved_at_ms = Some(1_000_000);
        let pets = saved(&clock::elapsed_farm(home, 1_000_000 + 66 * 100), 78);
        assert_eq!(pets[0]["T"]["TicksLeft"], 1000);
        assert_eq!(pets[1]["T"]["TicksLeft"], 900);
        assert_eq!(pets[2].get("T"), None);
    }

    #[test]
    fn a_hungry_pet_claims_a_bowl_in_every_house_and_keeps_the_last() {
        let (_, mut replay) = farm(40, [house(DOG_HOUSE, 23, [true, false, false]), house(DOG_HOUSE, 30, [true, false, false])]
            .into_iter().chain([22, 25, 28, 31].map(|x| dog(x, 0, 1, -1))));
        replay.worlds.truncate(1);
        replay.worlds[0].advance_to(2);
        let (pets, houses) = replay.worlds[0].pets.snapshot();
        let habitats: Vec<_> = pets.as_array().unwrap().iter().map(|pet| (pet["goal"].clone(), pet["habitat"].clone())).collect();
        assert_eq!(habitats, [(1, 1), (1, 0), (0, -1), (0, -1)].map(|(goal, house)| (json!(goal), json!(house))));
        assert_eq!(houses[0]["residents"]["bowl"][0], 1);
        assert_eq!(houses[1]["residents"]["bowl"][0], 0);
    }

    #[test]
    fn waking_pays_once_and_other_actions_are_refused() {
        let pets = [27, 29].map(|x| dog(x, 5, FULL, 0));
        let (mut home, mut replay) = farm(40, [house(DOG_HOUSE, 23, [false; 3])].into_iter().chain(pets));
        let [xp, counter] = ["ExpPoints", "CounterAnimalCollect"].map(|name| stat(name).unwrap());
        home.avatar_stats.extend([(xp, 0), (counter, 0)]);
        let (exp, step) = (30, number(definition(DOGS[0]).unwrap(), "SpecialDropCounterIncrease").unwrap());
        let act = |home: &mut HomeData, replay: &mut Replay, kind: u32, id: u32| run(home, replay, kind, vec![json!(id), json!(0)]);
        refused(act(&mut home, &mut replay, 88, 7800000), 3);
        act(&mut home, &mut replay, 87, 7800000).unwrap();
        assert_eq!((home.avatar_stats[&xp], home.avatar_stats[&counter]), (exp, step));
        refused(act(&mut home, &mut replay, 87, 7800000), 3);
        refused(act(&mut home, &mut replay, 87, 7800009), 2);
        act(&mut home, &mut replay, 88, 7800000).unwrap();
        // The whistle calls both pets, but only the sleeping one pays.
        act(&mut home, &mut replay, 89, HOUSE).unwrap();
        assert_eq!((home.avatar_stats[&xp], home.avatar_stats[&counter]), (2 * exp, 2 * step));
        refused(act(&mut home, &mut replay, 88, 7800000), 5);
        act(&mut home, &mut replay, 89, HOUSE).unwrap();
        assert_eq!(home.avatar_stats[&xp], 2 * exp);
        let pets = saved(&home, 78);
        assert!(pets.iter().all(|pet| pet["State"] == 4 && pet["SubState"] == 4 && pet["T"]["TicksLeft"] == FULL));

        refused(act(&mut home, &mut replay, 53, 7800000), 3);
        let shift = |id: u32, x: i32, delta: i32| [json!(id), json!(delta), json!(0), json!(false), json!(x), json!(28), json!(0), json!(0)].to_vec();
        refused(run(&mut home, &mut replay, 3, shift(7800000, 27, 512)), 7);
        refused(run(&mut home, &mut replay, 3, shift(HOUSE, 23, 0)), 8);
        assert_eq!(home.avatar_stats[&xp], 2 * exp);
    }

    /// Matches a client run: the bowl and bed owners first re-path on the old
    /// grid, then the changed footprint sends every running pet off again.
    #[test]
    fn flipping_a_house_repaths_its_slot_owners_before_the_grid_changes() {
        for (house_id, pet, idle, draws) in [(HORSE_HOUSE, HORSE, 7000, 5), (DOG_HOUSE, DOGS[0], 6000, 2)] {
            let walker = |goal: u32| {
                let mut value = dog(31, 4, if goal == 1 { 0 } else { FULL }, 0);
                value["ID"] = json!(pet);
                value["SubState"] = json!(goal);
                value
            };
            let (mut home, mut replay) = farm(60, [house(house_id, 23, [true, false, false]), walker(1), walker(3), walker(4)]);
            replay.worlds.truncate(1);
            TEST_DRAWS.with(|log| *log.borrow_mut() = Some(Vec::new()));
            run(&mut home, &mut replay, 53, vec![json!(HOUSE), json!(0)]).unwrap();
            let log = TEST_DRAWS.with(|log| log.borrow_mut().take()).unwrap();
            assert_eq!(log.len(), 4 * draws, "{log:?}");
            assert!(log.chunks(4).all(|draw| draw[0] == idle && draw[2..] == [7, 7]), "{log:?}");
            assert_eq!(saved(&home, 79)[0]["Mirrored"], true);
        }
    }

    #[test]
    fn only_an_issued_name_is_saved_once() {
        let (mut home, mut replay) = farm(40, [house(DOG_HOUSE, 23, [false; 3]), dog(27, 5, FULL, 0)]);
        assert!(!replay.issue_pet_name(7800001, 1, "Rex".into()));
        assert!(!replay.issue_pet_name(HOUSE, 1, "Rex".into()));
        assert!(replay.issue_pet_name(7800000, 7, "Rex".into()));
        let echo = |name: &str, command: u32| vec![json!(7800000), json!(name.as_bytes()), json!(true), json!(command), json!(0)];
        assert!(run(&mut home, &mut replay, 245, echo("Max", 7)).is_err());
        assert!(run(&mut home, &mut replay, 245, echo("Rex", 8)).is_err());
        run(&mut home, &mut replay, 245, echo("Rex", 7)).unwrap();
        assert_eq!(saved(&home, 78)[0]["Name"], "Rex");
        assert!(run(&mut home, &mut replay, 245, echo("Rex", 7)).is_err());
    }
}
