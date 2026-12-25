//! Planting, growing and harvesting.
use super::*;

#[test]
fn harvest_clear_plant_reconnect_and_level_up() {
    let mut home = crate::game::starter::new_home().unwrap();
    home.avatar_stats.insert(1900003, 25);
    let mut state = Replay::new(&home).unwrap();
    let commands = (400000..400006)
        .flat_map(|id| [vec![2, id, 1], vec![22, id, 1], vec![23, id, 1]])
        .collect::<Vec<_>>();
    assert!(apply(&mut state, &mut home, 304, &commands).is_empty());
    assert_eq!(home.avatar_stats[&400001], 12);
    assert_eq!(home.avatar_stats[&1900002], 2);
    assert_eq!(home.avatar_stats[&1900003], 4);
    assert_eq!(home.avatar_stats[&400002], 4);
    assert_eq!(home.avatar_stats[&1900000], 435);
    assert_eq!(
        state
            .objects
            .iter()
            .filter(|o| o.instance / 100000 == 4)
            .map(|o| o.instance)
            .collect::<Vec<_>>(),
        (400006..400012).collect::<Vec<_>>()
    );
    let commands = (400006..400012)
        .map(|id| vec![1, id, 400001, 305])
        .collect::<Vec<_>>();
    assert!(apply(&mut state, &mut home, 607, &commands).is_empty());
    assert_eq!(home.avatar_stats[&400001], 6);
    assert!(
        home.c["Objects"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|o| o["ID"] == 400001)
            .count()
            == 6
    );
    let message = home.message();
    assert_eq!(message.fields_unlocked, 7);
    assert_eq!(
        OwnHomeData::from_bytes(&message.to_bytes()).unwrap(),
        message
    );
    let json = serde_json::to_vec(&home).unwrap();
    let reopened: HomeData = serde_json::from_slice(&json).unwrap();
    // Wheat takes 2 minutes; let it ripen offline before harvesting.
    let saved = reopened.timer_saved_at_ms.unwrap();
    let mut reopened = elapsed_home(reopened, saved + 120_000);
    let mut reconnect = Replay::new(&reopened).unwrap();
    assert!(apply(
        &mut reconnect,
        &mut reopened,
        304,
        &[vec![2, 400000, 1], vec![23, 400000, 1]]
    )
    .is_empty());
    assert_eq!(reopened.avatar_stats[&400001], 8);
    assert_eq!(reopened.avatar_stats[&1900003], 5);
}

fn planted_wheat(home: &HomeData) -> Value {
    let crops: Vec<_> = home.c["Objects"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|o| o["ID"] == 400001)
        .collect();
    assert_eq!(crops.len(), 1);
    crops[0].clone()
}

fn farm_with_planted_wheat(level: u32) -> (HomeData, Replay) {
    let mut home = crate::game::starter::new_home().unwrap();
    home.avatar_stats.insert(1900002, level);
    home.avatar_stats.insert(1900001, 10);
    home.avatar_stats.insert(400001, 5);
    let mut state = Replay::new(&home).unwrap();
    // Clearing starter field 400000 allocates empty field 400006.
    let clear = [vec![2, 400000, 1], vec![22, 400000, 1], vec![23, 400000, 1]];
    assert!(apply(&mut state, &mut home, 1, &clear).is_empty());
    home.c["Objects"]
        .as_array_mut()
        .unwrap()
        .retain(|o| o["ID"] != 400001);
    state = Replay::new(&home).unwrap();
    let empty = state
        .objects
        .iter()
        .rev()
        .find(|o| o.value["ID"] == 400000)
        .unwrap()
        .instance;
    assert!(apply(&mut state, &mut home, 2, &[vec![1, empty, 400001, 2]]).is_empty());
    (home, state)
}

#[test]
fn planting_starts_growth_timer_that_turns_and_offline_time_advance() {
    let (mut home, mut state) = farm_with_planted_wheat(1);
    // Wheat: TimeMin 2 = 120 s = trunc(120000/66) ticks.
    assert_eq!(
        planted_wheat(&home)["Timer"],
        json!({"StartSeconds":120,"TicksLeft":1818})
    );
    // 60 s of 30 Hz turn ticks = 909 timer ticks.
    assert!(apply(&mut state, &mut home, 1802, &[]).is_empty());
    assert_eq!(planted_wheat(&home)["Timer"]["TicksLeft"], 909);
    let saved = home.timer_saved_at_ms.unwrap();
    let later = elapsed_home(home.clone(), saved + 30_000);
    assert_eq!(
        planted_wheat(&later)["Timer"]["TicksLeft"],
        909 - 30_000 / 66
    );
    let ripe = elapsed_home(home, saved + 120_000);
    assert!(!ripe.c["Objects"]
        .as_array()
        .unwrap()
        .iter()
        .any(|o| o["ID"] == 400001 && timers::remaining(&o["Timer"]) > 0));
}

