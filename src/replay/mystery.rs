//! Farm mystery boxes and town crates. Reward draws use the private spawner RNG; lock
//! draws use the shared world RNG. The middle lock band is free by policy
//! while command-driven RNG parity is incomplete.
use super::*;

const SEED: u32 = 1900094;
const TOWN_SEED: u32 = 1900124;
pub(super) const TOWN_OPENINGS: &str = "PendingTownMysteryOpenings";
const DAY: u32 = 86400;

#[derive(Clone, Debug)]
pub(super) struct Mystery {
    rng: Random,
    seed: u32,
    pending: BTreeMap<u32, Value>,
    retired: BTreeSet<u32>,
}
impl Mystery {
    pub(super) fn load(home: &HomeData, town: bool) -> Self {
        let seed = if town { TOWN_SEED } else { SEED };
        let mut pending = BTreeMap::new();
        if town {
            for entry in home.replay_state[TOWN_OPENINGS].as_array().into_iter().flatten() {
                if let Some(instance) = entry["Instance"].as_u64().and_then(|id| u32::try_from(id).ok()) {
                    pending.insert(instance, entry["Reward"].clone());
                }
            }
        }
        Self {
            // Without a saved seed the client takes the farm clock (0x488488).
            rng: Random(home.avatar_stats.get(&seed).copied().filter(|seed| *seed != 0).unwrap_or(home.clock) as i32),
            seed,
            pending,
            retired: BTreeSet::new(),
        }
    }
}

/// Wrapping signed xorshift, including the arithmetic right shift. Keep the
/// signed live state; only the avatar stat receives its wrapping absolute value.
#[derive(Clone, Debug)]
struct Random(i32);
impl Random {
    fn draw(&mut self, max: i32) -> i32 {
        if max <= 0 {
            return 0;
        }
        let mut x = if self.0 == 0 { -1 } else { self.0 };
        x ^= x.wrapping_shl(13);
        x ^= x >> 17;
        x ^= x.wrapping_shl(5);
        self.0 = x;
        x.wrapping_abs() % max
    }
    fn save_seed(&mut self, home: &mut HomeData, seed: u32) {
        self.draw(10);
        home.avatar_stats.insert(seed, self.0.wrapping_abs() as u32);
    }
}

pub(super) fn reward(name: &str) -> Result<(u32, &Row)> {
    // The CSV alias is not a money row. Preserve its coin-equivalent behavior.
    crate::game::starter::resolve(if name == "CashInGems" { "Cash" } else { name })
}
fn feature(home: &HomeData, name: &str) -> Result<bool> {
    let level = home.avatar_stats.get(&1900002).copied().unwrap_or(1);
    let row = tables()
        .get("features")
        .and_then(|rows| rows.iter().find(|r| r["Name"] == name))
        .context("mystery-box feature row missing")?;
    Ok(row
        .get("Enabled")
        .is_some_and(|s| s.eq_ignore_ascii_case("true"))
        && level >= number(row, "UnlockLevel")?)
}
fn eligible(home: &HomeData, row: &Row, town: bool) -> Result<bool> {
    let level = home.avatar_stats.get(&1900002).copied().unwrap_or(1);
    let reputation = if town { home.avatar_stats.get(&1900105).copied().unwrap_or(1) } else { 0 };
    if !(if town { "train" } else { "home" }).contains(row.get("Mode").context("mystery-box mode missing")?)
        || level < number(row, "UnlockLevel")?
        || number(row, "ReputationUnlockLevel")? > reputation
    {
        return Ok(false);
    }
    let (id, good) = reward(&row["GoodReward"])?;
    if level < number(good, "UnlockLevel")? {
        return Ok(false);
    }
    if id / 100000 == 17 && !feature(home, "Boosters")? {
        return Ok(false);
    }
    if id / 100000 == 77 && !feature(home, "Vouchers")? {
        return Ok(false);
    }
    if [17, 19, 77, 185].contains(&(id / 100000)) {
        return Ok(true);
    }
    // Eligibility asks whether any space remains, rather than whether the
    // entire reward fits. This shares ordinary production's capacity model.
    production::storage_room(home, id, 1)
}
fn pick(rng: &mut Random, rows: &[&Row]) -> Result<usize> {
    let total = rows.iter().try_fold(0i32, |sum, row| {
        sum.checked_add(i32::try_from(number(row, "Probability")?)?)
            .context("mystery-box weight overflow")
    })?;
    ensure!(total > 0, "no eligible mystery-box rewards");
    let draw = rng.draw(total);
    let mut cumulative = 0;
    for (index, row) in rows.iter().enumerate() {
        cumulative += i32::try_from(number(row, "Probability")?)?;
        if cumulative > draw {
            return Ok(index);
        }
    }
    anyhow::bail!("mystery-box weighted draw out of range")
}

