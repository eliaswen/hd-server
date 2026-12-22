//! Commands of the wheel of fortune. They carry only a tick: the world
//! simulation predicts the prizes and which one a spin wins.
use super::*;
use world_rng::wheel::{jackpot_coins, Prize, State, Wheel};

impl Replay {
    fn wheel_state(&self) -> Result<&Wheel> {
        self.worlds.first().and_then(|world| world.wheel.as_ref()).context("the wheel of fortune is not unlocked")
    }

    fn each_wheel(&mut self, mut change: impl FnMut(&mut Wheel)) {
        self.worlds.iter_mut().filter_map(|world| world.wheel.as_mut()).for_each(|wheel| change(wheel));
    }

    pub(super) fn wheel(&mut self, home: &mut HomeData, kind: u32) -> Result<()> {
        let wheel = self.wheel_state()?;
        // The client can only open the window of a parked wheel. If it does so
        // early, the wheel has arrived sooner than predicted.
        let available = matches!(wheel.state, State::Parked | State::Closed | State::Arriving);
        match kind {
            79 => {
                ensure!(wheel.spins > 0 || wheel.bought > 0, "no wheel spin left");
                ensure!(wheel.prize.is_none(), "the last wheel prize is not collected");
                let now = self.now();
                self.each_wheel(|wheel| wheel.spin(now));
            }
            80 => {
                ensure!(wheel.prize.is_some(), "no wheel prize to collect");
                self.pay_wheel(home)?;
            }
            81 => {
                ensure!(available, "the wheel is not on the farm");
                // Closing the window also pays a prize that is still open.
                self.pay_wheel(home)?;
                self.each_wheel(|wheel| wheel.set_state(State::Closed));
            }
            82 => {
                ensure!(available, "the wheel is not on the farm");
                ensure!(wheel.spins == 0 && wheel.bought == 0, "a wheel spin is still left");
                spend_diamonds(&mut home.avatar_stats, wheel.price())?;
                self.each_wheel(Wheel::buy);
            }
            83 => {
                ensure!(available, "the wheel is not on the farm");
                self.each_wheel(|wheel| wheel.set_state(State::Parked));
            }
            _ => anyhow::bail!("not a wheel command"),
        }
        Ok(())
    }

