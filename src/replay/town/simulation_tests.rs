//! Playing in the own town, with a reload after every step.
use super::*;
use crate::replay::tests::schema_command;
use simulation::add_fixed_objects;

const HOUR: u64 = 3_600_000;

/// A repaired town with every service building, whose train has just stopped.
fn town() -> HomeData {
    let mut home = crate::game::starter::new_home().unwrap();
    home.avatar_stats.extend([(1900002, 34), (REPUTATION_LEVEL, 1), (1900000, 100_000), (1900001, 1000)]);
    let mut objects = vec![
        json!({"ID": 13800000, "X": 13, "Y": 8}),
        json!({"ID": 13200000, "ServiceRandomizer": 7919}),
        json!({"ID": 13500000, "X": 21, "Y": 21, "State": 3, "RandomSeed": 5, "Passengers": 3}),
        json!({"ID": 13700000, "X": 19, "Y": 16}),
        json!({"ID": 13900000, "X": 27, "Y": 18, "State": 6}),
    ];
    objects.extend((0..7).map(|row| json!({"ID": 13400000 + row, "X": 4 * row, "Y": 2, "ServiceList": {}})));
    home.replay_state[DOCUMENT] = json!({"TileMapWidth": 60, "TileMapHeight": 32, "ObjectVersion": 0, "Objects": objects});
    catch_up(&mut home, 1_000_000).unwrap();
    home
}

/// Runs a command on the saved town and saves it again.
fn play(home: &mut HomeData, kind: u32, fields: &[i32]) -> Result<()> {
    let mut town = Replay::new_town(home)?;
    let mut fields: Vec<_> = fields.iter().map(|n| json!(n)).collect();
    fields.push(json!(0));
    town.town_command(home, &schema_command(kind, fields))?;
    town.save_town(home, 1_000_000);
    Ok(())
}

fn refused(home: &mut HomeData, kind: u32, fields: &[i32], reason: &str) {
    let error = play(home, kind, fields).unwrap_err().to_string();
    assert!(error.contains(reason), "{error}");
}

fn all(home: &HomeData, class: u64) -> Vec<Value> {
    home.replay_state[DOCUMENT]["Objects"].as_array().unwrap().iter()
        .filter(|o| o["ID"].as_u64().unwrap() / 100000 == class).cloned().collect()
}

fn let_visitors_off(home: &mut HomeData) {
    let mut town = Replay::new_town(home).unwrap();
    town.advance_town(home, 200).unwrap();
    town.save_town(home, 1_000_000);
}

/// The instance of a visitor's building, and the goods for a service.
fn service(visitor: &Value, index: usize) -> (i32, Vec<(u32, u32)>) {
    let service = &visitor["PassengerServices"][index];
    let list = |key: &str| serde_json::from_value::<Vec<u32>>(service[key].clone()).unwrap();
    (service["ServiceBuildingData"].as_i64().unwrap() as i32, list("RequiredGoods").into_iter().zip(list("RequiredGoodAmounts")).collect())
}

#[test]
fn a_served_visitor_pays_and_leaves() {
    let mut home = town();
    let_visitors_off(&mut home);
    assert_eq!(all(&home, 131).len(), 3);
    assert_eq!(home.avatar_stats[&1900118], 3);
    let visitor = all(&home, 131)[0].clone();
    let count = visitor["PassengerServices"].as_array().unwrap().len();
    let bonus = visitor["BonusID2"].as_u64().unwrap() as u32;
    let bonus_before = home.avatar_stats.get(&bonus).copied().unwrap_or(0);
    for index in 0..count {
        let (building, goods) = service(&visitor, index);
        play(&mut home, 145, &[13100000, index as i32, -1]).unwrap();
        for (good, _) in &goods { home.avatar_stats.insert(*good, 0); }
        let before = home.clone();
        assert!(play(&mut home, 142, &[0, building]).is_err());
        assert_eq!(home.replay_state, before.replay_state);
        for (good, amount) in &goods { home.avatar_stats.insert(*good, amount + 1); }
        play(&mut home, 142, &[0, building]).unwrap();
        for (good, _) in &goods { assert_eq!(home.avatar_stats[good], 1); }
        refused(&mut home, 142, &[0, building], "already started");
        play(&mut home, 143, &[0, building]).unwrap();
        let (coins, xp, points) = (home.avatar_stats[&1900000], home.avatar_stats[&1900003], home.avatar_stats.get(&1900106).copied());
        play(&mut home, 144, &[building, 0]).unwrap();
        assert!(home.avatar_stats[&1900000] > coins && home.avatar_stats[&1900003] > xp);
        assert!(home.avatar_stats.get(&1900106).copied() > points);
        refused(&mut home, 144, &[building, 0], "no visitor for this service");
    }
    assert_eq!(home.avatar_stats[&bonus], bonus_before + visitor["BonusAmount"].as_u64().unwrap() as u32);
    assert_eq!(home.avatar_stats[&1900118], 2);
    assert_eq!(all(&home, 131).len(), 2);
    assert!(all(&home, 134).iter().all(|building| building["ServiceList"] == json!({})));
}

