//! Neighborhood repair and construction speed-ups.
use super::*;

#[test]
fn neighborhood_repair_charges_once_and_survives_reconnect() {
    use crate::game::home::{CASH, DIAMONDS, FREE_CASH};
    let mut home = farm(10);
    home.avatar_stats.extend([(CASH, 199), (FREE_CASH, 0), (DIAMONDS, 30), (1900003, 0)]);
    let mut state = Replay::with_visitor_policy(&home, true).unwrap();
    let repair = |tick| vec![4, 12400001, 12400000, 4608, 18944, 0, tick];
    assert!(!apply(&mut state, &mut home, 1, &[repair(1)]).is_empty());
    assert_eq!(home.avatar_stats[&CASH], 199);
    home.avatar_stats.insert(FREE_CASH, 401);
    assert!(!apply(&mut state, &mut home, 2, &[repair(2)]).is_empty());
    home.avatar_stats.insert(CASH, 600);
    let notes = apply(&mut state, &mut home, 3, &[repair(3)]);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(home.avatar_stats[&CASH], 400);
    assert_eq!(home.avatar_stats[&FREE_CASH], 401);
    let site = object(&home, 2100001);
    assert_eq!(site["TargetData"], 12400001);
    assert_eq!(site["ConstructionTimer"]["StartSeconds"], 7200);
    assert_eq!(home.avatar_stats[&1900003], 0);
    assert!(!apply(&mut state, &mut home, 4, &[repair(4)]).is_empty());
    assert!(!apply(&mut state, &mut home, 5, &[vec![17, 2100000, 5]]).is_empty());
    let mut state = Replay::with_visitor_policy(&home, true).unwrap();
    let notes = apply(&mut state, &mut home, 5, &[vec![16, 2100000, 5]]);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(home.avatar_stats[&DIAMONDS], 11);
    assert_eq!(home.avatar_stats[&1900003], 0);
    let notes = apply(&mut state, &mut home, 6, &[vec![17, 2100000, 6]]);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(object(&home, 12400001)["X"], 9);
    assert_eq!(object(&home, 12400001)["Y"], 37);
    assert_eq!(home.avatar_stats[&1900003], 8);
    assert!(!apply(&mut state, &mut home, 7, &[repair(7)]).is_empty());
    assert_eq!(home.avatar_stats[&FREE_CASH], 401);
    let message = home.message();
    assert_eq!(OwnHomeData::from_bytes(&message.to_bytes()).unwrap(), message);
}

#[test]
fn dock_repair_speeds_up_and_claims_in_one_session() {
    use crate::game::home::{CASH, DIAMONDS, FREE_CASH};
    let mut home = farm(16);
    home.avatar_stats.extend([(CASH, 14000), (FREE_CASH, 0), (DIAMONDS, 68), (1900003, 0)]);
    let mut state = Replay::with_visitor_policy(&home, true).unwrap();
    // The dock lies at (-4, 13), outside the area open to ordinary purchases.
    let repair = |tick| vec![4, 5600001, 5600000, (-4i32 * 512) as u32, 13 * 512, 0, tick];
    assert!(!apply(&mut state, &mut home, 1, &[repair(1)]).is_empty());
    home.avatar_stats.insert(1900002, 17);
    let notes = apply(&mut state, &mut home, 2, &[repair(2)]);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(home.avatar_stats[&CASH], 0);
    let site = object(&home, 2100005);
    assert_eq!(site["TargetData"], 5600001);
    assert_eq!((site["X"].as_i64(), site["Y"].as_i64()), (Some(-4), Some(13)));
    assert_eq!(site["ConstructionTimer"], timers::new(1920 * 60));
    let notes = apply(&mut state, &mut home, 3, &[vec![16, 2100000, 3], vec![17, 2100000, 3]]);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(home.avatar_stats[&DIAMONDS], 0);
    assert_eq!(home.avatar_stats[&1900003], 27);
    assert_eq!(object(&home, 5600001)["X"], -4);
    assert_eq!(object(&home, 5800000)["State"], 7);
    assert!(!apply(&mut state, &mut home, 4, &[repair(4)]).is_empty());
    // The boat sails in at once with its first order.
    let boat = object(&home, 5800000);
    assert_eq!(boat["State"], 3);
    assert!(!boat["boat_order"]["crate_array"].as_array().unwrap().is_empty());
}

