//! Tom's commands. The world simulation owns his state and draws his offers;
//! the client never sends what he found or what it costs.
use super::*;
use world_rng::tom::{State, Tom};

impl Replay {
    fn tom_state(&self) -> Result<&Tom> {
        self.worlds.first().and_then(|world| world.tom.as_ref()).context("Tom is not unlocked")
    }

    fn each_tom(&mut self, mut change: impl FnMut(&mut Tom, &mut rng::LogicRandom)) {
        for world in &mut self.worlds {
            if let Some(tom) = &mut world.tom { change(tom, &mut world.rng); }
        }
    }

    pub(super) fn tom(&mut self, home: &mut HomeData, kind: u32, f: &[Value]) -> Result<()> {
        let tom = self.tom_state()?;
        match kind {
            68 => {
                let index = int(f, 0)?;
                ensure!(!tom.hired(), "Tom is already hired");
                let rows = &tables()["boy"];
                let days = if index == -1 {
                    ensure!(matches!(tom.state, State::Arriving | State::New), "the free first hire is used up");
                    number(&rows[0], "InitialHireDays")?
                } else {
                    let row = usize::try_from(index).ok().and_then(|i| rows.get(i)).context("invalid hire option")?;
                    ensure!(!matches!(tom.state, State::Arriving | State::New | State::Locked), "the first hire is free");
                    let price = number(row, if tom.promoting() { "DiscountHirePrice" } else { "HirePrice" })?;
                    ensure!(price > 0, "hire price missing");
                    spend_diamonds(&mut home.avatar_stats, price)?;
                    number(row, "HireDays")?
                };
                self.each_tom(|tom, _| tom.hire(days));
            }
            69 => {
                ensure!(!tom.hired(), "a hired Tom does not sleep");
                self.each_tom(|tom, _| tom.sleep());
            }
            70 => {
                let index = usize::try_from(int(f, 0)?).context("invalid Tom offer")?;
                let found = tom.found.as_ref().context("Tom has no offers")?;
                ensure!(!matches!(tom.state, State::Buying | State::Delivering | State::Searching), "Tom is on his way");
                let offer = *found.offers.get(index).context("invalid Tom offer")?;
                let certain = self.worlds.iter().all(|world| {
                    world.tom.as_ref().and_then(|tom| tom.found.as_ref()).and_then(|found| found.offers.get(index)) == Some(&offer)
                });
                spend(&mut home.avatar_stats, offer.1)?;
                self.each_tom(|tom, _| tom.buy(index));
                if !certain { self.unknown("Tom's offer depends on an unconfirmed RNG startup and may be wrong"); }
            }
            71 => {
                let item = u32::try_from(int(f, 0)?)?;
                ensure!(item != 400000, "Tom cannot search for an empty field");
                market::item_value(item).and_then(|_| market::item_unlocked(home, item))
                    .context("Tom cannot search for this item")?;
                ensure!(tom.hired() && tom.state == State::Idle, "Tom is not available");
                ensure!(!tom.cooling_down(), "Tom is resting");
                ensure!(tom.found.is_none() && tom.goods.is_none(), "Tom's previous errand is not settled");
                self.each_tom(|tom, rng| tom.search(item, rng));
                if !self.rng_synchronized {
                    self.unknown("Tom's offers were predicted after an RNG mismatch and may be wrong");
                }
            }
            72 => {
                ensure!(tom.found.is_some(), "Tom has no offers");
                self.each_tom(|tom, _| tom.reject());
            }
            73 => {
                let (item, count) = tom.goods.context("Tom's box is empty")?;
                ensure!(production::storage_room(home, item, count)?, "storage is full");
                add(&mut home.avatar_stats, item, count)?;
                self.each_tom(|tom, _| tom.collect());
            }
            74 => {
                ensure!(matches!(tom.state, State::GoingAway | State::Asleep), "Tom is not asleep");
                self.each_tom(|tom, _| tom.wake());
            }
            75 => {
                ensure!(tom.state == State::Collected, "Tom has not delivered");
                self.each_tom(|tom, _| tom.collected());
            }
            99 => self.each_tom(Tom::spawn_balloon),
            132 => {
                let paused = f.first().and_then(Value::as_bool).context("expected pause flag")?;
                self.each_tom(|tom, _| tom.paused = paused);
            }
            _ => anyhow::bail!("not a Tom command"),
        }
        Ok(())
    }

