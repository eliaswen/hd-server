use super::*;

#[test]
fn collecting_reward_does_not_stop_travel_or_pay_again() {
    let mut home = farm(5);
    home.replay_state["OrderReward"] = json!({"Cash":12,"Exp":7});
    home.replay_state["TruckTravel"] = json!(FULL_TRAVEL);
    let cash = home.avatar_stats[&1900000];
    let mut replay = Replay::new(&home).unwrap();
    replay.sync_truck().unwrap();
    replay.advance_to(441);
    replay.collect_order_reward(&mut home).unwrap();
    assert_eq!(home.avatar_stats[&1900000], cash + 12);
    assert_eq!(replay.extra["TruckTravel"], RETURN_TRAVEL);
    let truck = replay.objects.iter().find(|o| o.value["ID"] == 200000).unwrap();
    assert_eq!(truck.value["State"], 3);
    assert!(truck.value.get("Cash").is_none());
    let paid = home.avatar_stats.clone();
    replay.advance_to(1017);
    replay.collect_order_reward(&mut home).unwrap();
    assert_eq!(home.avatar_stats, paid);
    replay.save_objects(&mut home);
    finish_timers(&mut home);
    assert_eq!(home.replay_state["TruckTravel"], 0);
}

#[test]
fn truck_travel_uses_30_hz_ticks_and_keeps_rewards_on_arrival() {
    let mut home = farm(5);
    home.replay_state["OrderReward"] = json!({"Cash":12,"Exp":7});
    home.replay_state["TruckTravel"] = json!(FULL_TRAVEL);
    let mut replay = Replay::new(&home).unwrap();
    replay.sync_truck().unwrap();
    let truck_state = |r: &Replay| r.objects.iter().find(|o| o.value["ID"] == 200000).unwrap().value["State"].clone();
    replay.advance_to(440);
    assert_eq!(truck_state(&replay), 2);
    replay.advance_to(441);
    assert_eq!(truck_state(&replay), 3);
    replay.advance_to(1016);
    assert_eq!(truck_state(&replay), 3);
    replay.advance_to(1017);
    assert_eq!(truck_state(&replay), 1);
    assert_eq!(replay.extra["OrderReward"], json!({"Cash":12,"Exp":7}));
    assert_eq!(replay.extra["TruckTravel"], 0);
}

#[test]
fn truck_reconnect_restarts_return_only_while_trip_is_active() {
    let mut home = farm(5);
    home.replay_state["OrderReward"] = json!({"Cash":12,"Exp":7});
    home.replay_state["TruckTravel"] = json!(FULL_TRAVEL);
    home.timer_saved_at_ms = Some(1000);
    let stats = home.avatar_stats.clone();
    let mut replay = Replay::new(&home).unwrap();
    replay.sync_truck().unwrap();
    replay.save_objects(&mut home);
    let saved: HomeData = serde_json::from_slice(&serde_json::to_vec(&home).unwrap()).unwrap();
    let active = prepare(elapsed_home(saved.clone(), 2000)).unwrap();
    assert_eq!(active.replay_state["TruckTravel"], RETURN_TRAVEL);
    let truck = |h: &HomeData| h.c["Objects"].as_array().unwrap().iter().find(|o| o["ID"] == 200000).unwrap().clone();
    assert_eq!(truck(&active)["State"], 3);
    let returned = prepare(elapsed_home(saved, 35_000)).unwrap();
    assert_eq!(returned.replay_state["TruckTravel"], 0);
    assert_eq!(truck(&returned)["State"], 1);
    assert_eq!(truck(&returned)["Cash"], 12);
    assert_eq!(returned.avatar_stats, stats);
    // A legacy pending payout has no travel clock: keep it parked.
    let mut legacy = returned;
    legacy.replay_state.as_object_mut().unwrap().remove("TruckTravel");
    assert_eq!(truck(&prepare(legacy).unwrap())["State"], 1);
}