impl Replay {
    fn mystery_spawner(&mut self) -> Result<usize> {
        if let Some(i) = self.objects.iter().position(|o| o.instance / 100000 == 54) {
            return Ok(i);
        }
        self.create(json!({"ID":5400000,"LastOpened":true,"LastOpenedFriend":true}))?;
        Ok(self.objects.len() - 1)
    }
    fn mystery_spawn(&mut self, home: &mut HomeData, instance: u32) -> Result<()> {
        ensure!(
            !self.mystery.retired.contains(&instance),
            "mystery box already consumed"
        );
        ensure!(
            self.mystery.pending.is_empty()
                && !self.objects.iter().any(|o| o.instance / 100000 == 53),
            "another mystery box is already active"
        );
        let rows = tables()
            .get("mystery_boxes")
            .context("mystery_boxes table missing; regenerate resources")?;
        let mut snapshot = home.clone();
        // Storage belongs to the farm, including when a town crate is picked.
        if !self.is_town() { self.save_objects(&mut snapshot); }
        let mut candidates = Vec::new();
        for (index, row) in rows
            .iter()
            .filter(|r| r.get("Name").is_some_and(|s| !s.is_empty()))
            .enumerate()
        {
            if eligible(&snapshot, row, self.is_town())? {
                candidates.push((index, row));
            }
        }
        let index = pick(
            &mut self.mystery.rng,
            &candidates.iter().map(|(_, r)| *r).collect::<Vec<_>>(),
        )?;
        let (row_index, row) = candidates[index];
        let (good, _) = reward(&row["GoodReward"])?;
        self.mystery.rng.save_seed(home, self.mystery.seed);
        // Instance IDs come from the client, not the chosen data row.
        self.objects.push(Object {
            instance,
            value: json!({"ID":5300000 + row_index as u32,"GoodGlobalId":good,
                "GoodAmount":number(row,"GoodAmount")?,"DiamondCost":number(row,"DiamondPrice")?}),
            state: json!({}),
            harvested: false,
        });
        self.next
            .entry(53)
            .and_modify(|n| *n = (*n).max(instance % 100000 + 1))
            .or_insert(instance % 100000 + 1);
        self.unknown("mystery-box eligibility uses table unlocks and basic storage capacity; client special feature gates remain unverified");
        Ok(())
    }
    pub(super) fn mystery_command(
        &mut self,
        home: &mut HomeData,
        kind: u32,
        id: i32,
    ) -> Result<()> {
        let instance = u32::try_from(id)?;
        ensure!(instance / 100000 == 53, "mystery box required");
        let openings_key = if self.is_town() { TOWN_OPENINGS } else { "PendingMysteryOpenings" };
        if kind == 48 {
            let pending = self
                .mystery
                .pending
                .remove(&instance)
                .context("no pending mystery-box reward")?;
            let good = pending["GoodGlobalIdToReward"]
                .as_u64()
                .context("missing box reward")? as u32;
            let amount = pending["GoodAmountToReward"]
                .as_u64()
                .context("missing box amount")? as u32;
            let cost = pending["DiamondCostToTake"].as_u64().unwrap_or(0) as u32;
            spend_diamonds(&mut home.avatar_stats, cost)?;
            if self.is_town() {
                if let Some(state) = pending["RewardRandomState"].as_i64() {
                    self.mystery.rng = Random(state as i32);
                }
            }
            if let Some(openings) = self.extra[openings_key].as_array_mut() {
                if let Some(index) = openings.iter().rposition(|p| p["Instance"] == instance) {
                    openings.remove(index);
                }
                if openings.is_empty() {
                    self.extra
                        .as_object_mut()
                        .unwrap()
                        .remove(openings_key);
                }
            }
            if good / 100000 == 17 {
                boosters::credit(home, good, amount)?;
            } else if good / 100000 == 185 {
                // The client uses dedicated storage whose format is unresolved.
                // Preserve the entitlement outside wire JSON rather than lose it.
                if !self.extra["PendingMysteryRewards"].is_array() {
                    self.extra["PendingMysteryRewards"] = json!([]);
                }
                self.extra["PendingMysteryRewards"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"ID":good,"Amount":amount}));
                self.unknown("mystery-box puzzle reward retained in server metadata; client special storage format unresolved");
            } else {
                grant(&mut home.avatar_stats, good, amount)?;
            }
            self.mystery.rng.save_seed(home, self.mystery.seed);
            return Ok(());
        }
        if kind == 46 && self.position(id).is_err() {
            self.mystery_spawn(home, instance)?;
        }
        let i = self.position(id)?;
        let spawner = self.mystery_spawner()?;
        if kind == 46 {
            if self.is_town() {
                self.unknown("town mystery-box spawn timing, placement and lock RNG are not synchronized; ambiguous lock rolls are free");
            }
            let mut expected = 0;
            for world in &mut self.worlds {
                expected += usize::from(world.mystery_checked());
            }
            if expected < self.worlds.len() {
                self.unknown(format!("mystery-box instance {instance} was unexpected in the world RNG prediction"));
                if expected == 0 { self.rng_synchronized = false; }
            }
            if self.objects[i].value["LockedChecked"] == true {
                return Ok(());
            }
            let remaining =
                (timers::remaining(&self.objects[spawner].value["OpenedBoxTimer"]) * 66 / 1000)
                    .min(u64::from(DAY));
            let hours = (u64::from(DAY) - remaining) / 3600;
            let locked = remaining > 0 && hours == 0;
            if remaining > 0 && (1..17).contains(&hours) {
                // Consume the known lock draw in the prediction. The
                // result remains uncertain until the turn checksum arrives.
                if let Some(bound) = self.objects[i].value["ID"].as_u64()
                    .and_then(|id| definition(id as u32).ok())
                    .and_then(|row| number(row, "RandomNumberMax").ok())
                {
                    for world in &mut self.worlds {
                        world.rng.draw(bound as i32 + 1);
                    }
                }
                self.unknown("mystery-box lock uses incompletely synchronized world RNG; treating ambiguous 1–16 hour roll as unlocked (no diamonds charged)");
            }
            let value = &mut self.objects[i].value;
            value["LockedChecked"] = json!(true);
            value["Locked"] = json!(locked);
            value["DiamondCostToTake"] = if locked {
                value["DiamondCost"].clone()
            } else {
                json!(0)
            };
            return Ok(());
        }
        ensure!(
            self.objects[i].value["LockedChecked"] == true,
            "mystery box lock not checked"
        );
        if kind == 44 {
            let mut pending = self.objects[i].value.clone();
            let mut good = pending["GoodGlobalId"]
                .as_u64()
                .context("missing mystery-box good")? as u32;
            let mut amount = pending["GoodAmount"]
                .as_u64()
                .context("missing mystery-box amount")? as u32;
            let cost = pending["DiamondCostToTake"].as_u64().unwrap_or(0) as u32;
            // Affordability at 44, actual spend at 48. Command rollback keeps
            // failed opens from resetting the cooldown or removing the box.
            let mut balances = home.avatar_stats.clone();
            spend_diamonds(&mut balances, cost)?;
            if [crate::game::home::CASH, crate::game::home::FREE_CASH].contains(&good) {
                let level = home.avatar_stats.get(&1900002).copied().unwrap_or(1);
                amount = u32::try_from(
                    (u64::from(number(level_row(level)?, "DiamondsToCoinsRate")?)
                        * u64::from(amount)
                        / 100)
                        .max(1),
                )?;
            }
            if good == reward("Voucher")?.0 {
                if feature(home, "Vouchers")? {
                    let level = home.avatar_stats.get(&1900002).copied().unwrap_or(1);
                    let rows = tables()["vouchers"]
                        .iter()
                        .filter(|r| number(r, "UnlockLevel").is_ok_and(|n| level >= n))
                        .collect::<Vec<_>>();
                    let chosen = pick(&mut self.mystery.rng, &rows)?;
                    good = reward(&rows[chosen]["Name"])?.0;
                } else {
                    good = reward("Axe")?.0;
                }
            }
            pending["GoodGlobalIdToReward"] = json!(good);
            pending["GoodAmountToReward"] = json!(amount);
            // Town openings can resume at 48 after reload. Farm recovery
            // records retain their existing manual-recovery behavior.
            if self.is_town() {
                pending["RewardRandomState"] = json!(self.mystery.rng.0);
            }
            if !self.extra[openings_key].is_array() {
                self.extra[openings_key] = json!([]);
            }
            self.extra[openings_key]
                .as_array_mut()
                .unwrap()
                .push(json!({"Instance":instance,"Reward":pending}));
            self.mystery.pending.insert(instance, pending);
            if self.objects[i].value["Locked"] != true {
                self.objects[spawner].value["OpenedBoxTimer"] = timers::new(DAY);
            }
        }
        home.avatar_stats.insert(1900021, 0);
        self.objects[spawner].value["LastOpened"] = json!(kind == 44);
        self.objects[spawner]
            .value
            .as_object_mut()
            .unwrap()
            .remove("Timer");
        self.objects.remove(i);
        self.mystery.retired.insert(instance);
        for world in &mut self.worlds {
            world.mystery_removed(kind == 44);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home() -> HomeData {
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.insert(SEED, 12345);
        home.avatar_stats.insert(1900002, 5);
        home
    }
    fn turn(
        replay: &mut Replay,
        home: &mut HomeData,
        tick: u32,
        commands: &[Vec<u32>],
    ) -> Vec<ReplayNote> {
        let bytes = super::super::tests::turn(tick, commands);
        replay.apply(home, &EndClientTurn::parse(&bytes).unwrap(), &bytes)
    }
    fn saved_box(home: &mut HomeData, good: u32, amount: u32) {
        home.c["Objects"].as_array_mut().unwrap().push(json!({
            "ID":5300000,"GoodGlobalId":good,"GoodAmount":amount,"DiamondCost":3
        }));
    }
    #[test]
    fn signed_rng_matches_reference_port() {
        let mut rng = Random(12345);
        let expected = [
            (-958040966, 66),
            (1697253807, 7),
            (-1478455392, 2),
            (1954660842, 42),
            (-618114764, 4),
            (-254406701, 1),
        ];
        for (i, (state, result)) in expected.into_iter().enumerate() {
            assert_eq!(rng.draw(if i % 3 == 0 { 100 } else { 10 }), result);
            assert_eq!(rng.0, state);
        }
        let mut zero = Random(0);
        assert_eq!(zero.draw(0), 0);
        assert_eq!(zero.0, 0);
        assert_eq!(zero.draw(100), 83);
        assert_eq!(zero.0, 253983);
    }
    #[test]
    fn unknown_spawn_open_take_and_reconnect_seed() {
        let mut home = home();
        let mut replay = Replay::new(&home).unwrap();
        let notes = turn(&mut replay, &mut home, 1, &[vec![46, 5300007, 1]]);
        assert!(notes.iter().all(|n| n.contains("eligibility") || n.contains("unexpected")), "{notes:?}");
        assert!(notes.iter().any(|n| n.contains("unexpected")));
        assert_eq!(home.avatar_stats[&SEED], 1697253807);
        let box_value = &replay.objects[replay.position(5300007).unwrap()].value;
        assert_eq!(box_value["ID"], 5300007); // reference port: Box8, CashInGems
        assert_eq!(box_value["GoodAmount"], 8);
        let before = home.avatar_stats[&crate::game::home::CASH];
        assert!(turn(&mut replay, &mut home, 2, &[vec![44, 5300007, 2]]).is_empty());
        assert!(replay.position(5300007).is_err());
        assert_eq!(home.avatar_stats[&crate::game::home::CASH], before);
        let amount =
            (number(level_row(5).unwrap(), "DiamondsToCoinsRate").unwrap() * 8 / 100).max(1);
        let body = super::super::tests::turn(3, &[vec![48, 5300007, 3]]);
        let packet = EndClientTurn::parse(&body).unwrap();
        assert!(replay.apply(&mut home, &packet, &body).is_empty());
        assert_eq!(home.avatar_stats[&crate::game::home::CASH], before + amount);
        assert_eq!(home.avatar_stats[&SEED], 1478455392);
        assert_eq!(replay.mystery.rng.0, -1478455392);
        assert!(!replay.apply(&mut home, &packet, &body).is_empty());
        assert_eq!(home.avatar_stats[&crate::game::home::CASH], before + amount);
        let reloaded = Replay::new(&home).unwrap();
        assert_eq!(reloaded.mystery.rng.0, 1478455392);
        // Next draw in this session keeps the negative state (not the stat).
        turn(&mut replay, &mut home, 4, &[vec![46, 5300008, 4]]);
        assert_eq!(replay.mystery.rng.0, -618114764);
    }
    #[test]
    fn lock_extremes_ambiguous_policy_and_offline_expiry() {
        for (seconds, locked, ambiguous) in [
            (86400, true, false),
            (82800, false, true),
            (25200, false, false),
            (0, false, false),
        ] {
            let mut home = home();
            saved_box(&mut home, reward("Bolt").unwrap().0, 1);
            home.c["Objects"]
                .as_array_mut()
                .unwrap()
                .push(json!({"ID":5400000,"OpenedBoxTimer":timers::new(seconds)}));
            let mut replay = Replay::new(&home).unwrap();
            let mut prediction = replay.clone();
            prediction.advance_to(1);
            let notes = turn(&mut replay, &mut home, 1, &[vec![46, 5300000, 1]]);
            for (world, expected) in replay.worlds.iter().zip(&prediction.worlds) {
                assert_eq!(world.rng.draws, expected.rng.draws + u64::from(ambiguous));
            }
            assert_eq!(notes.iter().any(|n| n.contains("ambiguous")), ambiguous);
            assert_eq!(
                replay.objects[replay.position(5300000).unwrap()].value["Locked"],
                locked
            );
            let diamonds = home.avatar_stats[&crate::game::home::DIAMONDS];
            let spawner = replay.mystery_spawner().unwrap();
            let cooldown = replay.objects[spawner].value["OpenedBoxTimer"].clone();
            assert!(
                turn(
                    &mut replay,
                    &mut home,
                    2,
                    &[vec![44, 5300000, 2], vec![48, 5300000, 2]]
                )
                .is_empty()
            );
            assert_eq!(
                home.avatar_stats[&crate::game::home::DIAMONDS],
                diamonds - if locked { 3 } else { 0 }
            );
            let s = replay.mystery_spawner().unwrap();
            if locked {
                assert_eq!(
                    timers::remaining(&replay.objects[s].value["OpenedBoxTimer"]),
                    timers::remaining(&cooldown) - 1
                );
            } else {
                assert_eq!(replay.objects[s].value["OpenedBoxTimer"], timers::new(DAY));
            }
            home.timer_saved_at_ms = Some(0);
            let home = elapsed_home(home, u64::from(DAY) * 1000 + 1000);
            assert!(
                home.c["Objects"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|o| o["ID"] == 5400000)
                    .all(|o| o.get("OpenedBoxTimer").is_none())
            );
        }
    }
    #[test]
    fn unaffordable_open_rolls_back_and_discard_does_not_grant() {
        let mut home = home();
        let good = reward("Bolt").unwrap().0;
        saved_box(&mut home, good, 1);
        home.c["Objects"]
            .as_array_mut()
            .unwrap()
            .push(json!({"ID":5400000,"OpenedBoxTimer":timers::new(DAY)}));
        home.avatar_stats.insert(crate::game::home::DIAMONDS, 0);
        let mut replay = Replay::new(&home).unwrap();
        assert!(turn(&mut replay, &mut home, 1, &[vec![46, 5300000, 1]]).is_empty());
        assert!(
            turn(&mut replay, &mut home, 2, &[vec![44, 5300000, 2]])[0]
                .contains("insufficient diamonds")
        );
        assert!(replay.position(5300000).is_ok());
        assert!(replay.mystery.pending.is_empty());
        assert!(turn(&mut replay, &mut home, 3, &[vec![45, 5300000, 3]]).is_empty());
        assert!(!home.avatar_stats.contains_key(&good));
        let s = replay.mystery_spawner().unwrap();
        assert_eq!(replay.objects[s].value["LastOpened"], false);
        assert!(turn(&mut replay, &mut home, 4, &[vec![48, 5300000, 4]])[0].contains("no pending"));
        assert!(
            turn(&mut replay, &mut home, 5, &[vec![46, 5300000, 5]])[0]
                .contains("already consumed")
        );
    }
    #[test]
    fn removal_commands_redraw_the_world_threshold_once() {
        for (command, bound) in [(44, 11100), (45, 855000)] {
            let mut home = home();
            saved_box(&mut home, reward("Bolt").unwrap().0, 1);
            let mut replay = Replay::new(&home).unwrap();
            assert!(turn(&mut replay, &mut home, 1, &[vec![46, 5300000, 1]]).is_empty());
            let mut expected = replay.clone();
            expected.advance_farm(&mut home.clone(), 2, &mut Vec::new());
            assert!(turn(&mut replay, &mut home, 2, &[vec![command, 5300000, 2]]).is_empty());
            for (world, expected) in replay.worlds.iter().zip(&mut expected.worlds) {
                expected.rng.draw(bound);
                assert_eq!(world.rng.draws, expected.rng.draws);
                assert_eq!(world.rng.state, expected.rng.state);
                assert!(!world.clone().mystery_checked());
            }
            if command == 44 {
                let mut expected = replay.clone();
                expected.advance_to(3);
                assert!(turn(&mut replay, &mut home, 3, &[vec![48, 5300000, 3]]).is_empty());
                for (world, expected) in replay.worlds.iter().zip(&expected.worlds) {
                    assert_eq!(world.rng.draws, expected.rng.draws);
                    assert_eq!(world.rng.state, expected.rng.state);
                }
            }
        }
    }

    #[test]
    fn voucher_preparation_uses_private_rng_or_axe_fallback() {
        for level in [5, 20] {
            let mut home = home();
            home.avatar_stats.insert(1900002, level);
            saved_box(&mut home, reward("Voucher").unwrap().0, 1);
            let mut replay = Replay::new(&home).unwrap();
            assert!(
                turn(
                    &mut replay,
                    &mut home,
                    1,
                    &[vec![46, 5300000, 1], vec![44, 5300000, 1]]
                )
                .is_empty()
            );
            let prepared = &replay.mystery.pending[&5300000];
            let expected = if level == 5 {
                assert_eq!(replay.mystery.rng.0, 12345);
                reward("Axe").unwrap().0
            } else {
                let mut rng = Random(12345);
                let vouchers = tables()["vouchers"].iter().collect::<Vec<_>>();
                let row = pick(&mut rng, &vouchers).unwrap();
                assert_eq!(replay.mystery.rng.0, rng.0);
                reward(&vouchers[row]["Name"]).unwrap().0
            };
            assert_eq!(prepared["GoodGlobalIdToReward"], expected);
            assert_eq!(
                home.replay_state["PendingMysteryOpenings"]
                    .as_array()
                    .unwrap()
                    .len(),
                1
            );
            let reloaded = Replay::new(&home).unwrap();
            assert!(reloaded.mystery.pending.is_empty());
            assert_eq!(
                reloaded.extra["PendingMysteryOpenings"],
                home.replay_state["PendingMysteryOpenings"]
            );
            assert!(turn(&mut replay, &mut home, 2, &[vec![48, 5300000, 2]]).is_empty());
            assert_eq!(home.avatar_stats[&expected], 1);
            assert!(home.replay_state.get("PendingMysteryOpenings").is_none());
            assert!(
                turn(&mut replay, &mut home, 3, &[vec![48, 5300000, 3]])[0].contains("no pending")
            );
            assert_eq!(home.avatar_stats[&expected], 1);
        }
    }
    #[test]
    fn storage_filter_and_special_reward_entitlement() {
        let mut home = home();
        let row = &tables()["mystery_boxes"][0];
        assert!(eligible(&home, row, false).unwrap());
        let good = reward("Bolt").unwrap().0;
        home.avatar_stats.insert(good, 50);
        assert!(!eligible(&home, row, false).unwrap());
        let special = reward("FasterBoats_lv1").unwrap().0;
        saved_box(&mut home, special, 1);
        let mut replay = Replay::new(&home).unwrap();
        let notes = turn(
            &mut replay,
            &mut home,
            1,
            &[
                vec![46, 5300000, 1],
                vec![44, 5300000, 1],
                vec![48, 5300000, 1],
            ],
        );
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(home.a.pointer("/AvatarDataObjects/Common/BoosterManager/BoosterStorage/BoosterSlots"),
            Some(&json!([{"LogicBoosterDataGlobalID":special}])));
        assert!(!home.avatar_stats.contains_key(&special));
    }
}