#[test]
fn finish_timers_completes_crops_animals_and_production() {
    let (mut home, _) = farm_with_planted_wheat(3);
    home.avatar_stats
        .extend([(400001, 20), (400002, 10), (1900015, 0)]);
    let objects = home.c["Objects"].as_array_mut().unwrap();
    for o in objects.iter_mut() {
        if o["ID"] == 2100003 {
            o["ID"] = json!(1100000);
            o.as_object_mut().unwrap().remove("TargetData");
        }
    }
    objects.extend([
        json!({"ID":1300000,"X":14,"Y":22,"AnimalHabitatIndex":0,"Fed":false}),
        json!({"ID":600000,"X":25,"Y":25}),
        json!({"ID":600001,"X":28,"Y":25}),
    ]);
    let mut state = Replay::new(&home).unwrap();
    // Feed chicken 1300000; start chicken feed (1600000) in feed mill 600001.
    let start = [vec![9, 1300000, 3], vec![10, 1600000, 600001, 3]];
    let notes = apply(&mut state, &mut home, 3, &start);
    assert!(notes.is_empty(), "{notes:?}");
    let running = |home: &HomeData| {
        home.c["Objects"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|o| timers::has_running(o))
            .count()
    };
    assert_eq!(running(&home), 3);
    finish_timers(&mut home);
    assert_eq!(running(&home), 0);
    assert!(timers::remaining(&planted_wheat(&home)["Timer"]) == 0);
    // The skipped state replays cleanly: harvest and collect without warnings.
    let mut state = Replay::new(&home).unwrap();
    let field = state
        .objects
        .iter()
        .find(|o| o.value["ID"] == 400001)
        .unwrap()
        .instance;
    let collect = [vec![2, field, 4], vec![14, 1300000, 4], vec![13, 600001, 4]];
    assert!(apply(&mut state, &mut home, 4, &collect).is_empty());
}

#[test]
fn crop_speed_up_costs_diamonds_from_level_three() {
    for (level, diamonds) in [(2, 10), (3, 9)] {
        let (mut home, mut state) = farm_with_planted_wheat(level);
        let field = state
            .objects
            .iter()
            .find(|o| o.value["ID"] == 400001)
            .unwrap()
            .instance;
        // Half grown: ceil(InstantComplete 1 * 60 s / 120 s) = 1 diamond.
        assert!(apply(&mut state, &mut home, 1802, &[vec![24, field, 1802]]).is_empty());
        assert_eq!(home.avatar_stats[&1900001], diamonds);
        assert!(planted_wheat(&home).get("Timer").is_none());
        assert!(apply(&mut state, &mut home, 1803, &[vec![2, field, 1803]]).is_empty());
        // 5 + 2 from clearing the starter field - 1 planted + 2 harvested.
        assert_eq!(home.avatar_stats[&400001], 8);
    }
}

#[test]
fn crop_speed_up_without_diamonds_is_rejected() {
    let (mut home, mut state) = farm_with_planted_wheat(3);
    home.avatar_stats.insert(1900001, 0);
    let field = state
        .objects
        .iter()
        .find(|o| o.value["ID"] == 400001)
        .unwrap()
        .instance;
    let notes = apply(&mut state, &mut home, 1802, &[vec![24, field, 1802]]);
    assert!(notes[0].contains("insufficient diamonds"));
    assert!(timers::remaining(&planted_wheat(&home)["Timer"]) > 0);
}

#[test]
fn early_harvest_is_credited_with_a_warning() {
    let (mut home, mut state) = farm_with_planted_wheat(1);
    let field = state
        .objects
        .iter()
        .find(|o| o.value["ID"] == 400001)
        .unwrap()
        .instance;
    let notes = apply(&mut state, &mut home, 100, &[vec![2, field, 100]]);
    assert!(notes[0].contains("growth left"), "{notes:?}");
    // 5 + 2 from clearing the starter field - 1 planted + 2 harvested.
    assert_eq!(home.avatar_stats[&400001], 8);
}

#[test]
fn harvest_is_credited_once_even_across_interrupted_clear() {
    let mut home = crate::game::starter::new_home().unwrap();
    let mut state = Replay::new(&home).unwrap();
    let commands = [vec![2, 400000, 1], vec![22, 400000, 1], vec![2, 400000, 1]];
    assert!(apply(&mut state, &mut home, 304, &commands).is_empty());
    assert_eq!(home.avatar_stats[&400001], 2);
    assert_eq!(home.avatar_stats[&1900003], 1);
    let after = home.clone();
    assert_eq!(
        apply(&mut state, &mut home, 304, &commands),
        ["duplicate turn ignored"]
    );
    assert_eq!(home, after);
    let mut reconnect = Replay::new(&home).unwrap();
    assert!(apply(&mut reconnect, &mut home, 304, &[vec![2, 400000, 1]])
        .iter()
        .any(|s| s.contains("empty field")));
    assert_eq!(home.avatar_stats[&400001], 2);
}