fn construction_home(name: &str, level: u32, seconds: u32) -> HomeData {
    let mut home = crate::game::starter::new_home().unwrap();
    let (target, _) = crate::game::starter::resolve(name).unwrap();
    let row = definition(target).unwrap();
    home.avatar_stats.insert(1900002, level);
    home.avatar_stats.insert(1900001, 100);
    home.c["Objects"] = json!([{
        "ID": construction_site(row).unwrap(), "TargetData": target,
        "ConstructionTimer": timers::new(seconds), "X": 12, "Y": 21
    }]);
    home
}

#[test]
fn construction_charges_target_row_cost_then_claims_once() {
    for (name, cost) in [
        ("Bakery", 1),
        ("Hammermill", 1),
        ("Dairy", 16),
        ("Sugar_Mill", 25),
        ("Popcorn_Pot", 29),
        ("Pie_Oven", 35),
        ("Loom", 47),
        ("Cake_Oven", 47),
        ("ChickenHabitat", 1),
    ] {
        let (target, _) = crate::game::starter::resolve(name).unwrap();
        let row = definition(target).unwrap();
        let mut home = construction_home(name, 3, duration(row).unwrap().max(1));
        // Legacy overrides must not replace the target row's price.
        home.construction_speed_up_costs.insert(target, 99);
        let mut state = Replay::new(&home).unwrap();
        assert!(apply(&mut state, &mut home, 0, &[vec![16, 2100000, 0]])
            .is_empty(), "{name}");
        assert_eq!(home.avatar_stats[&1900001], 100 - cost, "{name}");
        // Reopening the saved home must retain both the debit and completion.
        let saved = serde_json::to_vec(&home).unwrap();
        let mut home: HomeData = serde_json::from_slice(&saved).unwrap();
        let mut state = Replay::new(&home).unwrap();
        assert!(apply(&mut state, &mut home, 0, &[vec![16, 2100000, 0]])
            .is_empty(), "{name}");
        assert_eq!(home.avatar_stats[&1900001], 100 - cost, "{name}");
        // Claim may award level-up diamonds; check the acceleration debit first.
        assert!(apply(&mut state, &mut home, 0, &[vec![17, 2100000, 0]])
            .is_empty(), "{name}");
        assert!(
            home.c["Objects"]
                .as_array()
                .unwrap()
                .iter()
                .any(|o| o["ID"] == target),
            "{name}"
        );
    }
}

#[test]
fn construction_proportional_cost_truncates_seconds_and_rounds_price_up() {
    // Dairy: 16 diamonds / 7200 seconds. 6750 whole seconds costs 15;
    // 6751 costs 16. Fractional seconds are discarded.
    for (ticks, cost) in [(102288, 16), (102287, 15), (1, 1)] {
        let mut home = construction_home("Dairy", 3, 7200);
        home.c["Objects"][0]["ConstructionTimer"]["TicksLeft"] = json!(ticks);
        let mut state = Replay::new(&home).unwrap();
        assert!(apply(&mut state, &mut home, 0, &[vec![16, 2100000, 0]]).is_empty());
        assert_eq!(home.avatar_stats[&1900001], 100 - cost);
        assert!(home.c["Objects"][0]["ConstructionTimer"].is_null());
    }
}

#[test]
fn construction_free_below_level_three_and_after_expiry() {
    for (level, seconds) in [(1, 7200), (2, 7200), (3, 0)] {
        let mut home = construction_home("Dairy", level, seconds);
        home.avatar_stats.insert(1900001, 0);
        let mut state = Replay::new(&home).unwrap();
        assert!(apply(&mut state, &mut home, 0, &[vec![16, 2100000, 0]]).is_empty());
        assert_eq!(home.avatar_stats[&1900001], 0);
        assert!(home.c["Objects"][0]["ConstructionTimer"].is_null());
    }
}

#[test]
fn construction_insufficient_diamonds_preserves_site_and_balance() {
    let mut home = construction_home("Dairy", 3, 7200);
    home.avatar_stats.insert(1900001, 15);
    let before = home.c["Objects"].clone();
    let mut state = Replay::new(&home).unwrap();
    let notes = apply(&mut state, &mut home, 0, &[vec![16, 2100000, 0]]);
    assert!(
        notes.iter().any(|n| n.contains("insufficient diamonds")),
        "{notes:?}"
    );
    assert_eq!(home.avatar_stats[&1900001], 15);
    assert_eq!(home.c["Objects"], before);
}