#[cfg(test)]
mod town_tests {
    use super::*;

    fn home() -> HomeData {
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.insert(SEED, 7919);
        home.avatar_stats.extend([(1900002, 34), (1900105, 3), (TOWN_SEED, 12345)]);
        home.replay_state[town::DOCUMENT] = json!({"Objects": [
            {"ID": 13800000}, {"ID": 13700000, "BrokenParts": [true]},
            {"ID": 13500000, "State": 1, "Passengers": 3}
        ]});
        home
    }

    fn command(replay: &mut Replay, home: &mut HomeData, tick: u32, kinds: &[u32]) -> Vec<ReplayNote> {
        let commands = kinds.iter().map(|kind| vec![*kind, 5300000, tick]).collect::<Vec<_>>();
        let bytes = super::super::tests::turn(tick, &commands);
        replay.apply_town(home, &EndClientTurn::parse(&bytes).unwrap(), &bytes)
    }

    fn checked(notes: &[ReplayNote]) {
        assert!(notes.iter().all(|note| note.kind == NoteKind::Partial), "{notes:?}");
    }

    fn saved_box(home: &mut HomeData) -> u32 {
        let good = reward("Bolt").unwrap().0;
        home.replay_state[town::DOCUMENT]["Objects"].as_array_mut().unwrap().push(json!({
            "ID": 5300000, "GoodGlobalId": good, "GoodAmount": 2, "DiamondCost": 5
        }));
        good
    }

