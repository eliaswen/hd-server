//! Forest obstacles (commands 18-20) and fruit/dead trees (59-63, 65-66).
use super::*;

impl Replay {
    pub(super) fn forest(&mut self, home: &mut HomeData, kind: u32, f: &[Value]) -> Result<()> {
        let i = self.position(int(f, 0)?)?;
        ensure!(self.objects[i].instance / 100000 == 5, "forest obstacle required");
        let id = self.objects[i].value["ID"].as_u64().unwrap() as u32;
        let row = definition(id)?;
        // Saved as the client saves it (0x253f32): `DestructionStarted`
        // is a JSON boolean, and there is no `DestructionTimer`, because
        // command 18 leaves the timer at 0 ticks, so a started obstacle
        // is collectable at once. Older saves kept the flag in replay state.
        if self.objects[i].state["Started"] == true {
            self.objects[i].value["DestructionStarted"] = json!(true);
            self.objects[i].state = json!({});
        }
        let started = self.objects[i].value["DestructionStarted"] == true;
        match kind {
            18 => {
                ensure!(!started, "obstacle clearing already started");
                if let Some(tool) = row.get("Tool").filter(|s| !s.is_empty()) {
                    self.spend_item(home, crate::game::starter::resolve(tool)?.0, 1)?;
                }
                self.objects[i].value["DestructionStarted"] = json!(true);
            }
            19 => {
                // Instant clear only finishes a started obstacle. It is priced
                // before the timer is zeroed, with no time left: the minimum of
                // one diamond, free below FREE_DIAMOND_SPEED_UP_BEFORE_LEVEL.
                ensure!(started, "obstacle clearing not started");
                let level = home.avatar_stats.get(&1900002).copied().unwrap_or(1);
                let free = level < replay_config()["FREE_DIAMOND_SPEED_UP_BEFORE_LEVEL"];
                spend_diamonds(&mut home.avatar_stats, u32::from(!free))?;
            }
            _ => {
                ensure!(started, "obstacle clearing not started");
                award_home_xp(home, number(row, "ExpClear")?)?;
                self.drop_counter(home, "CounterForestCollect", 1)?;
                self.objects.remove(i);
            }
        }
        Ok(())
    }