    /// The farm is saved before the turn's checksum selects a startup
    /// schedule, so save Tom's offers and the wheel's prizes again from the
    /// selected one, including pets and bowls.
    pub(super) fn confirm_world(&mut self, home: &mut HomeData) {
        if self.greg_visit.is_some() { return; }
        self.sync_world();
        let Some(saved) = home.c.get_mut("Objects").and_then(Value::as_array_mut) else { return };
        for (object, saved) in self.objects.iter().zip(saved) {
            if matches!(object.instance / 100000, 70 | 71 | 74 | 78 | 79) && saved["ID"] == object.value["ID"] {
                saved.clone_from(&object.value);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::schema;
    use super::*;

    const PIE: u32 = 2600000;

    fn farm(level: u32) -> (HomeData, Replay) {
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.extend([(1900002, level), (1900000, 5000), (1900001, 500)]);
        // Carrot pie unlocks at level 14.
        home.replay_state["Bits"]["26"] = json!([1]);
        let replay = Replay::new(&home).unwrap();
        (home, replay)
    }
    fn run(replay: &mut Replay, home: &mut HomeData, kind: u32, fields: Vec<Value>) -> Result<()> {
        let mut candidate = replay.clone();
        let mut next = home.clone();
        candidate.execute(&mut next, &schema(kind, fields))?;
        (*replay, *home) = (candidate, next);
        Ok(())
    }
    fn tom(replay: &Replay) -> &Tom { replay.tom_state().unwrap() }
    fn saved(home: &HomeData, id: u32) -> Value {
        home.c["Objects"].as_array().unwrap().iter().find(|o| o["ID"] == id).unwrap().clone()
    }

    #[test]
    fn hire_search_buy_and_collect() {
        let (mut home, mut replay) = farm(14);
        assert!(run(&mut replay, &mut home, 71, vec![json!(PIE), json!(1)]).is_err());
        replay.advance_to(171);
        assert!(run(&mut replay, &mut home, 68, vec![json!(0), json!(171)]).is_err());
        run(&mut replay, &mut home, 68, vec![json!(-1), json!(171)]).unwrap();
        assert_eq!(home.avatar_stats[&1900001], 500);
        assert!(run(&mut replay, &mut home, 68, vec![json!(-1), json!(171)]).is_err());
        for locked in [400000, 2600001, 300000, 1900000] {
            assert!(run(&mut replay, &mut home, 71, vec![json!(locked), json!(171)]).is_err(), "{locked}");
        }
        run(&mut replay, &mut home, 71, vec![json!(PIE), json!(171)]).unwrap();
        assert!(run(&mut replay, &mut home, 70, vec![json!(0), json!(172)]).is_err());
        replay.advance_to(1209);
        let (count, price) = tom(&replay).found.as_ref().unwrap().offers[1];
        assert!(run(&mut replay, &mut home, 70, vec![json!(3), json!(1209)]).is_err());
        run(&mut replay, &mut home, 70, vec![json!(1), json!(1209)]).unwrap();
        assert_eq!(home.avatar_stats[&1900000], 5000 - price);
        assert_eq!(saved(&home, 7000000)["State"], 4);
        assert!(run(&mut replay, &mut home, 73, vec![json!(1210)]).is_err());

        // The purchase survives a reconnect during the errand.
        let now = home.timer_saved_at_ms.unwrap_or(0);
        home.timer_saved_at_ms = Some(now);
        let mut home = elapsed_home(home, now + 60_000);
        assert_eq!(saved(&home, 7100000)["Count"], count);
        let mut replay = Replay::new(&home).unwrap();
        run(&mut replay, &mut home, 73, vec![json!(1)]).unwrap();
        assert_eq!(home.avatar_stats[&PIE], count);
        assert_eq!(saved(&home, 7100000).get("ItemID"), None);
        assert!(run(&mut replay, &mut home, 73, vec![json!(2)]).is_err());
        run(&mut replay, &mut home, 75, vec![json!(2)]).unwrap();
        assert_eq!(saved(&home, 7000000)["State"], 6);
        assert!(run(&mut replay, &mut home, 71, vec![json!(PIE), json!(3)]).is_err());
    }

    #[test]
    fn short_coins_and_full_barn_change_nothing() {
        let (mut home, mut replay) = farm(14);
        replay.advance_to(171);
        run(&mut replay, &mut home, 68, vec![json!(-1), json!(171)]).unwrap();
        run(&mut replay, &mut home, 71, vec![json!(PIE), json!(171)]).unwrap();
        replay.advance_to(1209);
        home.avatar_stats.extend([(1900000, 1), (1900131, 0)]);
        let before = home.clone();
        assert!(run(&mut replay, &mut home, 70, vec![json!(2), json!(1209)]).is_err());
        assert_eq!(home, before);
        home.avatar_stats.insert(1900000, 5000);
        run(&mut replay, &mut home, 70, vec![json!(2), json!(1209)]).unwrap();
        replay.advance_to(2247);
        home.avatar_stats.insert(1500000, 100_000);
        assert!(run(&mut replay, &mut home, 73, vec![json!(2247)]).is_err());
        assert_eq!(tom(&replay).goods, Some((PIE, 9)));
    }

    #[test]
    fn paid_hire_costs_less_during_the_promotion() {
        for (index, regular, discount) in [(0, 15, 15), (1, 60, 54), (2, 100, 90)] {
            for promoting in [false, true] {
                let (mut home, mut replay) = farm(14);
                let state = if promoting { json!({"ID":7000000,"State":14,"OfferTimer":{"StartSeconds":700,"TicksLeft":9000}}) }
                    else { json!({"ID":7000000,"State":3}) };
                home.c["Objects"].as_array_mut().unwrap().push(state);
                replay.clone_from(&Replay::new(&home).unwrap());
                run(&mut replay, &mut home, 68, vec![json!(index), json!(1)]).unwrap();
                assert_eq!(home.avatar_stats[&1900001], 500 - if promoting { discount } else { regular });
                assert!(tom(&replay).hired() && !tom(&replay).promoting());
            }
        }
    }

    #[test]
    fn tom_appears_with_his_unlock_level() {
        let (mut home, mut replay) = farm(13);
        assert!(replay.tom_state().is_err());
        home.avatar_stats.insert(1900002, 14);
        for world in &mut replay.worlds { world.update_home(&home.avatar_stats, &Value::Null); }
        assert_eq!(tom(&replay).state, State::Locked);
        for world in &mut replay.worlds { world.update_objects(&[], &[], &schema(33, vec![json!(13), json!(1)]), false); }
        assert_eq!(tom(&replay).state, State::Arriving);
        let (_, replay) = farm(14);
        assert_eq!(tom(&replay).state, State::Arriving);
    }
}