    #[test]
    fn town_crates_use_town_rows_reputation_and_seed() {
        for seed in [1, 12345, 7919, 1234567] {
            let mut home = home();
            home.avatar_stats.insert(TOWN_SEED, seed);
            let farm = home.c.clone();
            let farm_seed = home.avatar_stats[&SEED];
            let candidates: Vec<_> = named_data_rows(&tables()["mystery_boxes"])
                .filter(|row| eligible(&home, row, true).unwrap()).collect();
            assert!(!candidates.is_empty());
            assert!(candidates.iter().all(|row| row["Mode"] == "train" && number(row, "ReputationUnlockLevel").unwrap() <= 3));
            let mut rng = Random(seed as i32);
            let row = candidates[pick(&mut rng, &candidates).unwrap()];
            let expected = reward(&row["GoodReward"]).unwrap().0;
            rng.save_seed(&mut home.clone(), TOWN_SEED);
            let mut replay = Replay::new_town(&home).unwrap();
            checked(&command(&mut replay, &mut home, 1, &[46]));
            assert_eq!(replay.objects[replay.position(5300000).unwrap()].value["GoodGlobalId"], expected);
            assert_eq!(home.avatar_stats[&TOWN_SEED], rng.0.wrapping_abs() as u32);
            assert_eq!(home.avatar_stats[&SEED], farm_seed);
            assert_eq!(home.c, farm);
        }
        let mut home = home();
        home.avatar_stats.insert(1900105, 2);
        assert!(named_data_rows(&tables()["mystery_boxes"]).all(|row| !eligible(&home, row, true).unwrap()));
        let mut replay = Replay::new_town(&home).unwrap();
        let before = home.avatar_stats.clone();
        let notes = command(&mut replay, &mut home, 1, &[46]);
        assert!(notes.iter().any(|note| note.kind == NoteKind::Rejected));
        assert_eq!(home.avatar_stats, before);
    }