#[test]
fn visitors_can_be_sent_away() {
    let mut home = town();
    let_visitors_off(&mut home);
    let (building, _) = service(&all(&home, 131)[1], 0);
    play(&mut home, 145, &[13100001, 0, -1]).unwrap();
    refused(&mut home, 145, &[13100001, 0, -1], "already at a building");
    refused(&mut home, 140, &[13100001, 2], "at a building");
    play(&mut home, 147, &[0, building]).unwrap();
    assert_eq!(all(&home, 131).len(), 2);
    play(&mut home, 140, &[13100000, 2]).unwrap();
    assert_eq!(all(&home, 131).len(), 1);
    assert_eq!(home.avatar_stats[&1900118], 1);
}

#[test]
fn the_town_goes_on_while_the_player_is_away() {
    let mut home = town();
    let_visitors_off(&mut home);
    let (building, goods) = service(&all(&home, 131)[0], 0);
    home.avatar_stats.extend(goods);
    play(&mut home, 145, &[13100000, 0, -1]).unwrap();
    play(&mut home, 142, &[0, building]).unwrap();
    catch_up(&mut home, 1_000_000 + 60_000).unwrap();
    refused(&mut home, 144, &[building, 0], "no visitor for this service");
    catch_up(&mut home, 1_000_000 + 24 * HOUR).unwrap();
    // More trains came, until the town was full.
    assert_eq!(all(&home, 131).len() as u32, home.avatar_stats[&1900117]);
    assert_eq!(home.avatar_stats[&1900118], home.avatar_stats[&1900117]);
    play(&mut home, 144, &[building, 0]).unwrap();
}

#[test]
fn a_broken_station_gets_no_train() {
    let mut home = town();
    for object in home.replay_state[DOCUMENT]["Objects"].as_array_mut().unwrap() {
        if object["ID"] == 13700000 { object["BrokenParts"] = json!([true]); }
    }
    let train = all(&home, 135);
    catch_up(&mut home, 1_000_000 + 24 * HOUR).unwrap();
    assert_eq!(all(&home, 135), train);
    assert!(all(&home, 131).is_empty());
    refused(&mut home, 146, &[], "not away");
}

#[test]
fn upgrades_cost_tools_and_are_saved() {
    let mut home = town();
    let tools = ["Stone Block", "Hammer", "Paint Bucket", "Bolt", "Duct Tape", "Plank", "Nail", "Screw", "Wood Panel"]
        .map(|name| crate::game::starter::resolve(name).unwrap().0);
    refused(&mut home, 11, &[13800000, 0], "");
    home.avatar_stats.extend(tools.map(|id| (id, 5)));
    let capacity = home.avatar_stats[&1900117];
    play(&mut home, 11, &[13800000, 0]).unwrap();
    play(&mut home, 11, &[13400000, 1]).unwrap();
    assert!(home.avatar_stats[&1900117] > capacity);
    assert_eq!(all(&home, 138)[0]["Rank"], 2);
    let building = &all(&home, 134)[0];
    assert_eq!((&building["ServiceSlots"], &building["Rank"]), (&json!(1), &json!(2)));
    assert!(tools.iter().map(|id| home.avatar_stats[id]).sum::<u32>() < 45);
}

/// The command a real client sent, for a town saved without a bookstand.
#[test]
fn the_sanctuary_bookstand_is_repaired_and_saved() {
    let mut home = town();
    assert!(all(&home, 189).is_empty());
    add_fixed_objects(&mut home).unwrap();
    let repair = [18900001, 18900000, 34 * 512, 3 * 512, 0, 0];
    let coins = home.avatar_stats[&1900000];
    play(&mut home, 4, &repair).unwrap();
    assert_eq!(home.avatar_stats[&1900000], coins - 10_000);
    assert!(all(&home, 189).is_empty());
    // The construction site stands in for the bookstand at the next entry.
    add_fixed_objects(&mut home).unwrap();
    assert!(all(&home, 189).is_empty());
    let site = &all(&home, 21)[0];
    assert_eq!((&site["TargetData"], &site["X"], &site["Y"]), (&json!(18900001), &json!(34), &json!(3)));
    refused(&mut home, 17, &[2100000], "not finished");
    let (diamonds, xp) = (home.avatar_stats[&1900001], home.avatar_stats.get(&1900003).copied().unwrap_or(0));
    play(&mut home, 16, &[2100000]).unwrap();
    assert_eq!(home.avatar_stats[&1900001], diamonds - 21);
    play(&mut home, 17, &[2100000]).unwrap();
    assert_eq!(home.avatar_stats[&1900003], xp + 11);
    add_fixed_objects(&mut home).unwrap();
    assert_eq!(all(&home, 189), [json!({"ID": 18900001, "X": 34, "Y": 3})]);
    refused(&mut home, 4, &repair, "already repaired");
}

