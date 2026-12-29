use super::*;
use crate::{game::home::DIAMONDS, replay::tests::turn};

const BAKERY: u32 = 600000;
const BREAD: u32 = 2400000;

fn farm(level: u32, minutes: &[u32]) -> HomeData {
    let mut home = crate::game::starter::new_home().unwrap();
    home.avatar_stats.extend([(1900002, level), (DIAMONDS, 1000), (1900015, 0), (400001, 20)]);
    let objects = home.c["Objects"].as_array_mut().unwrap();
    objects.retain(|o| o["ID"].as_u64().unwrap() / 100000 != 6);
    for (i, minutes) in minutes.iter().enumerate() {
        objects.push(json!({"ID": BAKERY, "X": 20 + 4 * i, "Y": 25, "ProductionTime": minutes}));
    }
    home
}

fn apply(replay: &mut Replay, home: &mut HomeData, tick: u32, commands: &[Vec<u32>]) -> Vec<ReplayNote> {
    let bytes = turn(tick, commands);
    let turn = EndClientTurn::parse(&bytes).unwrap();
    assert_eq!(turn.decoded.len(), commands.len());
    replay.apply(home, &turn, &bytes)
}

fn bakeries(home: &HomeData) -> Vec<&Value> {
    home.c["Objects"].as_array().unwrap().iter().filter(|o| o["ID"] == BAKERY).collect()
}

#[test]
fn stars_need_the_table_hours() {
    let stars = stars(BAKERY).unwrap();
    assert_eq!([2099, 2100, 10499, 10500, 44100].map(|minutes| earned(&stars, minutes)), [0, 1, 1, 2, 3]);
    // Prices returned by the client's own code for these minutes.
    assert_eq!([0, 2099, 2100, 6300, 10499, 10500, 20000, 44099].map(|minutes| star_cost(&stars, minutes).unwrap()),
        [520, 14, 1182, 591, 8, 2562, 1839, 4]);
    assert_eq!(star_cost(&stars, 44100), None);
    assert_eq!(percent(BAKERY, 10500, Bonus::Coin).unwrap(), 10);
    assert_eq!(percent(BAKERY, 10500, Bonus::SpeedUp).unwrap(), 0);
    assert_eq!(percent(BAKERY, 44100, Bonus::SpeedUp).unwrap(), -15);
    assert_eq!(shortened(300, -15), 240);
    assert_eq!(shortened(60, -15), 60);
    assert_eq!(shortened(40, -15), 34);
}

#[test]
fn finished_products_count_and_a_new_star_speeds_up_the_next_one() {
    for (level, minutes, seconds) in [(15, 44101, 240), (14, 44096, 300)] {
        let mut home = farm(level, &[44096]);
        let mut replay = Replay::with_visitor_policy(&home, true).unwrap();
        let bake = vec![10, BREAD, BAKERY, 0];
        assert!(apply(&mut replay, &mut home, 0, &[bake.clone(), bake]).is_empty());
        apply(&mut replay, &mut home, 300 * 30 + 30, &[]);
        let bakery = bakeries(&home)[0];
        assert_eq!(bakery["ProductionTime"], minutes);
        assert_eq!(bakery["ProductionList"]["FinishedProductions"].as_array().unwrap().len(), 1);
        assert_eq!(bakery["ProductionList"]["Productions"][0]["Timer"]["StartSeconds"], seconds);
        assert!(bakery.get("MasteryUpgraded").is_none(), "the client announces this star itself");
    }
}

#[test]
fn full_mastery_shortens_new_productions_and_instant_finish_counts() {
    let mut home = farm(15, &[44100]);
    let mut replay = Replay::with_visitor_policy(&home, true).unwrap();
    assert!(apply(&mut replay, &mut home, 0, &[vec![10, BREAD, BAKERY, 0]]).is_empty());
    let entry = bakeries(&home)[0]["ProductionList"]["Productions"][0].clone();
    assert_eq!(entry["Timer"], timers::new(240));
    let notes = apply(&mut replay, &mut home, 1, &[vec![12, 0, BAKERY, 1]]);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(bakeries(&home)[0]["ProductionTime"], 44104);
}

#[test]
fn offline_star_is_announced_once() {
    let mut home = farm(15, &[2096]);
    let mut replay = Replay::with_visitor_policy(&home, true).unwrap();
    apply(&mut replay, &mut home, 0, &[vec![10, BREAD, BAKERY, 0]]);
    let saved = home.timer_saved_at_ms.unwrap();
    let home = elapsed_home(home, saved + 400_000);
    assert_eq!(bakeries(&home)[0]["ProductionTime"], 2101);
    assert_eq!(bakeries(&home)[0]["MasteryUpgraded"], true);
    let mut home = home;
    let mut replay = Replay::with_visitor_policy(&home, true).unwrap();
    apply(&mut replay, &mut home, 1, &[]);
    assert!(bakeries(&home)[0].get("MasteryUpgraded").is_none());
}