    #[test]
    fn town_opening_survives_reload_and_pays_once() {
        for locked in [false, true] {
            let mut home = home();
            let good = saved_box(&mut home);
            home.avatar_stats.insert(good, 0);
            home.avatar_stats.insert(1900001, 20);
            home.replay_state["PendingMysteryOpenings"] = json!([{"Instance":5300099}]);
            if locked {
                home.replay_state[town::DOCUMENT]["Objects"].as_array_mut().unwrap()
                    .push(json!({"ID":5400000,"OpenedBoxTimer":timers::new(DAY)}));
            }
            let farm_seed = home.avatar_stats[&SEED];
            let mut replay = Replay::new_town(&home).unwrap();
            checked(&command(&mut replay, &mut home, 1, &[46, 44]));
            assert_eq!(home.avatar_stats[&good], 0);
            assert_eq!(home.avatar_stats[&1900001], 20);
            let pending = home.replay_state[TOWN_OPENINGS].clone();
            assert_eq!(pending[0]["Reward"]["DiamondCostToTake"], if locked { 5 } else { 0 });
            // Exercise the serialized account state, then construct a fresh replay.
            home = serde_json::from_slice(&serde_json::to_vec(&home).unwrap()).unwrap();
            let mut replay = Replay::new_town(&home).unwrap();
            checked(&command(&mut replay, &mut home, 2, &[48]));
            assert_eq!(home.avatar_stats[&good], 2);
            assert_eq!(home.avatar_stats[&1900001], if locked { 15 } else { 20 });
            assert_eq!(home.avatar_stats[&SEED], farm_seed);
            assert!(home.replay_state.get(TOWN_OPENINGS).is_none());
            assert_eq!(home.replay_state["PendingMysteryOpenings"], json!([{"Instance":5300099}]));
            let mut replay = Replay::new_town(&home).unwrap();
            assert!(command(&mut replay, &mut home, 1, &[48]).iter().any(|n| n.kind == NoteKind::Rejected));
            assert_eq!(home.avatar_stats[&good], 2);
            let saved = home.replay_state[town::SAVED_AT].as_u64().unwrap();
            town::catch_up(&mut home, saved + 86_400_000).unwrap();
            let spawner = home.replay_state[town::DOCUMENT]["Objects"].as_array().unwrap().iter().find(|o| o["ID"] == 5400000).unwrap();
            assert!(spawner.get("OpenedBoxTimer").is_none());
        }
    }