#[test]
fn commands_of_other_areas_are_refused() {
    let mut home = town();
    refused(&mut home, 1, &[400000, 400001], "unsupported in the town");
}

#[test]
fn tutorial_service_replaces_goods_and_pays_for_the_grocery_upgrade() {
    let mut home = town();
    let_visitors_off(&mut home);
    // A synthetic first visitor whose generated goods need the tutorial override.
    let visitors = home.replay_state[DOCUMENT]["Objects"].as_array_mut().unwrap();
    let visitor = visitors.iter_mut().filter(|v| v["ID"].as_u64().unwrap() / 100000 == 131).nth(2).unwrap();
    visitor["PassengerServices"][0]["ServiceBuildingData"] = json!(13400000);
    let building = 13400000;
    let tutorial = named_data_rows(&tables()["tutorials"]).position(|r| r["Action"] == "SendGrocery").unwrap() as i32 + 3600000;
    let wheat = crate::game::starter::resolve("Wheat").unwrap().0;
    let egg = crate::game::starter::resolve("Egg").unwrap().0;
    home.avatar_stats.extend([(wheat, 1), (egg, 0)]);
    let seed = all(&home, 132)[0]["ServiceRandomizer"].clone();
    let other_requests: Vec<_> = all(&home, 131)[..2].iter().map(|v| v["PassengerServices"].clone()).collect();
    play(&mut home, 145, &[13100002, 0, tutorial]).unwrap();
    assert_eq!(service(&all(&home, 131)[2], 0).1, [(wheat, 1), (egg, 1)]);
    assert_eq!(all(&home, 132)[0]["ServiceRandomizer"], seed);
    assert_eq!(all(&home, 131)[..2].iter().map(|v| v["PassengerServices"].clone()).collect::<Vec<_>>(), other_requests);
    let mut replay = Replay::new_town(&home).unwrap();
    let bytes = crate::replay::tests::turn(1, &[vec![142, 0, building as u32, 1]]);
    let notes = replay.apply_town(&mut home, &EndClientTurn::parse(&bytes).unwrap(), &bytes);
    assert!(notes.iter().any(|note| note.kind == NoteKind::Rejected));
    assert_eq!(home.avatar_stats[&wheat], 1);
    // The recorded client buys the missing Egg with town service context -57.
    let mut replay = Replay::new_town(&home).unwrap();
    replay.town_command(&mut home, &schema_command(39, vec![json!([[egg, 1]]), json!(-57), json!(-1), json!(-1), json!(0)])).unwrap();
    replay.save_town(&mut home, 1_000_000);
    play(&mut home, 142, &[0, building]).unwrap();
    assert_eq!((home.avatar_stats[&wheat], home.avatar_stats[&egg]), (0, 0));
    let diamonds = home.avatar_stats[&1900001];
    play(&mut home, 143, &[0, building]).unwrap();
    assert_eq!(home.avatar_stats[&1900001], diamonds);
    let cash = home.avatar_stats[&1900000];
    play(&mut home, 144, &[building, 0]).unwrap();
    assert!(home.avatar_stats[&1900000] > cash);
    assert_eq!(home.avatar_stats[&REPUTATION_LEVEL], 2);
    let tools: Vec<_> = ["Bolt", "Duct Tape", "Stone Block"].map(|name| crate::game::starter::resolve(name).unwrap().0).into();
    for &tool in &tools { assert!(home.avatar_stats[&tool] >= 1); }
    let before: Vec<_> = tools.iter().map(|id| home.avatar_stats[id]).collect();
    play(&mut home, 11, &[building, 1]).unwrap();
    assert_eq!(all(&home, 134)[0]["ServiceSlots"], 1);
    for (&tool, count) in tools.iter().zip(before) { assert_eq!(home.avatar_stats[&tool], count - 1); }
    refused(&mut home, 144, &[building, 0], "no visitor for this service");
}