#[test]
fn empty_order_slots_never_send_null_timer() {
    // Null Timer + no Datas/Amounts segfaults the client's order reader.
    let check = |home: &HomeData| {
        let board = home.c["Objects"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["ID"] == 3200000)
            .unwrap();
        for order in board["Orders"].as_array().unwrap() {
            assert!(active(order) || order["Timer"].is_object(), "{order}");
        }
    };
    let fresh = prepare(crate::game::starter::new_home().unwrap()).unwrap();
    check(&fresh);
    // Saved homes written by the buggy server are repaired on send.
    let mut legacy = fresh.clone();
    for o in legacy.c["Objects"].as_array_mut().unwrap() {
        if o["ID"] == 3200000 {
            o["Orders"] = json!(vec![json!({"Lvl":3,"Timer":null}); 9]);
        }
    }
    check(&prepare(legacy).unwrap());
}

fn apply(
    replay: &mut Replay,
    home: &mut HomeData,
    tick: u32,
    commands: &[Vec<u32>],
) -> Vec<ReplayNote> {
    let bytes = crate::replay::tests::turn(tick, commands);
    replay.apply(home, &EndClientTurn::parse(&bytes).unwrap(), &bytes)
}

fn board(home: &HomeData) -> &Value {
    home.c["Objects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["ID"] == 3200000)
        .unwrap()
}

fn farm(level: u32) -> HomeData {
    let mut home = crate::game::starter::new_home().unwrap();
    home.avatar_stats.insert(1900002, level);
    prepare(home).unwrap()
}

#[test]
fn mark_orders_seen_clears_generated_flags_and_persists() {
    let mut home = farm(10);
    home.avatar_stats.insert(1900070, 18000); // Running tool-offer cooldown.
    let mut expected = board(&home).clone();
    let slots = expected["Orders"].as_array_mut().unwrap();
    assert!(slots.iter().filter(|order| active(order)).count() > 1);
    for order in slots.iter_mut().filter(|order| active(order)) {
        assert_eq!(order["New"], true);
        order.as_object_mut().unwrap().remove("New");
    }
    let mut stats = home.avatar_stats.clone();
    let mut replay = Replay::new(&home).unwrap();
    let invalid = apply(&mut replay, &mut home, 0, &[vec![26, 400000, 0]]);
    assert_eq!(invalid.len(), 1);
    assert!(invalid[0].contains("requires an order board"));
    assert_ne!(board(&home), &expected);
    assert!(apply(&mut replay, &mut home, 0, &[vec![26, 3200000, 0]]).is_empty());
    assert_eq!(board(&home), &expected);
    assert_eq!(home.avatar_stats, stats);

    let saved: HomeData = serde_json::from_slice(&serde_json::to_vec(&home).unwrap()).unwrap();
    let mut home = prepare(saved).unwrap();
    assert_eq!(board(&home), &expected);
    let mut replay = Replay::new(&home).unwrap();
    assert!(apply(&mut replay, &mut home, 1, &[vec![26, 3200000, 1]]).is_empty());
    assert_eq!(board(&home), &expected);
    stats.insert(1900070, 18000);
    assert_eq!(home.avatar_stats, stats);
}

#[test]
fn mark_orders_seen_includes_order_ready_at_command_tick() {
    let mut home = farm(10);
    let mut replay = Replay::new(&home).unwrap();
    assert!(apply(&mut replay, &mut home, 0, &[vec![27, 0, 0]]).is_empty());
    assert!(!active(&board(&home)["Orders"][0]));

    // Compare an ordinary timer-only refill with opening the board at expiry.
    let mut expected = home.clone();
    let mut expected_replay = replay.clone();
    assert!(apply(&mut expected_replay, &mut expected, 12726, &[]).is_empty());
    assert_eq!(board(&expected)["Orders"][0]["New"], true);
    let mut expected_board = board(&expected).clone();
    for order in expected_board["Orders"].as_array_mut().unwrap() {
        order.as_object_mut().unwrap().remove("New");
    }

    assert!(apply(&mut replay, &mut home, 12726, &[vec![26, 3200000, 12726]]).is_empty());
    assert_eq!(board(&home), &expected_board);
    assert_eq!(home.avatar_stats, expected.avatar_stats);
    assert_eq!(home.predefined_orders, expected.predefined_orders);
    assert_eq!(home.special_order_slots, expected.special_order_slots);
}

#[test]
fn _trash_uses_order_level_and_preserves_seed_until_timer_finishes() {
    let mut home = farm(10);
    home.avatar_stats.insert(1900070, 18000); // Running tool-offer cooldown.
    home.avatar_stats.insert(1900002, 11); // The order itself is still level 10.
    let mut replay = Replay::new(&home).unwrap();
    let seed = board(&home)["Seed"].clone();
    let mut stats = home.avatar_stats.clone();
    assert!(apply(&mut replay, &mut home, 0, &[vec![27, 0, 0]]).is_empty());
    assert_eq!(
        board(&home)["Orders"][0],
        json!({"Lvl":10,"Timer":{"StartSeconds":420,"TicksLeft":6363}})
    );
    assert_eq!(board(&home)["Seed"], seed);
    assert_eq!(home.avatar_stats, stats);
    let saved = home.clone();
    let offline = elapsed_home(saved.clone(), saved.timer_saved_at_ms.unwrap() + 420_000);
    assert!(active(&board(&prepare(offline).unwrap())["Orders"][0]));
    assert!(apply(&mut replay, &mut home, 12725, &[]).is_empty());
    assert!(!active(&board(&home)["Orders"][0]));
    assert_eq!(board(&home)["Seed"], seed);
    assert!(apply(&mut replay, &mut home, 12726, &[]).is_empty());
    assert!(active(&board(&home)["Orders"][0]));
    assert_eq!(board(&home)["Orders"][0]["Lvl"], 11);
    assert_ne!(board(&home)["Seed"], seed);
    stats.insert(1900070, 18000 - 12726 / 2);
    assert_eq!(home.avatar_stats, stats);
}

#[test]
fn _speed_up_cost_refills_and_failure_keeps_timer() {
    let mut home = farm(10);
    home.avatar_stats.insert(1900001, 10);
    let mut replay = Replay::new(&home).unwrap();
    assert!(apply(&mut replay, &mut home, 0, &[vec![27, 0, 0]]).is_empty());
    assert!(apply(&mut replay, &mut home, 6300, &[]).is_empty());
    let seed = board(&home)["Seed"].clone();
    assert!(apply(&mut replay, &mut home, 6301, &[vec![29, 0, 6301]]).is_empty());
    assert_eq!(home.avatar_stats[&1900001], 8);
    assert!(active(&board(&home)["Orders"][0]));
    assert_ne!(board(&home)["Seed"], seed);
    assert!(apply(&mut replay, &mut home, 6302, &[vec![27, 0, 6302]]).is_empty());
    home.avatar_stats.insert(1900001, 0);
    home.avatar_stats.insert(1900015, 0);
    let before = board(&home).clone();
    let notes = apply(
        &mut replay,
        &mut home,
        6302,
        &[vec![29, 0, 6302], vec![2, 400000, 6302]],
    );
    assert_eq!(notes.len(), 1);
    assert!(notes[0].contains("insufficient diamonds"));
    assert_eq!(board(&home), &before);
    assert_eq!(home.avatar_stats[&400001], 2); // Later harvest still executes.
}

#[test]
fn _acknowledgement_has_no_rewards_and_visitor_is_explicitly_unmodeled() {
    let mut home = farm(4);
    let mut replay = Replay::new(&home).unwrap();
    let stats = home.avatar_stats.clone();
    // Cmd 33 encodes its level as BE16, not a VInt.
    assert!(apply(&mut replay, &mut home, 1, &[vec![33, 0, 4, 1]])
        .iter()
        .any(|n| n.contains("known effects applied")));
    assert!(home.order_board_unlocked);
    assert_eq!(crate::replay::tests::without_offer_stats(&home.avatar_stats), stats);
    assert_eq!(prepare(home.clone()).unwrap(), home);
    assert!(!apply(&mut replay, &mut home, 2, &[vec![33, 0, 5, 2]]).is_empty());
    let notes = apply(&mut replay, &mut home, 3, &[vec![40, 4900000, 3]]);
    assert!(!notes.is_empty());
    assert!(notes[0].contains("complete visitor deal"));
    assert!(notes[0].contains("4900000"));
    assert_eq!(crate::replay::tests::without_offer_stats(&home.avatar_stats), stats);
    assert!(apply(&mut replay, &mut home, 4, &[vec![2, 400000, 4]]).is_empty());
    assert_eq!(home.avatar_stats[&400001], 2);
}

#[test]
fn signed_rng_zero_and_nonpositive_bounds() {
    let mut r = LogicRandom(0);
    assert_eq!(r.rand(0), 0);
    assert_eq!(r.0, 0);
    assert_eq!(r.rand(-1), 0);
    assert_eq!(r.0, 0);
    // First zero-seed step starts from -1 and uses SAR, not SHR.
    assert_eq!(r.rand(100), 83);
    assert_eq!(r.0, 253983);
}

#[test]
fn ready_slot_timer_and_special_limit_are_tracked() {
    assert_eq!(resources().len(), 608);
    assert_eq!(
        resources()
            .iter()
            .filter(|r| !excluded(r.kind) && r.id != 400000)
            .count(),
        229
    );
    let mut home = crate::game::starter::new_home().unwrap();
    home.avatar_stats.insert(1900002, 4);
    let mut home = prepare(home).unwrap();
    let board = home.c["Objects"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|o| o["ID"] == 3200000)
        .unwrap();
    board["Orders"][0] = json!({"Lvl":4,"Timer":timers::new(1)});
    let mut replay = Replay::new(&home).unwrap();
    let bytes = crate::replay::tests::turn(30, &[]);
    assert!(replay
        .apply(&mut home, &EndClientTurn::parse(&bytes).unwrap(), &bytes)
        .is_empty());
    assert_eq!(home.predefined_orders, 3); // Completed timer generates B.
    let mut home = crate::game::starter::new_home().unwrap();
    home.avatar_stats.insert(1900002, 60);
    home.predefined_orders = 127;
    let home = prepare(home).unwrap();
    assert!(
        home.special_order_slots.len()
            <= number(level_row(60).unwrap(), "SpecialOrderMaxCount").unwrap() as usize
    );
    assert_eq!(prepare(home.clone()).unwrap(), home);
}

#[test]
fn first_turn_preserves_snapshot_bits_and_level_up_fills_board() {
    let mut stored = crate::game::starter::new_home().unwrap();
    stored.avatar_stats.insert(1900002, 4);
    let sent = prepare(stored.clone()).unwrap();
    assert_eq!(sent.predefined_orders, 1);
    assert_eq!(stored.predefined_orders, 0);
    let mut replay = Replay::new(&sent).unwrap();
    let bytes = crate::replay::tests::turn(1, &[]);
    assert!(replay
        .apply(&mut stored, &EndClientTurn::parse(&bytes).unwrap(), &bytes)
        .is_empty());
    assert_eq!(stored.predefined_orders, 1);
    assert_eq!(stored.c, sent.c);
    // A fresh level-3 world generates no orders, then fills when it hits 4.
    let mut home = crate::game::starter::new_home().unwrap();
    home.avatar_stats.insert(1900002, 3);
    home.avatar_stats.insert(1900003, 13);
    let mut home = prepare(home).unwrap();
    let mut replay = Replay::new(&home).unwrap();
    let bytes = crate::replay::tests::turn(1, &[vec![2, 400000, 1]]);
    assert!(replay
        .apply(&mut home, &EndClientTurn::parse(&bytes).unwrap(), &bytes)
        .is_empty());
    assert_eq!(home.avatar_stats[&1900002], 4);
    assert_eq!(home.predefined_orders, 1);
}

#[test]
fn receivers_are_saved_as_global_ids_and_old_indices_migrate() {
    let mut home = crate::game::starter::new_home().unwrap();
    home.avatar_stats.insert(1900002, 10);
    let home = prepare(home).unwrap();
    let receivers: Vec<u64> = board(&home)["Orders"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|o| o["Receiver"].as_u64())
        .collect();
    assert!(!receivers.is_empty());
    assert!(receivers.iter().all(|&r| (3_400_000..3_400_010).contains(&r)));
    let mut old = home.clone();
    for o in old.c["Objects"].as_array_mut().unwrap() {
        if o["ID"] == 3200000 {
            o["Orders"][0]["Receiver"] = json!(7);
        }
    }
    assert_eq!(board(&prepare(old).unwrap())["Orders"][0]["Receiver"], 3_400_007);
}

#[test]
fn complete_refill_persist_and_collect_never_pay_twice() {
    let mut home = crate::game::starter::new_home().unwrap();
    home.avatar_stats.insert(1900002, 4);
    let mut home = prepare(home).unwrap();
    let board = home.c["Objects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["ID"] == 3200000)
        .unwrap()
        .clone();
    let order = board["Orders"][0].clone();
    for (id, amount) in order["Datas"]
        .as_array()
        .unwrap()
        .iter()
        .zip(order["Amounts"].as_array().unwrap())
    {
        home.avatar_stats.insert(
            id.as_u64().unwrap() as u32,
            amount.as_u64().unwrap() as u32 + 10,
        );
    }
    let mut state = Replay::new(&home).unwrap();
    let cash = home.avatar_stats.get(&1900000).copied().unwrap_or(0);
    let mut expected = home.avatar_stats.clone();
    award_xp(&mut expected, order["Exp"].as_u64().unwrap() as u32).unwrap();
    let turn = crate::replay::tests::turn(10, &[vec![28, 0, 1]]);
    assert!(state
        .apply(&mut home, &EndClientTurn::parse(&turn).unwrap(), &turn)
        .is_empty());
    assert_eq!(home.avatar_stats[&1900003], 0);
    assert_eq!(home.avatar_stats[&1900000], cash);
    assert!(home.replay_state["OrderReward"].is_object());
    assert_eq!(home.avatar_stats[&1900022], 1);
    let truck = |home: &HomeData| {
        home.c["Objects"].as_array().unwrap().iter().find(|o| o["ID"] == 200000).unwrap().clone()
    };
    assert_eq!(truck(&home)["State"], 2);
    assert_eq!(truck(&home)["Cash"], order["Cash"]);
    assert_eq!(truck(&home)["Exp"], order["Exp"]);
    let after = home.clone();
    assert_eq!(
        state.apply(&mut home, &EndClientTurn::parse(&turn).unwrap(), &turn),
        ["duplicate turn ignored"]
    );
    // An active trip reloads at the start of the return leg, without paying.
    home.c["Objects"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|o| o["ID"] == 200000)
        .unwrap()["State"] = json!(3);
    home =
        prepare(serde_json::from_slice(&serde_json::to_vec(&home).unwrap()).unwrap()).unwrap();
    assert_eq!(home.avatar_stats[&1900000], cash);
    assert_eq!(home.avatar_stats[&1900003], 0);
    assert_eq!(truck(&home)["State"], 3);
    assert_eq!(truck(&home)["Cash"], order["Cash"]);
    assert_eq!(truck(&home)["Exp"], order["Exp"]);
    state = Replay::new(&home).unwrap();
    let collect = crate::replay::tests::turn(576, &[vec![41, 576]]);
    assert!(state
        .apply(
            &mut home,
            &EndClientTurn::parse(&collect).unwrap(),
            &collect
        )
        .is_empty());
    assert_ne!(home.avatar_stats, after.avatar_stats);
    assert_eq!(home.avatar_stats[&1900003], expected[&1900003]);
    assert_eq!(
        home.avatar_stats[&1900000],
        cash + order["Cash"].as_u64().unwrap() as u32
    );
    assert_eq!(truck(&home)["State"], 1);
    assert!(truck(&home).get("Cash").is_none());
    let paid = home.avatar_stats.clone();
    let again = crate::replay::tests::turn(577, &[vec![41, 577]]);
    state.apply(&mut home, &EndClientTurn::parse(&again).unwrap(), &again);
    assert_eq!(home.avatar_stats, paid);
    let restored: HomeData =
        serde_json::from_slice(&serde_json::to_vec(&home).unwrap()).unwrap();
    assert_eq!(prepare(restored).unwrap(), home);
    let message = home.message();
    use crate::protocol::Message;
    assert_eq!(
        crate::protocol::messages::OwnHomeData::from_bytes(&message.to_bytes()).unwrap(),
        message
    );
    assert!(message.unlocked.contains_key(&33));
    // A second order cannot consume absent ingredients or partially pay.
    home.avatar_stats.retain(|id, _| *id / 100000 == 19);
    let before = home.clone();
    let fail = crate::replay::tests::turn(12, &[vec![28, 1, 12]]);
    assert!(!state
        .apply(&mut home, &EndClientTurn::parse(&fail).unwrap(), &fail)
        .is_empty());
    assert_eq!(home.avatar_stats, before.avatar_stats);
    assert_eq!(home.c, before.c);
}

/// A level 30 farm whose slot 0 is empty and will receive a special order.
fn special_farm(units: u32) -> HomeData {
    let mut home = crate::game::starter::new_home().unwrap();
    home.avatar_stats.insert(1900002, 30);
    home.predefined_orders = 127;
    let mut home = prepare(home).unwrap();
    home.special_order_slots.clear();
    let seed = (1..10_000).find(|&seed| {
        let slots = board(&home)["Orders"].as_array().unwrap();
        let mut rng = LogicRandom(seed);
        let mut slots = slots.clone();
        slots[0] = empty_slot(30);
        generate(&mut rng, 30, &slots, &mut 127, 0).unwrap().1
    }).unwrap();
    let board = home.c["Objects"].as_array_mut().unwrap().iter_mut().find(|o| o["ID"] == 3200000).unwrap();
    board["Orders"][0] = json!({"Lvl":30,"Timer":{"StartSeconds":1800,"TicksLeft":units}});
    board["Seed"] = json!(seed);
    home
}

#[test]
fn special_order_draws_its_voucher_on_the_tick_of_the_refill() {
    // 20 units end in the odd pass of tick 39.
    let mut home = special_farm(20);
    let mut replay = Replay::new(&home).unwrap();
    let mut ordinary = replay.clone();
    ordinary.objects.iter_mut().find(|o| o.value["ID"] == 3200000).unwrap().value["Orders"][0]["Timer"]["TicksLeft"] = json!(9000);
    let mut other_home = home.clone();
    let draws = |replay: &Replay| replay.worlds[0].rng.draws;

    apply(&mut replay, &mut home, 39, &[]);
    apply(&mut ordinary, &mut other_home, 39, &[]);
    assert!(!active(&board(&home)["Orders"][0]));
    assert_eq!(draws(&replay), draws(&ordinary));

    apply(&mut replay, &mut home, 40, &[]);
    apply(&mut ordinary, &mut other_home, 40, &[]);
    assert_eq!(draws(&replay), draws(&ordinary) + 1);
    assert!(active(&board(&home)["Orders"][0]));
    assert!((1..=4).contains(&board(&home)["Orders"][0]["Voucher"].as_u64().unwrap()));
}

#[test]
fn special_order_pays_its_voucher_once() {
    let mut home = special_farm(1);
    let mut replay = Replay::new(&home).unwrap();
    apply(&mut replay, &mut home, 10, &[]);
    let order = board(&home)["Orders"][0].clone();
    let kind = order["Voucher"].as_u64().unwrap() as u32;
    let voucher = voucher_item(kind).unwrap();
    for (id, amount) in help::order_goods(&order).unwrap() {
        home.avatar_stats.insert(id, amount);
    }
    apply(&mut replay, &mut home, 11, &[vec![28, 0, 11]]);
    let truck = |home: &HomeData| home.c["Objects"].as_array().unwrap().iter().find(|o| o["ID"] == 200000).unwrap().clone();
    assert_eq!(truck(&home)["ItemGlobalID"], kind);
    assert_eq!(home.avatar_stats.get(&voucher).copied().unwrap_or(0), 0);
    apply(&mut replay, &mut home, 12, &[vec![41, 12]]);
    apply(&mut replay, &mut home, 13, &[vec![41, 13]]);
    assert_eq!(home.avatar_stats[&voucher], 1);
    assert!(truck(&home).get("ItemGlobalID").is_none());
}

#[test]
fn vouchers_are_picked_by_weight() {
    assert_eq!(voucher_weight(19).unwrap(), 0);
    assert_eq!(voucher_weight(20).unwrap(), 22);
    let picks: Vec<_> = [0, 11, 12, 17, 18, 20, 21].map(|draw| pick_voucher(20, draw).unwrap()).into();
    assert_eq!(picks, [0, 0, 1, 1, 2, 2, 3]);
    assert!(pick_voucher(20, 22).is_err());
    assert_eq!([voucher_item(0), voucher_item(1), voucher_item(4)], [None, Some(7700000), Some(7700003)]);
}