    #[test]
    fn town_crates_open_together_discard_and_roll_back_unaffordable_opens() {
        let mut home = home();
        let good = saved_box(&mut home);
        home.avatar_stats.insert(good, 0);
        let mut replay = Replay::new_town(&home).unwrap();
        checked(&command(&mut replay, &mut home, 1, &[46, 44, 48]));
        assert_eq!(home.avatar_stats[&good], 2);
        assert!(home.replay_state.get(TOWN_OPENINGS).is_none());
        let notes = command(&mut replay, &mut home, 1, &[46, 44, 48]);
        assert_eq!(notes[0].kind, NoteKind::Duplicate);
        assert_eq!(home.avatar_stats[&good], 2);

        let mut home = self::home();
        let good = saved_box(&mut home);
        home.avatar_stats.insert(good, 0);
        home.avatar_stats.insert(1900001, 0);
        home.avatar_stats.insert(crate::game::home::FREE_DIAMONDS, 0);
        home.replay_state[town::DOCUMENT]["Objects"].as_array_mut().unwrap()
            .push(json!({"ID":5400000,"OpenedBoxTimer":timers::new(DAY)}));
        let mut replay = Replay::new_town(&home).unwrap();
        checked(&command(&mut replay, &mut home, 1, &[46]));
        assert!(command(&mut replay, &mut home, 2, &[44]).iter().any(|n| n.kind == NoteKind::Rejected));
        assert!(home.replay_state.get(TOWN_OPENINGS).is_none());
        assert!(replay.position(5300000).is_ok());
        checked(&command(&mut replay, &mut home, 3, &[45]));
        assert!(replay.position(5300000).is_err());
        assert_eq!(home.avatar_stats[&good], 0);
        let replay = Replay::new_town(&home).unwrap();
        let spawner = &replay.objects[replay.objects.iter().position(|o| o.value["ID"] == 5400000).unwrap()].value;
        assert_eq!(spawner["LastOpened"], false);
        assert!(timers::remaining(&spawner["OpenedBoxTimer"]) > 0);
    }

