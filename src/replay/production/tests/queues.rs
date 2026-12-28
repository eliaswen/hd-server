//! Recipes, production queues, animals and storage.
use super::*;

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
    crate::replay::achievements::refresh(&mut home);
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