#[test]
fn stars_are_bought_for_the_missing_hours() {
    // Both bakeries count: 105 of the 175 hours, half way from the first star.
    let mut home = farm(15, &[2100, 4200]);
    let mut replay = Replay::with_visitor_policy(&home, true).unwrap();
    let notes = apply(&mut replay, &mut home, 1, &[vec![96, BAKERY + 1, 1]]);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(home.avatar_stats[&DIAMONDS], 1000 - 591);
    assert_eq!(bakeries(&home).iter().map(|b| own_minutes(b)).collect::<Vec<_>>(), [2100, 8400]);

    let mut home = farm(15, &[0]);
    let mut replay = Replay::with_visitor_policy(&home, true).unwrap();
    assert!(apply(&mut replay, &mut home, 1, &[vec![96, BAKERY, 1]]).is_empty());
    assert_eq!(home.avatar_stats[&DIAMONDS], 480);
    assert_eq!(bakeries(&home)[0]["ProductionTime"], 2100);
}

#[test]
fn star_purchase_is_refused_without_changes() {
    for (level, minutes, diamonds, reason) in [
        (14, 0, 1000, "locked"), (15, 44100, 1000, "fully mastered"), (15, 0, 519, "insufficient diamonds"),
    ] {
        let mut home = farm(level, &[minutes]);
        home.avatar_stats.insert(DIAMONDS, diamonds);
        let mut replay = Replay::with_visitor_policy(&home, true).unwrap();
        let notes = apply(&mut replay, &mut home, 1, &[vec![96, BAKERY, 1]]);
        assert!(notes[0].contains(reason), "{notes:?}");
        assert_eq!(home.avatar_stats[&DIAMONDS], diamonds);
        assert_eq!(bakeries(&home)[0]["ProductionTime"], minutes);
    }
}

#[test]
fn lake_makers_have_stars_too() {
    let mut home = farm(30, &[]);
    home.replay_state["Lake"] = json!({"Objects": [{"ID": 10000000, "X": 0, "Y": 0}]});
    let mut replay = Replay::load_area(&home, true, 4).unwrap();
    let bytes = turn(1, &[vec![96, 10000000, 1]]);
    let notes = replay.apply_lake(&mut home, &EndClientTurn::parse(&bytes).unwrap(), &bytes);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(home.avatar_stats[&DIAMONDS], 1000 - 372);
    assert_eq!(home.replay_state["Lake"]["Objects"][0]["ProductionTime"], 120 * 60);
}

#[test]
fn queued_production_starts_with_the_active_booster() {
    let row = |table: &str, matches: &dyn Fn(&Row) -> bool| named_data_rows(&tables()[table]).position(matches).unwrap() as u32;
    let pot = 600000 + row("processing_buildings", &|row| row["Name"] == "Popcorn_Pot");
    let booster = 1700000 + row("boosters", &|row| row["Name"] == "FasterBuildings1_lv5");
    let popcorn = 2900000;
    let base = shortened(duration(definition(popcorn).unwrap()).unwrap(), -15);
    let mut home = farm(15, &[]);
    home.avatar_stats.extend(production::recipe(popcorn).unwrap().into_iter().map(|(id, amount)| (id, amount * 2)));
    home.c["Objects"].as_array_mut().unwrap().push(json!({"ID": pot, "X": 20, "Y": 25, "ProductionTime": 650 * 60}));
    let mut replay = Replay::with_visitor_policy(&home, true).unwrap();
    let cook = vec![10, popcorn, 600000, 0];
    let notes = apply(&mut replay, &mut home, 0, &[cook.clone(), cook]);
    assert!(notes.is_empty(), "{notes:?}");
    home.a = json!({"AvatarDataObjects": {"Common": {"BoosterManager": {"BoosterList": {"Boosters":
        [{"LogicBoosterDataGlobalID": booster, "Timer": timers::new(86400)}]}}}}});
    apply(&mut replay, &mut home, base * 30 + 30, &[]);
    let pot = home.c["Objects"].as_array().unwrap().iter().find(|o| o["ID"] == pot).unwrap();
    let next = &pot["ProductionList"]["Productions"][0];
    assert_eq!(next["ProductionTime"], base);
    assert_eq!(next["ReducedProductionTime"], base / 2);
    assert_eq!(next["Timer"]["StartSeconds"], base / 2);
}

#[test]
fn truck_orders_pay_the_star_bonus_apart_from_the_base_reward() {
    let mut home = farm(15, &[10500]);
    home.avatar_stats.extend([(BREAD, 20), (1900003, 0), (1900000, 0)]);
    let mut home = orders::prepare(home).unwrap();
    let board = home.c["Objects"].as_array_mut().unwrap().iter_mut().find(|o| o["ID"] == 3200000).unwrap();
    board["Orders"][0] = json!({"Lvl":15,"Cash":100,"Exp":30,"CashExpMultiplier":10,"Datas":[BREAD],"Amounts":[20]});
    let mut replay = Replay::with_visitor_policy(&home, true).unwrap();
    replay.complete_order(&mut home, 0).unwrap();
    replay.save_objects(&mut home);
    // 20 bread are worth 220 coins and 220 XP: 22 each, then split 110:90.
    let truck = home.c["Objects"].as_array().unwrap().iter().find(|o| o["ID"] == 200000).unwrap();
    assert_eq!((&truck["BonusCash"], &truck["BonusExp"]), (&json!(24), &json!(19)));
    replay.collect_order_reward(&mut home).unwrap();
    assert_eq!(home.avatar_stats[&1900000], 124);
    assert_eq!(home.avatar_stats[&1900003], 49);
    replay.save_objects(&mut home);
    let truck = home.c["Objects"].as_array().unwrap().iter().find(|o| o["ID"] == 200000).unwrap();
    assert!(truck.get("BonusCash").is_none());
}