    #[test]
    fn town_ambiguous_locks_are_partial_and_free() {
        for (hours, locked) in [(0, true), (2, false), (18, false)] {
            let mut home = crate::game::starter::new_home().unwrap();
            home.avatar_stats.extend([(1900002, 34), (1900001, 20)]);
            let good = reward("Bolt").unwrap().0;
            home.replay_state[town::DOCUMENT] = json!({"Objects": [
                {"ID":13700000,"BrokenParts":[true]},
                {"ID":5300000,"GoodGlobalId":good,"GoodAmount":1,"DiamondCost":5},
                {"ID":5400000,"OpenedBoxTimer":timers::new(DAY-hours*3600)}
            ]});
            let mut replay = Replay::new_town(&home).unwrap();
            let bytes = super::super::tests::turn(1, &[vec![46,5300000,1],vec![44,5300000,1],vec![48,5300000,1]]);
            let notes = replay.apply_town(&mut home, &EndClientTurn::parse(&bytes).unwrap(), &bytes);
            assert!(notes.iter().all(|n| n.kind == NoteKind::Partial), "{notes:?}");
            assert!(notes.iter().any(|n| n.contains("town mystery-box")));
            if hours == 2 { assert!(notes.iter().any(|n| n.contains("ambiguous"))); }
            assert_eq!(home.avatar_stats[&1900001], if locked {15} else {20});
        }
    }

    #[test]
    fn town_prepared_voucher_keeps_signed_rng_across_reload() {
        let mut home = home();
        let voucher = reward("Voucher").unwrap().0;
        home.replay_state[town::DOCUMENT]["Objects"].as_array_mut().unwrap().push(json!({
            "ID":5300000,"GoodGlobalId":voucher,"GoodAmount":1,"DiamondCost":5
        }));
        let mut replay = Replay::new_town(&home).unwrap();
        checked(&command(&mut replay, &mut home, 1, &[46, 44]));
        assert!(replay.mystery.rng.0 < 0);
        let pending = &home.replay_state[TOWN_OPENINGS][0]["Reward"];
        let good = pending["GoodGlobalIdToReward"].as_u64().unwrap() as u32;
        let before = home.avatar_stats.get(&good).copied().unwrap_or(0);
        let mut rng = replay.mystery.rng.clone();
        rng.save_seed(&mut home.clone(), TOWN_SEED);
        let mut replay = Replay::new_town(&home).unwrap();
        checked(&command(&mut replay, &mut home, 1, &[48]));
        assert_eq!(home.avatar_stats[&good], before + 1);
        assert_eq!(home.avatar_stats[&TOWN_SEED], rng.0.wrapping_abs() as u32);
    }

}