    fn pay_wheel(&mut self, home: &mut HomeData) -> Result<()> {
        let wheel = self.wheel_state()?;
        let Some(prize) = wheel.prize else { return Ok(()) };
        let jackpots = wheel.jackpots;
        let certain = self.worlds.iter().all(|world| world.wheel.as_ref().is_some_and(|wheel| wheel.prize == Some(prize)));
        match prize {
            Prize::Jackpot => {
                let level = home.avatar_stats.get(&1900002).copied().unwrap_or(1);
                let coins = jackpot_coins(number(level_row(level)?, "DiamondsToCoinsRate")?, jackpots);
                add(&mut home.avatar_stats, crate::game::home::FREE_CASH, coins)?;
            }
            Prize::Item(id) if id / 100000 == 17 => {
                // The client keeps boosters in a storage of unknown format.
                if !self.extra["PendingWheelRewards"].is_array() { self.extra["PendingWheelRewards"] = json!([]); }
                if let Some(rewards) = self.extra["PendingWheelRewards"].as_array_mut() {
                    rewards.push(json!({"ID": id, "Amount": 1}));
                }
                self.unknown("wheel booster retained in server metadata; client booster storage format unresolved");
            }
            // The client adds the item even if the barn or silo is full.
            Prize::Item(id) => add(&mut home.avatar_stats, id, 1)?,
        }
        self.each_wheel(|wheel| { wheel.pay(); });
        if !certain {
            self.unknown("the wheel prize depends on an unconfirmed RNG startup and may be wrong");
        } else if !self.rng_synchronized {
            self.unknown("the wheel prize was predicted after an RNG mismatch and may be wrong");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::schema;
    use super::*;

    const NOON: u32 = 20_809 * 86_400 + 12 * 3600;

    /// A level 12 farm whose wheel is due and arrives at tick 760.
    fn farm() -> (HomeData, Replay) {
        let mut home = crate::game::starter::new_home().unwrap();
        home.clock = NOON;
        home.avatar_stats.extend([(1900002, 12), (1900000, 5000), (1900001, 10)]);
        home.c["Objects"].as_array_mut().unwrap().push(json!({
            "ID": 7400000, "State": 4, "RandomSeed": 12345, "LastInitDayIndex": 20_808, "LastInitHourIndex": 499_401,
            "LastSpinDayIndex": 20_808, "ConsecutiveSpinDays": 6, "WheelPrizes": [[-1, 400001, 400001, 400001, 400001, 400001, 400001, 400001, 400001, 400001, 400001, 400001]],
        }));
        let mut replay = Replay::new(&home).unwrap();
        replay.advance_to(800);
        (home, replay)
    }
    fn run(replay: &mut Replay, home: &mut HomeData, kind: u32) -> Result<()> {
        let mut candidate = replay.clone();
        let mut next = home.clone();
        candidate.execute(&mut next, &schema(kind, vec![json!(800)]))?;
        candidate.save_objects(&mut next);
        (*replay, *home) = (candidate, next);
        Ok(())
    }
    fn saved(home: &HomeData) -> &Value {
        home.c["Objects"].as_array().unwrap().iter().find(|o| o["ID"] == 7400000).unwrap()
    }

    #[test]
    fn spin_collect_and_buy_more() {
        let (mut home, mut replay) = farm();
        assert!(run(&mut replay, &mut home, 80).is_err());
        assert!(run(&mut replay, &mut home, 82).is_err());
        run(&mut replay, &mut home, 83).unwrap();
        for price in [0, 1, 2, 3] {
            if price > 0 {
                let diamonds = home.avatar_stats[&1900001];
                run(&mut replay, &mut home, 82).unwrap();
                assert_eq!(home.avatar_stats[&1900001], diamonds - price);
                assert!(run(&mut replay, &mut home, 82).is_err());
            }
            run(&mut replay, &mut home, 79).unwrap();
            let Some(Prize::Item(id)) = replay.wheel_state().unwrap().prize else { panic!("jackpot") };
            assert!(run(&mut replay, &mut home, 79).is_err());
            let before = home.avatar_stats.get(&id).copied().unwrap_or(0);
            run(&mut replay, &mut home, 80).unwrap();
            assert_eq!(home.avatar_stats[&id], before + 1);
            assert_eq!(saved(&home).get("PrizeType"), None);
        }
        // Nothing is bought without enough diamonds.
        assert_eq!(home.avatar_stats[&1900001], 4);
        home.avatar_stats.insert(1900001, 3);
        assert!(run(&mut replay, &mut home, 82).is_err());
    }

    #[test]
    fn closing_pays_an_open_prize_once_even_after_a_reload() {
        let (mut home, mut replay) = farm();
        run(&mut replay, &mut home, 79).unwrap();
        let Some(Prize::Item(id)) = replay.wheel_state().unwrap().prize else { panic!("jackpot") };
        let before = home.avatar_stats.get(&id).copied().unwrap_or(0);
        let mut replay = Replay::new(&home).unwrap();
        run(&mut replay, &mut home, 81).unwrap();
        assert_eq!(home.avatar_stats[&id], before + 1);
        assert_eq!(saved(&home)["State"], 6);
        assert!(run(&mut replay, &mut home, 80).is_err());
        assert_eq!(home.avatar_stats[&id], before + 1);
    }

    #[test]
    fn jackpot_pays_coins_and_seventh_day_completes_the_achievement() {
        let (mut home, mut replay) = farm();
        run(&mut replay, &mut home, 79).unwrap();
        achievements::refresh(&mut home);
        let id = (5900000..).find(|id| definition(*id).unwrap()["Action"] == "SpinTheWheel").unwrap();
        assert_eq!(saved(&home)["ConsecutiveSpinDays"], 7);
        assert_eq!(home.avatar_stats[&id], 1);
        replay.each_wheel(|wheel| wheel.prize = Some(Prize::Jackpot));
        let coins = home.avatar_stats[&1900000];
        run(&mut replay, &mut home, 80).unwrap();
        assert_eq!(home.avatar_stats[&1900000], coins + 400);
        assert_eq!(saved(&home)["NumSpins"], 1);
    }

    #[test]
    fn reaching_the_unlock_level_shows_the_wheel_first() {
        let mut home = crate::game::starter::new_home().unwrap();
        home.clock = NOON;
        home.avatar_stats.insert(1900002, 7);
        let mut replay = Replay::new(&home).unwrap();
        replay.advance_to(10);
        assert!(run(&mut replay, &mut home, 83).is_err());
        home.avatar_stats.insert(1900002, 8);
        for world in &mut replay.worlds { world.update_home(&home.avatar_stats, &Value::Null); }
        assert_eq!(replay.wheel_state().unwrap().state, State::Locked);
        for world in &mut replay.worlds { world.update_objects(&[], &[], &schema(33, vec![json!(7), json!(11)]), false); }
        assert_eq!(replay.wheel_state().unwrap().state, State::Arriving);
    }
}