    pub(super) fn tree(&mut self, home: &mut HomeData, kind: u32, f: &[Value]) -> Result<()> {
        ensure!(kind != 63, "tree revival requires a loaded player-farm visit");
        let i = self.position(int(f, 0)?)?;
        let id = self.objects[i].value["ID"].as_u64().unwrap() as u32;
        ensure!(
            id / 100000 == 62 || (id / 100000 == 148 && matches!(kind, 59 | 60)),
            "tree or gatherer target required"
        );
        let row = definition(id)?;
        match kind {
            60 if id / 100000 == 62 => {
                let tree = &self.objects[i].value;
                ensure!(tree["DestructionStarted"] != true, "tree removal already started");
                ensure!(fruit_trees::exhausted(tree)?, "tree is not exhausted");
                if let Some(tool) = row.get("Tool").filter(|tool| !tool.is_empty()) {
                    self.spend_item(home, crate::game::starter::resolve(tool)?.0, 1)?;
                }
                self.objects[i].value["DestructionStarted"] = json!(true);
            }
            60 => {
                ensure!(timers::remaining(&self.objects[i].state["Timer"]) == 0, "gatherer already started");
                self.objects[i].state["Timer"] = timers::new(duration(row)?);
                self.unknown("gatherer tool requirements and yield remain unresolved");
            }
            59 if id / 100000 == 62 => {
                let tree = &self.objects[i].value;
                let timer = tree["GrowTimer"].clone();
                ensure!(timers::remaining(&timer) > 0, "no running tree timer");
                self.generic_cost(home, fruit_trees::phase_row(tree)?, &timer)?;
                fruit_trees::ripen(&mut self.objects[i].value)?;
            }
            59 => {
                let timer = self.objects[i].state["Timer"].clone();
                ensure!(timers::remaining(&timer) > 0, "no running gatherer timer");
                self.generic_cost(home, row, &timer)?;
                self.objects[i].state["Timer"] = Value::Null;
                self.unknown("gatherer timer stored in replay metadata; client timer key unresolved");
            }
            61 => {
                ensure!(self.objects[i].value["DestructionStarted"] == true, "tree removal not started");
                award_home_xp(home, number(row, "ExpClear")?)?;
                self.drop_counter(home, "CounterForestCollect", 1)?;
                self.objects.remove(i);
            }
            62 => {
                let slot = usize::try_from(int(f, 1)?)?;
                let tree = &mut self.objects[i].value;
                ensure!(tree["DestructionStarted"] != true, "tree removal already started");
                ensure!(timers::remaining(&tree["GrowTimer"]) == 0, "fruit not ripe");
                ensure!(!fruit_trees::exhausted(tree)?, "tree exhausted");
                let fruit_row = fruit_trees::fruit_row(id)?;
                let (fruit, _) = crate::game::starter::resolve(&fruit_row["Name"])?;
                let slot = tree["Fruits"].get_mut(slot).filter(|v| **v == false)
                    .context("fruit slot out of range or already collected")?;
                ensure!(production::storage_room(home, fruit, 1)?, "silo full");
                *slot = json!(true);
                add(&mut home.avatar_stats, fruit, 1)?;
                award_home_xp(home, number(fruit_row, "ExpCollect")?)?;
                let counter = if row.get("IsFruit").is_some_and(|v| v.eq_ignore_ascii_case("true")) {
                    "FruitsPicked"
                } else {
                    "BerriesPicked"
                };
                bump(home, counter, 1)?;
                fruit_trees::advance_harvest(tree)?;
                if timers::remaining(&tree["GrowTimer"]) > 0 { boosters::start_tree_timer(tree, home)?; }
            }
            65 => {
                ensure!(feature_enabled("FruitTreeReviving", home)?, "tree revival disabled");
                let tree = &mut self.objects[i].value;
                ensure!(tree["RState"] == 0, "tree help already requested or used");
                tree["RState"] = json!(1);
                tree["HID"] = json!(self.clock.wrapping_mul(1000).wrapping_add(self.clock_tick) as i32);
            }
            66 => {
                let tree = &mut self.objects[i].value;
                ensure!(tree["RState"] == 2, "tree has not been helped");
                ensure!(tree["RH"].as_i64().unwrap_or(0) != 0 || tree["RL"].as_i64().unwrap_or(0) != 0, "tree helper missing");
                ensure!(tree["DestructionStarted"] != true, "tree removal already started");
                tree["RState"] = json!(3);
                tree["HID"] = json!(0);
                fruit_trees::start_growth(tree)?;
                boosters::start_tree_timer(tree, home)?;
                if feature_enabled("Gifting", home)? {
                    tree["GiftTimer"] = timers::new(replay_config()["GiftTimeSeconds"]);
                } else {
                    tree.as_object_mut().unwrap().remove("RH");
                    tree.as_object_mut().unwrap().remove("RL");
                }
            }
            _ => unreachable!(),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::tests::{run, schema};

    #[test]
    fn fruit_refills_offline_and_a_berry_can_only_be_picked_once() {
        let mut home = crate::game::starter::new_home().unwrap();
        let index = home.c["Objects"].as_array().unwrap().len();
        home.c["Objects"]
            .as_array_mut()
            .unwrap()
            .push(json!({"ID":6200003,"X":5,"Y":5,"Fruits":[false,false,false]}));
        let mut states = vec![json!({}); index + 1];
        states[index] = json!({"Timer": timers::new(60), "RefillFruits": true});
        home.replay_state["ObjectStates"] = json!(states);
        home.timer_saved_at_ms = Some(now_ms());
        let saved = home.timer_saved_at_ms.unwrap();
        let growing = elapsed_home(home.clone(), saved + 1000);
        assert_eq!(growing.c["Objects"][index]["Phase"], 1);
        assert!(growing.c["Objects"][index].get("Fruits").is_none());
        assert!(timers::remaining(&growing.c["Objects"][index]["GrowTimer"]) > 0);
        let mut home = elapsed_home(growing, saved + 60_060);
        assert_eq!(home.c["Objects"][index]["Fruits"], json!([false, false, false]));
        assert!(home.c["Objects"][index].get("GrowTimer").is_none());
        assert_eq!(home.replay_state["ObjectStates"][index], json!({}));
        let mut replay = Replay::new(&home).unwrap();
        let mut w = crate::protocol::stream::Writer::new();
        w.vint(20).vint(0).vint(2);
        for tick in [1, 2] {
            w.vint(62).vint(6200000).raw(&0u16.to_be_bytes()).vint(tick);
        }
        let body = w.into_bytes();
        let notes = replay.apply(&mut home, &EndClientTurn::parse(&body).unwrap(), &body);
        assert!(notes.iter().any(|note| note.contains("already collected")));
        let (berry, _) = crate::game::starter::resolve("Blackberry").unwrap();
        assert_eq!(home.avatar_stats[&berry], 1);
        assert_eq!(home.avatar_stats[&stat("BerriesPicked").unwrap()], 1);
        assert_eq!(
            home.c["Objects"][index]["Fruits"],
            json!([true, false, false])
        );
    }

    #[test]
    fn plant_harvest_exhaustion_and_accepted_help_survive_reload() {
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.insert(1900002, 15);
        home.avatar_stats.insert(1900000, 1000);
        home.avatar_stats.insert(1900001, 100);
        let mut replay = Replay::new(&home).unwrap();
        run(&mut replay, &mut home, 4, vec![json!(6200000), json!(-1), json!(2560), json!(2560), json!(false), json!(false), json!(1)]);
        let i = replay.position(6200000).unwrap();
        let tree = &replay.objects[i].value;
        assert_eq!(tree["GrowTimer"], timers::new(16 * 3600));
        assert!(tree.get("Fruits").is_none());
        assert!(replay.execute(&mut home, &schema(60, vec![json!(6200000), json!(1)])).is_err());
        assert!(replay.execute(&mut home, &schema(62, vec![json!(6200000), json!(0), json!(1)])).is_err());
        replay.save_objects(&mut home);
        let mut replay = Replay::new(&home).unwrap();
        for (phase, count) in [(0, 2), (1, 3), (2, 4)] {
            assert_eq!(replay.objects[i].value["Phase"], phase);
            let diamonds = home.avatar_stats[&1900001];
            run(&mut replay, &mut home, 59, vec![json!(6200000), json!(2)]);
            assert_eq!(home.avatar_stats[&1900001], diamonds - 13);
            assert_eq!(replay.objects[i].value["Fruits"], json!(vec![false; count]));
            for slot in 0..count {
                run(&mut replay, &mut home, 62, vec![json!(6200000), json!(slot), json!(3)]);
                replay.save_objects(&mut home);
                replay = Replay::new(&home).unwrap();
            }
        }
        let fruit = crate::game::starter::resolve("Apple").unwrap().0;
        assert_eq!(home.avatar_stats[&fruit], 9);
        assert_eq!(home.avatar_stats[&stat("FruitsPicked").unwrap()], 9);
        assert!(fruit_trees::exhausted(&replay.objects[i].value).unwrap());
        assert!(replay.objects[i].value.get("Fruits").is_none());
        run(&mut replay, &mut home, 65, vec![json!(6200000), json!(4)]);
        assert_eq!(replay.objects[i].value["RState"], 1);
        assert!(replay.execute(&mut home, &schema(63, vec![json!(6200000), json!(5)])).is_err());
        assert!(replay.execute(&mut home, &schema(66, vec![json!(6200000), json!(5)])).is_err());
        // A help notification from a real helper puts the owner's tree in state 2.
        replay.objects[i].value["RState"] = json!(2);
        replay.objects[i].value["RH"] = json!(0);
        replay.objects[i].value["RL"] = json!(42);
        replay.save_objects(&mut home);
        replay = Replay::new(&home).unwrap();
        run(&mut replay, &mut home, 66, vec![json!(6200000), json!(6)]);
        assert_eq!(replay.objects[i].value["RState"], 3);
        assert_eq!(replay.objects[i].value["HID"], 0);
        assert_eq!(replay.objects[i].value["Phase"], 2);
        assert_eq!(replay.objects[i].value["GiftTimer"], timers::new(60));
        replay.save_objects(&mut home);
        home.timer_saved_at_ms = Some(0);
        home = elapsed_home(home, 16 * 3600 * 1000);
        replay = Replay::new(&home).unwrap();
        assert!(replay.objects[i].value.get("GiftTimer").is_none());
        assert!(replay.objects[i].value.get("RL").is_none());
        for slot in 0..4 {
            run(&mut replay, &mut home, 62, vec![json!(6200000), json!(slot), json!(7)]);
        }
        assert_eq!(home.avatar_stats[&fruit], 13);
        assert!(fruit_trees::exhausted(&replay.objects[i].value).unwrap());
        assert!(replay.execute(&mut home, &schema(65, vec![json!(6200000), json!(8)])).is_err());
        assert!(replay.execute(&mut home, &schema(66, vec![json!(6200000), json!(8)])).is_err());
    }

    #[test]
    fn native_tree_slots_and_help_request_validate_without_charging() {
        let mut home = crate::game::starter::new_home().unwrap();
        home.clock = 1_700_000_000;
        home.avatar_stats.insert(1900002, 15);
        home.avatar_stats.insert(400001, 50);
        home.c["Objects"].as_array_mut().unwrap().push(json!({
            "ID":6200000,"Phase":0,"Fruits":[false, 0]
        }));
        let mut replay = Replay::new(&home).unwrap();
        let i = replay.position(6200000).unwrap();
        assert_eq!(replay.objects[i].value["Fruits"], json!([false,true]));
        let pick = schema(62, vec![json!(6200000), json!(0), json!(1)]);
        assert!(replay.execute(&mut home, &pick).unwrap_err().to_string().contains("silo full"));
        assert_eq!(replay.objects[i].value["Fruits"], json!([false,true]));
        replay.advance_to(90);
        run(&mut replay, &mut home, 65, vec![json!(6200000), json!(90)]);
        assert_eq!(replay.objects[i].value["RState"], 1);
        assert_eq!(replay.objects[i].value["HID"], 1_700_000_000u32.wrapping_mul(1000).wrapping_add(90) as i32);
        assert!(!fruit_trees::exhausted(&replay.objects[i].value).unwrap());
    }

    #[test]
    fn legacy_half_picked_slots_are_inverted_once() {
        let mut tree = json!({"ID":6200000,"Fruits":[false,true]});
        let mut state = json!({"Timer":null});
        fruit_trees::normalize_saved(&mut tree, &mut state);
        assert_eq!(tree["Fruits"], json!([true,false]));
        assert_eq!(tree["Phase"], 0);
        assert_eq!(state, json!({}));
        let migrated = tree.clone();
        fruit_trees::normalize_saved(&mut tree, &mut state);
        assert_eq!(tree, migrated);
    }

    fn forest_obstacle(state: &Replay) -> (usize, u32, u32) {
        let i = state
            .objects
            .iter()
            .position(|o| {
                o.instance / 100000 == 5
                    && definition(o.value["ID"].as_u64().unwrap() as u32)
                        .unwrap()
                        .get("Tool")
                        .is_some_and(|t| !t.is_empty())
            })
            .unwrap();
        let row = definition(state.objects[i].value["ID"].as_u64().unwrap() as u32).unwrap();
        let tool = crate::game::starter::resolve(&row["Tool"]).unwrap().0;
        (i, state.objects[i].instance, tool)
    }

    #[test]
    fn forest_start_is_saved_in_the_object_and_survives_reload() {
        let mut home = crate::game::starter::new_home().unwrap();
        let mut state = Replay::new(&home).unwrap();
        let (i, instance, tool) = forest_obstacle(&state);
        home.avatar_stats.insert(tool, 2);
        let collect = schema(20, vec![json!(instance), json!(1)]);
        assert!(state.execute(&mut home, &collect).is_err());
        run(&mut state, &mut home, 18, vec![json!(instance), json!(2)]);
        assert_eq!(home.avatar_stats[&tool], 1);
        assert_eq!(state.objects[i].value["DestructionStarted"], json!(true));
        assert!(state.objects[i].value.get("DestructionTimer").is_none());
        assert!(state
            .execute(&mut home, &schema(18, vec![json!(instance), json!(3)]))
            .is_err());
        // Reconnect: the flag is in the farm JSON the client loads.
        state.save_objects(&mut home);
        let mut state = Replay::new(&home).unwrap();
        run(&mut state, &mut home, 20, vec![json!(instance), json!(4)]);
        assert!(!state.objects.iter().any(|o| o.instance == instance));
        assert_eq!(home.avatar_stats[&tool], 1);
        assert!(state.execute(&mut home, &collect).is_err());
    }

    #[test]
    fn forest_start_kept_in_older_replay_state_still_collects() {
        let mut home = crate::game::starter::new_home().unwrap();
        let mut state = Replay::new(&home).unwrap();
        let (i, instance, _) = forest_obstacle(&state);
        state.objects[i].state = json!({"Started": true});
        run(&mut state, &mut home, 20, vec![json!(instance), json!(1)]);
        assert!(!state.objects.iter().any(|o| o.instance == instance));
    }

    #[test]
    fn forest_instant_clear_needs_a_start_and_costs_one_diamond_from_level_three() {
        for (level, cost) in [(2, 0), (5, 1)] {
            let mut home = crate::game::starter::new_home().unwrap();
            let mut state = Replay::new(&home).unwrap();
            let (_, instance, tool) = forest_obstacle(&state);
            home.avatar_stats.insert(tool, 1);
            home.avatar_stats.insert(1900002, level);
            home.avatar_stats.insert(1900015, 0);
            home.avatar_stats.insert(1900001, 3);
            let instant = schema(19, vec![json!(instance), json!(1)]);
            assert!(state.execute(&mut home, &instant).is_err());
            run(&mut state, &mut home, 18, vec![json!(instance), json!(2)]);
            run(&mut state, &mut home, 19, vec![json!(instance), json!(3)]);
            assert_eq!(home.avatar_stats[&tool], 0);
            assert_eq!(home.avatar_stats[&1900001], 3 - cost);
            run(&mut state, &mut home, 20, vec![json!(instance), json!(4)]);
            assert!(!state.objects.iter().any(|o| o.instance == instance));
        }
    }

    #[test]
    fn forest_collect_counts_toward_a_bonus_drop_that_can_cover_a_tool() {
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.insert(1900002, 5);
        let clicks = number(level_row(5).unwrap(), "EventCounterClicks").unwrap();
        assert!(clicks > 0);
        let counter = stat("CounterForestCollect").unwrap();
        let mut state = Replay::new(&home).unwrap();
        let obstacles: Vec<(u32, u32)> = state
            .objects
            .iter()
            .filter(|o| o.instance / 100000 == 5)
            .filter_map(|o| {
                let row = definition(o.value["ID"].as_u64().unwrap() as u32).unwrap();
                let tool = row.get("Tool").filter(|t| !t.is_empty())?;
                Some((o.instance, crate::game::starter::resolve(tool).unwrap().0))
            })
            .take(4)
            .collect();
        assert_eq!(obstacles.len(), 4);
        let clear = |state: &mut Replay, home: &mut HomeData, (instance, tool): (u32, u32)| {
            home.avatar_stats.insert(tool, 1);
            run(state, home, 18, vec![json!(instance), json!(1)]);
            run(state, home, 20, vec![json!(instance), json!(2)]);
        };
        // Below the threshold the counter only goes up.
        home.avatar_stats.insert(counter, clicks - 1);
        clear(&mut state, &mut home, obstacles[0]);
        assert_eq!(home.avatar_stats[&counter], clicks);
        assert!(state.extra["PendingDrops"].is_null());
        // At the threshold the client drops an item and resets the counter.
        clear(&mut state, &mut home, obstacles[1]);
        assert_eq!(home.avatar_stats[&counter], 0);
        assert_eq!(state.extra["PendingDrops"], json!(1));
        // A start without the tool is explained by that drop, once.
        let (third, third_tool) = obstacles[2];
        home.avatar_stats.insert(third_tool, 0);
        run(&mut state, &mut home, 18, vec![json!(third), json!(3)]);
        assert_eq!(home.avatar_stats[&third_tool], 0);
        assert_eq!(state.extra["PendingDrops"], json!(0));
        let (fourth, fourth_tool) = obstacles[3];
        home.avatar_stats.insert(fourth_tool, 0);
        assert!(state
            .execute(&mut home, &schema(18, vec![json!(fourth), json!(4)]))
            .is_err());
    }

    fn full_counter(name: &str, level: u32) -> (HomeData, Replay, u32) {
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.insert(1900002, level);
        let id = stat(name).unwrap();
        home.avatar_stats.insert(id, number(level_row(level).unwrap(), "EventCounterClicks").unwrap());
        let replay = Replay::new(&home).unwrap().for_account(9);
        (home, replay, id)
    }

    #[test]
    fn bonus_drops_match_client_draws_and_wait_for_the_checksum() {
        // RNG words around the draw, and the item, as computed by the client.
        for (counter, level, before, after, item) in [
            ("CounterAnimalCollect", 9, 0xfa42653eu32, 0x6a55b7ccu32, 2200000),
            ("CounterFieldCollect", 10, 0x2ba04bd2, 0x79994d5f, 2200002),
            ("CounterFieldCollect", 11, 0x7cc10552, 0xd1060787, 3800004),
            ("CounterAnimalCollect", 12, 0x2e404962, 0xcaef4054, 2200002),
        ] {
            let (mut home, mut replay, id) = full_counter(counter, level);
            for world in &mut replay.worlds {
                world.rng.state = before as i32;
            }
            replay.drop_counter(&mut home, counter, 1).unwrap();
            assert!(replay.worlds.iter().all(|world| world.rng.state as u32 == after && world.rng.draws == 1));
            assert_eq!(replay.turn_drops, [item]);
            assert_eq!(home.avatar_stats[&id], 0);
            assert_eq!(home.avatar_stats[&stat("DailyEventCountToday").unwrap()], 1);
            assert_eq!(replay.extra["PendingDrops"], 1);
            let held = |home: &HomeData| home.avatar_stats.get(&item).copied().unwrap_or(0);
            let start = held(&home);

            let (mut other_home, mut other) = (home.clone(), replay.clone());
            other.settle_drops(&mut other_home, false).unwrap();
            assert_eq!(held(&other_home), start);
            assert_eq!(other.extra["PendingDrops"], 1);
            other.settle_drops(&mut other_home, true).unwrap();
            assert_eq!(held(&other_home), start);

            replay.settle_drops(&mut home, true).unwrap();
            assert_eq!(held(&home), start + 1);
            assert_eq!(replay.extra["PendingDrops"], 0);
            assert_eq!(home.replay_state["PendingDrops"], 0);
        }
    }

    #[test]
    fn a_drop_spent_in_its_own_turn_is_not_credited_twice() {
        let (mut home, mut replay, _) = full_counter("CounterAnimalCollect", 9);
        for world in &mut replay.worlds {
            world.rng.state = 0xfa42653eu32 as i32;
        }
        home.avatar_stats.insert(2200000, 0);
        replay.drop_counter(&mut home, "CounterAnimalCollect", 1).unwrap();
        replay.spend_item(&mut home, 2200000, 1).unwrap();
        replay.settle_drops(&mut home, true).unwrap();
        assert_eq!(home.avatar_stats[&2200000], 0);
        assert_eq!(replay.extra["PendingDrops"], 0);
    }

    #[test]
    fn blocked_drops_still_draw_and_keep_the_counter() {
        let counter = "CounterAnimalCollect";
        for full_barn in [true, false] {
            let (mut home, mut replay, id) = full_counter(counter, 9);
            let clicks = home.avatar_stats[&id];
            if full_barn {
                home.avatar_stats.insert(1500000, 100_000);
            } else {
                let limit = number(level_row(9).unwrap(), "MaxEvents").unwrap();
                home.avatar_stats.insert(stat("DailyEventCountToday").unwrap(), limit);
            }
            replay.drop_counter(&mut home, counter, 1).unwrap();
            assert!(replay.worlds.iter().all(|world| world.rng.draws == 1));
            assert_eq!(home.avatar_stats[&id], clicks);
            assert!(replay.turn_drops.is_empty());
            assert!(replay.extra["PendingDrops"].is_null());
        }
    }

    #[test]
    fn products_check_for_drops_without_raising_the_counter() {
        let counter = "CounterProcessingBuildingCollect";
        let (mut home, mut replay, id) = full_counter(counter, 9);
        replay.drop_counter(&mut home, counter, 0).unwrap();
        assert_eq!(replay.turn_drops.len(), 1);
        assert_eq!(home.avatar_stats[&id], 0);
        replay.drop_counter(&mut home, counter, 0).unwrap();
        assert_eq!(home.avatar_stats[&id], 0);
        assert!(replay.worlds.iter().all(|world| world.rng.draws == 1));
    }

    #[test]
    fn drop_weights_follow_the_avatar_group_and_unlocks() {
        let weights = |avatar, level| drop_weights(avatar, level).unwrap();
        assert_eq!(weights(0, 22), weights(27, 22));
        assert_ne!(weights(0, 22), weights(9, 22));
        assert_eq!(weights(0, 21).len() + 3, weights(0, 22).len());
    }

    #[test]
    fn dead_tree_removal_spends_the_tool_on_start_and_grants_xp_on_finish() {
        let mut home = crate::game::starter::new_home().unwrap();
        home.c["Objects"]
            .as_array_mut()
            .unwrap()
            .push(json!({"ID":6200000,"X":5,"Y":5,"Phase":2}));
        let mut state = Replay::new(&home).unwrap();
        let tree = state.objects.iter().position(|o| o.instance == 6200000).unwrap();
        let row = definition(6200000).unwrap();
        let tool = crate::game::starter::resolve(&row["Tool"]).unwrap().0;
        home.avatar_stats.insert(tool, 1);
        home.avatar_stats.insert(1900003, 0);
        let finish = schema(61, vec![json!(6200000), json!(1)]);
        assert!(state.execute(&mut home, &finish).is_err());
        run(&mut state, &mut home, 60, vec![json!(6200000), json!(2)]);
        assert_eq!(home.avatar_stats[&tool], 0);
        assert_eq!(state.objects[tree].value["DestructionStarted"], json!(true));
        run(&mut state, &mut home, 61, vec![json!(6200000), json!(3)]);
        assert!(!state.objects.iter().any(|o| o.instance == 6200000));
        assert_eq!(home.avatar_stats[&1900003], number(row, "ExpClear").unwrap());
    }

    #[test]
    fn _forest_tool_timer_collect_once_and_shop_base_sale() {
        let mut home = crate::game::starter::new_home().unwrap();
        let mut state = Replay::new(&home).unwrap();
        let i = state
            .objects
            .iter()
            .position(|o| {
                o.instance / 100000 == 5
                    && definition(o.value["ID"].as_u64().unwrap() as u32)
                        .unwrap()
                        .get("Tool")
                        .is_some()
            })
            .unwrap();
        let instance = state.objects[i].instance;
        let data = state.objects[i].value["ID"].as_u64().unwrap() as u32;
        let row = definition(data).unwrap();
        let tool = crate::game::starter::resolve(&row["Tool"]).unwrap().0;
        home.avatar_stats.insert(tool, 2);
        home.avatar_stats.insert(1900002, 5);
        home.avatar_stats.insert(1900003, 0);
        run(&mut state, &mut home, 18, vec![json!(instance), json!(1)]);
        assert_eq!(home.avatar_stats[&tool], 1);
        // R43: collectable straight after command 18, with no server countdown.
        run(&mut state, &mut home, 20, vec![json!(instance), json!(2)]);
        assert_eq!(
            home.avatar_stats[&1900003],
            number(row, "ExpClear").unwrap()
        );
        assert!(!state.objects.iter().any(|o| o.instance == instance));
        assert_eq!(home.avatar_stats[&stat("CounterForestCollect").unwrap()], 1);
        home.avatar_stats.insert(1900002, 7);
        home.avatar_stats.insert(400001, 10);
        run(
            &mut state,
            &mut home,
            32,
            vec![
                json!(0),
                json!(400001),
                json!(3),
                json!(10),
                json!(false),
                json!(true),
                json!(3),
            ],
        );
        assert_eq!(home.avatar_stats[&400001], 7);
        let before = home.avatar_stats[&1900000];
        assert!(super::super::market::purchase(&mut home, &crate::protocol::messages::GregPurchaseRequest {
            stand: 0, item: 400001, quantity: 3, price: 10,
        }).unwrap());
        run(&mut state, &mut home, 31, vec![json!(0), json!(4)]);
        assert_eq!(home.avatar_stats[&1900000], before + 10);
        assert!(!home.avatar_stats.contains_key(&1900131));
    }
}
