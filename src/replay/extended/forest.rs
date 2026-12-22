//! Forest obstacles (commands 18-20) and fruit/dead trees (59-63).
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
                award_xp(&mut home.avatar_stats, number(row, "ExpClear")?)?;
                self.drop_counter(home, "CounterForestCollect", 1)?;
                self.objects.remove(i);
            }
        }
        Ok(())
    }

    pub(super) fn tree(&mut self, home: &mut HomeData, kind: u32, f: &[Value]) -> Result<()> {
        let i = self.position(f[0].as_i64().context("tree id missing")? as i32)?;
        let id = self.objects[i].value["ID"].as_u64().unwrap() as u32;
        ensure!(
            id / 100000 == 62 || (id / 100000 == 148 && matches!(kind, 59 | 60)),
            "tree or gatherer target required"
        );
        let row = definition(id)?;
        match kind {
            // On a fruit tree, command 60 starts removing a dead tree
            // (0x254d90): it spends the tree's Tool and sets the saved
            // `DestructionStarted` flag. Command 61 finishes the removal.
            60 if id / 100000 == 62 => {
                ensure!(
                    self.objects[i].value["DestructionStarted"] != true,
                    "tree removal already started"
                );
                if let Some(tool) = row.get("Tool").filter(|tool| !tool.is_empty()) {
                    self.spend_item(home, crate::game::starter::resolve(tool)?.0, 1)?;
                }
                self.objects[i].value["DestructionStarted"] = json!(true);
                self.unknown("tree death is not modelled; removal start not checked against it");
            }
            60 => {
                ensure!(
                    timers::remaining(&self.objects[i].state["Timer"]) == 0,
                    "gatherer already started"
                );
                self.objects[i].state["Timer"] = timers::new(duration(row)?);
                self.unknown("gatherer tool requirements and yield remain unresolved");
            }
            59 => {
                let timer = self.objects[i].state["Timer"].clone();
                ensure!(
                    timers::remaining(&timer) > 0,
                    "no running tree or gatherer timer"
                );
                self.generic_cost(home, row, &timer)?;
                let object = &mut self.objects[i];
                object.state["Timer"] = Value::Null;
                timers::advance_state(&mut object.value, &mut object.state, 0);
            }
            61 => {
                ensure!(
                    self.objects[i].value["DestructionStarted"] == true,
                    "tree removal not started"
                );
                award_xp(&mut home.avatar_stats, number(row, "ExpClear")?)?;
                self.drop_counter(home, "CounterForestCollect", 1)?;
                self.objects.remove(i);
            }
            62 => {
                let slot = f[1].as_u64().context("fruit slot missing")? as usize;
                ensure!(
                    timers::remaining(&self.objects[i].state["Timer"]) == 0,
                    "fruit not ripe"
                );
                ensure!(id / 100000 == 62, "fruit tree required");
                let tree = row.get("Name").context("tree name missing")?;
                let fruit_row = tables()["fruits"]
                    .iter()
                    .find(|r| r.get("ProcessingBuilding") == Some(tree))
                    .context("no fruit matches tree")?;
                let (fruit, _) = crate::game::starter::resolve(&fruit_row["Name"])?;
                let object = &mut self.objects[i];
                let slots = if object.value["Fruits"].is_array() {
                    &mut object.value["Fruits"]
                } else {
                    if object.state["FruitSlots"].is_null() {
                        object.state["FruitSlots"] =
                            json!(vec![true; number(row, "FruitCount")? as usize]);
                    }
                    &mut object.state["FruitSlots"]
                };
                let slot = slots
                    .get_mut(slot)
                    .filter(|v| **v == true)
                    .context("fruit slot out of range or already collected")?;
                *slot = json!(false);
                add(&mut home.avatar_stats, fruit, 1)?;
                award_xp(&mut home.avatar_stats, number(fruit_row, "ExpCollect")?)?;
                let counter = if row
                    .get("IsFruit")
                    .is_some_and(|v| v.eq_ignore_ascii_case("true"))
                {
                    "FruitsPicked"
                } else {
                    "BerriesPicked"
                };
                bump(home, counter, 1)?;
            }
            63 => {
                if self.objects[i].state["Revived"] == true {
                    return Ok(());
                }
                bump(home, "FruitTreesRevived", 1)?;
                self.objects[i].state["Revived"] = json!(true);
                self.unknown("tree revival counted; XP and revive/help cost unknown");
            }
            _ => {}
        }
        if kind == 59 || (kind == 60 && id / 100000 == 148) {
            self.unknown("tree timer stored in replay metadata; client timer key unresolved");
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
        let mut replay = Replay::new(&home).unwrap();
        let tree = replay.objects.iter().position(|o| o.instance == 6200000).unwrap();
        replay.objects[tree].state["Timer"] = timers::new(60);
        replay.objects[tree].state["RefillFruits"] = json!(true);
        replay.save_objects(&mut home);
        home.timer_saved_at_ms = Some(now_ms());
        assert_eq!(
            home.c["Objects"][index]["Fruits"],
            json!([false, false, false])
        );
        let now = home.timer_saved_at_ms.unwrap() + 2 * 24 * 60 * 60 * 1000;
        let mut home = elapsed_home(home, now);
        assert_eq!(
            home.c["Objects"][index]["Fruits"],
            json!([true, true, true])
        );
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
            json!([false, true, true])
        );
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
            .push(json!({"ID":6200000,"X":5,"Y":5}));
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
        assert_eq!(home.avatar_stats[&1900000], before);
        assert_eq!(home.avatar_stats[&1900131], 10);
    }
}
