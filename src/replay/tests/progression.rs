//! XP, level-ups and tolerance of bad turns.
use super::*;

#[test]
fn first_tutorial_painting_and_collects_reach_level_two() {
    let mut home = crate::game::starter::new_home().unwrap();
    let mut state = Replay::new(&home).unwrap();
    let mut commands: Vec<Vec<u32>> = (400000..400006).map(|id| vec![2, id, 1]).collect();
    for (building, count) in [(1000000, 6), (1400000, 6), (1800000, 4)] {
        for part in 0..count {
            commands.push(vec![25, building, part, 2]);
        }
    }
    assert!(apply(&mut state, &mut home, 3, &commands).is_empty());
    assert_eq!(home.avatar_stats[&1900002], 1);
    assert_eq!(home.avatar_stats[&1900003], 22); // 6 harvest + 16 paint.
                                                 // Already painted parts cannot grant XP again on another turn.
    assert!(apply(&mut state, &mut home, 4, &[vec![25, 1000000, 0, 4]]).is_empty());
    assert_eq!(home.avatar_stats[&1900003], 22);
    for _ in 0..3 {
        state.create(json!({"ID":1300000,"X":1,"Y":1,"AnimalHabitatIndex":0,"Fed":true,"Timer":null})).unwrap();
    }
    assert!(apply(
        &mut state,
        &mut home,
        5,
        &[
            vec![14, 1300000, 5],
            vec![14, 1300001, 5],
            vec![14, 1300002, 5]
        ]
    )
    .is_empty());
    assert_eq!(home.avatar_stats[&1900002], 2);
    assert_eq!(home.avatar_stats[&1900003], 1); // 28 total minus 27.
    assert_eq!(home.avatar_stats[&1900000], 435);
    assert_eq!(home.avatar_stats[&400002], 4);
    let message = home.message();
    assert_eq!(
        OwnHomeData::from_bytes(&message.to_bytes()).unwrap(),
        message
    );
}

#[test]
fn xp_rewards_continuations_multiple_levels_and_threshold_base_xp() {
    let mut stats = BTreeMap::new();
    award_xp(&mut stats, 48).unwrap();
    assert_eq!(stats[&1900002], 4);
    assert_eq!(stats[&1900003], 0);
    assert_eq!(stats[&400002], 4);
    assert_eq!(stats[&1900001], 2);
    assert_eq!(stats[&1900000], 185);
    let mut stats = BTreeMap::from([(1900002, 15), (1900003, 0)]);
    award_xp(&mut stats, 2881).unwrap();
    assert_eq!(stats[&1900002], 16);
    assert_eq!(stats[&1900003], 1);
    let sheep_food = crate::game::starter::resolve("Sheep Food").unwrap().0;
    assert_eq!(stats[&sheep_food], 3);
}

#[test]
fn _claim_awards_xp_once_and_rolls_over_with_rewards() {
    for (target, xp) in [(600000, 3), (600001, 4)] {
        let mut home = crate::game::starter::new_home().unwrap();
        home.c["Objects"] = json!([{"ID":2100001,"TargetData":target,"X":20,"Y":25}]);
        home.avatar_stats.insert(1900002, 1);
        home.avatar_stats.insert(1900003, 26);
        let before_cash = home.avatar_stats[&1900000];
        let mut state = Replay::new(&home).unwrap();
        assert!(apply(&mut state, &mut home, 1, &[vec![16, 2100000, 1]]).is_empty());
        assert_eq!(home.avatar_stats[&1900003], 26); // Speed-up grants nothing.
        assert!(apply(&mut state, &mut home, 2, &[vec![17, 2100000, 2]]).is_empty());
        assert_eq!(home.avatar_stats[&1900002], 2);
        assert_eq!(home.avatar_stats[&1900003], xp - 1);
        assert_eq!(home.avatar_stats[&1900000], before_cash + 85);
        assert_eq!(home.avatar_stats[&400002], 4);
        assert_eq!(home.avatar_stats[&1900029], 1);
        let after = home.clone();
        assert!(!apply(&mut state, &mut home, 3, &[vec![17, 2100000, 3]]).is_empty());
        assert_same_except_offer_age(home.clone(), after);
        let message = home.message();
        assert_eq!(
            OwnHomeData::from_bytes(&message.to_bytes()).unwrap(),
            message
        );
    }
}

#[test]
fn _decoration_purchase_buyexp_and_level_cap() {
    for level in [8, 700] {
        let mut home = crate::game::starter::new_home().unwrap();
        home.c["Objects"] = json!([]);
        home.avatar_stats.insert(1900000, 1000);
        home.avatar_stats.insert(1900002, level);
        home.avatar_stats.insert(1900003, 0);
        let mut state = Replay::new(&home).unwrap();
        state
            .execute(
                &mut home,
                &schema_command(
                    4,
                    vec![
                        json!(300000),
                        json!(-1),
                        json!(512),
                        json!(512),
                        json!(false),
                        json!(false),
                        json!(0),
                    ],
                ),
            )
            .unwrap();
        assert_eq!(
            home.avatar_stats[&1900003],
            if level == 700 { 0 } else { 3 }
        );
        assert_eq!(home.avatar_stats[&1900000], 976);
        assert_eq!(home.avatar_stats[&1900023], 24);
    }
}

#[test]
fn errors_unknown_commands_and_old_ticks_never_suspend_replay() {
    let mut home = crate::game::starter::new_home().unwrap();
    let mut state = Replay::new(&home).unwrap();
    home.avatar_stats.insert(1900000, 777); // External stat edit is no blocker.
    let notes = apply(
        &mut state,
        &mut home,
        304,
        &[vec![9, 1300000, 1], vec![2, 400000, 1]],
    );
    assert_eq!(notes.len(), 1);
    assert!(notes[0].contains("type=9"));
    assert_eq!(home.avatar_stats[&400001], 2);
    assert_eq!(home.avatar_stats[&1900003], 1);
    assert_eq!(home.avatar_stats[&1900000], 777);
    // A failed supported command also skips only itself. Older header ticks
    // are diagnostic, not a reason to discard the next command.
    let notes = apply(
        &mut state,
        &mut home,
        200,
        &[vec![1, 999999, 400001, 2], vec![2, 400001, 2]],
    );
    assert_eq!(notes.len(), 1);
    assert_eq!(home.avatar_stats[&400001], 4);
    // Decode the known prefix, retain an unknown tail, then continue next packet.
    let bytes = turn(607, &[vec![2, 400002, 3], vec![305, 99, 3]]);
    let packet = EndClientTurn::parse(&bytes).unwrap();
    let notes = state.apply(&mut home, &packet, &bytes);
    assert!(!notes.is_empty());
    assert_eq!(home.avatar_stats[&400001], 6);
    assert!(apply(&mut state, &mut home, 910, &[vec![2, 400003, 4]]).is_empty());
    assert_eq!(home.avatar_stats[&400001], 8);
    assert_eq!(home.avatar_stats[&1900003], 4);
}
