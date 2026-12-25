//! Mine repair, rolls and collection.
use super::*;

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
