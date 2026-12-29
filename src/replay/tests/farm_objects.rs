//! Buying, moving, painting and storing farm objects.
use super::*;

#[test]
fn flip_object_is_saved_and_toggles_after_reload() {
    let mut home = crate::game::starter::new_home().unwrap();
    let mut state = Replay::new(&home).unwrap();
    let instance = state.objects[0].instance;
    let original = state.objects[0].value.clone();
    assert!(apply(&mut state, &mut home, 304, &[vec![53, instance, 1]]).is_empty());
    assert_eq!(home.c["Objects"][0]["Mirrored"], true);
    let saved = serde_json::to_vec(&home).unwrap();
    let mut home: HomeData = serde_json::from_slice(&saved).unwrap();
    let mut state = Replay::new(&home).unwrap();
    assert!(apply(&mut state, &mut home, 607, &[vec![53, instance, 2]]).is_empty());
    assert_eq!(home.c["Objects"][0], original);
    let before = home.clone();
    assert!(!apply(&mut state, &mut home, 910, &[vec![53, 99999999, 3]]).is_empty());
    assert_same_except_offer_age(home, before);
}

#[test]
fn construction_selector_and_bakery_purchase_finish_claim() {
    for (name, site) in [
        ("Bakery", 2100001),
        ("Hammermill", 2100001),
        ("Dairy", 2100000),
        ("ChickenHabitat", 2100003),
    ] {
        let row = tables()
            .values()
            .flatten()
            .find(|r| r.get("Name").is_some_and(|n| n == name))
            .unwrap();
        assert_eq!(construction_site(row).unwrap(), site, "{name}");
    }
    for instant in [false, true] {
        let mut home = crate::game::starter::new_home().unwrap();
        // Match the captured world: the starter tent has already been claimed.
        for object in home.c["Objects"].as_array_mut().unwrap() {
            if object["ID"] == 2100003 {
                *object = json!({"ID":1100000,"X":12,"Y":21});
            }
        }
        home.avatar_stats.insert(1900000, 1000);
        home.avatar_stats.insert(1900001, 10);
        home.avatar_stats.insert(1900002, 3);
        let mut state = Replay::new(&home).unwrap();
        let command = schema_command(
            4,
            vec![
                json!(600000),
                json!(-1),
                json!(20 * 512),
                json!(25 * 512),
                json!(true),
                json!(false),
                json!(0),
            ],
        );
        state.execute(&mut home, &command).unwrap();
        assert_eq!(home.avatar_stats.get(&1900003).copied().unwrap_or(0), 0);
        let site = state
            .objects
            .iter()
            .find(|o| o.instance == 2100000)
            .unwrap();
        assert_eq!(
            site.value,
            json!({"ID":2100001,"X":20,"Y":25,"Mirrored":true,"TargetData":600000,"ConstructionTimer":{"StartSeconds":10,"TicksLeft":151}})
        );
        if instant {
            assert!(apply(&mut state, &mut home, 0, &[vec![16, 2100000, 0]]).is_empty());
        } else {
            assert!(apply(&mut state, &mut home, 330, &[]).is_empty());
        }
        assert!(apply(&mut state, &mut home, 330, &[vec![17, 2100000, 330]]).is_empty());
        assert_eq!(home.avatar_stats[&1900001], if instant { 9 } else { 10 });
        assert_eq!(home.avatar_stats[&1900003], 3);
        assert_eq!(
            home.c["Objects"].as_array().unwrap().last().unwrap(),
            &json!({"ID":600000,"X":20,"Y":25,"Mirrored":true})
        );
    }
}

#[test]
fn captured_move_preserves_instance_and_persists_position() {
    let mut home = crate::game::starter::new_home().unwrap();
    let mut state = Replay::new(&home).unwrap();
    let instance = state
        .create(json!({"ID":400002,"X":21,"Y":23,"Mirrored":true}))
        .unwrap();
    assert_eq!(instance, 400006);
    let bytes = vec![
        0x8e, 0x0e, 0xc2, 0xfc, 0x90, 0xd2, 0x03, 0x01, 0x03, 0x86, 0xea, 0x30, 0x00, 0xc0,
        0x78, 0x00, 0x15, 0x17, 0x82, 0xea, 0x30, 0xbf, 0x0a,
    ];
    let turn = EndClientTurn::parse(&bytes).unwrap();
    let stats = home.avatar_stats.clone();
    let next = state.next.clone();
    assert!(state.apply(&mut home, &turn, &bytes).is_empty());
    assert_eq!(
        state.objects[state.position(instance as i32).unwrap()].value,
        json!({"ID":400002,"X":21,"Y":22,"Mirrored":true})
    );
    assert_eq!(state.next, next);
    assert_eq!(without_offer_stats(&home.avatar_stats), stats);
    let saved = serde_json::to_vec(&home).unwrap();
    let restored: HomeData = serde_json::from_slice(&saved).unwrap();
    assert_eq!(
        restored.c["Objects"].as_array().unwrap().last().unwrap()["Y"],
        22
    );
}

#[test]
fn animal_purchase_saves_relative_tiles_and_clamps_to_habitat() {
    let mut home = crate::game::starter::new_home().unwrap();
    home.avatar_stats.insert(1900000, 1000);
    home.avatar_stats.insert(1900002, 3);
    let mut state = Replay::new(&home).unwrap();
    state
        .execute(
            &mut home,
            &schema_command(17, vec![json!(2100000), json!(0)]),
        )
        .unwrap();
    let habitat = state.position(1100000).unwrap();
    assert_eq!(state.objects[habitat].value["X"], 13);
    assert_eq!(state.objects[habitat].value["Y"], 21);
    for (x, y, expected) in [
        (14 * 512 + 351, 22 * 512 + 218, (1, 1)),
        (14 * 512 + 375, 21 * 512 + 250, (1, 0)),
        (13 * 512 + 346, 22 * 512 + 400, (0, 1)),
        (-1, 100 * 512, (0, 2)),
    ] {
        state
            .execute(
                &mut home,
                &schema_command(
                    5,
                    vec![
                        json!(1300000),
                        json!(x),
                        json!(y),
                        json!(1100000),
                        json!(false),
                        json!(0),
                    ],
                ),
            )
            .unwrap();
        let animal = state.objects.last().unwrap();
        assert_eq!(
            (
                animal.value["X"].as_i64().unwrap(),
                animal.value["Y"].as_i64().unwrap()
            ),
            expected
        );
        assert_eq!(animal.value["AnimalHabitatIndex"], 0);
    }
    let saved = serde_json::to_vec(&home).unwrap();
    let reloaded = Replay::new(&serde_json::from_slice::<HomeData>(&saved).unwrap()).unwrap();
    assert_eq!(
        reloaded.objects.last().unwrap().value,
        state.objects.last().unwrap().value
    );
}

#[test]
fn paint_claim_purchase_and_rollback() {
    let mut home = crate::game::starter::new_home().unwrap();
    home.avatar_stats.insert(1900000, 1000);
    home.avatar_stats.insert(1900002, 3);
    let mut state = Replay::new(&home).unwrap();
    state
        .execute(
            &mut home,
            &schema_command(25, vec![json!(1000000), json!(2), json!(1)]),
        )
        .unwrap();
    assert_eq!(
        home.c["Objects"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["ID"] == 1000000)
            .unwrap()["BrokenParts"][2],
        false
    );
    state
        .execute(
            &mut home,
            &schema_command(17, vec![json!(2100000), json!(1)]),
        )
        .unwrap();
    assert!(!state.objects.iter().any(|o| o.value["ID"] == 2100003));
    state
        .execute(
            &mut home,
            &schema_command(
                4,
                vec![
                    json!(400000),
                    json!(-1),
                    json!(20 * 512),
                    json!(25 * 512),
                    json!(false),
                    json!(false),
                    json!(1),
                ],
            ),
        )
        .unwrap();
    assert_eq!(home.avatar_stats[&1900000], 999);
    state
        .execute(
            &mut home,
            &schema_command(
                5,
                vec![
                    json!(1300000),
                    json!(12 * 512 + 256),
                    json!(21 * 512),
                    json!(1100000),
                    json!(false),
                    json!(2),
                ],
            ),
        )
        .unwrap();
    let animal = state
        .objects
        .iter()
        .find(|o| o.instance == 1300000)
        .unwrap();
    assert_eq!(animal.value["AnimalHabitatIndex"], 0);
    assert_eq!(animal.value["X"], 0);
    assert_eq!(animal.value["Y"], 0);
    assert_eq!(home.avatar_stats[&1900000], 989);
    // Real command parsing includes two packed bools for purchase 4.
    let mut w = Writer::new();
    w.vint(304).vint(0).vint(1).vint(4).vint(400000);
    w.raw(&[0x7f])
        .vint(512 * 26)
        .vint(512 * 25)
        .raw(&[1]) // Mirrored=true, temporary shop object=false.
        .vint(1);
    let bytes = w.into_bytes();
    let t = EndClientTurn::parse(&bytes).unwrap();
    assert_eq!(t.decoded.len(), 1);
    assert!(state.apply(&mut home, &t, &bytes).is_empty());
    assert_eq!(home.avatar_stats[&1900000], 988);
    let placed = home.c["Objects"].as_array().unwrap().last().unwrap();
    assert_eq!(placed, &json!({"ID":400000,"X":26,"Y":25,"Mirrored":true}));
    // The saved home retains orientation when its replay world is loaded again.
    let saved = serde_json::to_vec(&home).unwrap();
    let restored: HomeData = serde_json::from_slice(&saved).unwrap();
    let reloaded = Replay::new(&restored).unwrap();
    assert_eq!(&reloaded.objects.last().unwrap().value, placed);
    let before = home.clone();
    assert!(!apply(&mut state, &mut home, 607, &[vec![1, 999999, 400001, 2]]).is_empty());
    assert_same_except_offer_age(home, before);
}

#[test]
fn decoration_storage_round_trip_uses_stock_for_all_three_classes() {
    // Coin-priced, diamond-priced and voucher-priced decorations,
    // along with a fence and a ditch.
    for id in [300000, 300164, 300018, 4800000, 17000000] {
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.insert(1900002, 40);
        home.avatar_stats.insert(1900003, 0);
        home.avatar_stats.insert(1900000, 1000);
        home.avatar_stats.insert(1900001, 1000);
        let voucher = definition(id).unwrap().get("Vouchers").filter(|name| !name.is_empty());
        if let Some(voucher) = voucher {
            let (voucher_id, _) = crate::game::starter::resolve(voucher).unwrap();
            home.avatar_stats.insert(voucher_id, 10);
        }
        home.c["Objects"] = json!([
            {"ID":id,"X":10,"Y":25},
            {"ID":400000,"X":12,"Y":25},
            {"ID":id,"X":13,"Y":25}
        ]);
        let mut replay = Replay::new(&home).unwrap();
        assert!(apply(&mut replay, &mut home, 0, &[]).is_empty());
        let before = home.avatar_stats.clone();
        let instance = id / 100000 * 100000;
        assert!(apply(&mut replay, &mut home, 0, &[vec![93, instance, 0]]).is_empty());
        assert_eq!(home.avatar_stats[&id], 1);
        let mut expected = before.clone();
        expected.insert(id, 1);
        assert_eq!(home.avatar_stats, expected);
        // Tom and his box follow; this level has unlocked them.
        assert_eq!(json!(home.c["Objects"].as_array().unwrap()[..2]), json!([
            {"ID":400000,"X":12,"Y":25},
            {"ID":id,"X":13,"Y":25}
        ]));
        assert_eq!(replay.objects[1].instance, instance + 1);

        let saved: HomeData = serde_json::from_slice(&serde_json::to_vec(&home).unwrap()).unwrap();
        let message = saved.message();
        let decoded = OwnHomeData::from_bytes(&message.to_bytes()).unwrap();
        assert_eq!(decoded.avatar_stats[&id], 1);
        assert_eq!(decoded.helper_inventory, saved.helper_inventory);
        let mut reloaded = Replay::new(&saved).unwrap();
        assert_eq!(reloaded.objects[1].instance, instance);

        let placement = |tick: u32, x: u32, flags: u8| {
            let mut w = Writer::new();
            w.vint(tick).vint(0).vint(1).vint(4).vint(id);
            w.raw(&[0x7f]).vint(x * 512).vint(25 * 512).raw(&[flags]).vint(tick);
            w.into_bytes()
        };
        let invalid = placement(0, 85, 1);
        assert!(!replay.apply(&mut home, &EndClientTurn::parse(&invalid).unwrap(), &invalid).is_empty());
        assert_eq!(home.avatar_stats, expected);
        let bytes = placement(0, 26, 1);
        let turn = EndClientTurn::parse(&bytes).unwrap();
        assert!(replay.apply(&mut home, &turn, &bytes).is_empty());
        expected.insert(id, 0);
        assert_eq!(home.avatar_stats, expected);
        assert_eq!(replay.objects.last().unwrap().instance, instance + 2);
        assert_eq!(
            home.c["Objects"].as_array().unwrap().last().unwrap(),
            &json!({"ID":id,"X":26,"Y":25,"Mirrored":true})
        );
        let mut restored = saved;
        assert!(reloaded.apply(&mut restored, &turn, &bytes).is_empty());
        assert_eq!(restored.avatar_stats, expected);
        assert_eq!(restored.c, home.c);

        // With stock exhausted, the identical command is a paid purchase.
        let bytes = placement(1, 27, 0);
        let turn = EndClientTurn::parse(&bytes).unwrap();
        assert!(replay.apply(&mut home, &turn, &bytes).is_empty());
        let row = definition(id).unwrap();
        assert_eq!(home.avatar_stats[&id], 0);
        assert_eq!(home.avatar_stats[&1900000], before[&1900000] - purchase_price(row, 2).unwrap());
        assert_eq!(home.avatar_stats[&1900001], before[&1900001] - number(row, "DiamondPrice").unwrap());
        assert_eq!(home.avatar_stats[&1900003], before[&1900003] + number(row, "BuyExp").unwrap());
        let rate = number(level_row(before[&1900002]).unwrap(), "DiamondsToCoinsRate").unwrap();
        assert_eq!(
            home.avatar_stats[&1900023],
            before.get(&1900023).copied().unwrap_or(0) + purchase_price(row, 2).unwrap()
                + number(row, "DiamondPrice").unwrap() * rate / 100
        );
        if let Some(voucher) = voucher {
            let (voucher_id, _) = crate::game::starter::resolve(voucher).unwrap();
            assert_eq!(
                home.avatar_stats[&voucher_id],
                before[&voucher_id] - number(row, "VoucherCount").unwrap()
            );
        }
    }
}

#[test]
fn decoration_storage_rejects_invalid_instances_without_creating_stock() {
    let mut home = crate::game::starter::new_home().unwrap();
    home.c["Objects"] = json!([
        {"ID":300164,"X":10,"Y":25},
        {"ID":400000,"X":12,"Y":25}
    ]);
    let mut replay = Replay::new(&home).unwrap();
    assert!(apply(&mut replay, &mut home, 0, &[]).is_empty());
    let before = home.clone();
    let notes = apply(&mut replay, &mut home, 0, &[vec![93, 400000, 0], vec![93, 300001, 0]]);
    assert_eq!(notes.len(), 2);
    assert!(notes[0].contains("cannot be stored"));
    assert!(notes[1].contains("not found"));
    assert_eq!(home, before);
    assert!(apply(&mut replay, &mut home, 0, &[vec![93, 300000, 0]]).is_empty());
    let after = home.clone();
    assert!(!apply(&mut replay, &mut home, 1, &[vec![93, 300000, 1]]).is_empty());
    assert_eq!(home, after);
}

#[test]
fn temporary_shop_object_flag_rejects_placement_before_payment() {
    let mut home = crate::game::starter::new_home().unwrap();
    home.avatar_stats.insert(1900000, 1000);
    home.avatar_stats.insert(1900002, 3);
    let mut state = Replay::new(&home).unwrap();
    let before = home.clone();
    let placement = |flags| {
        let mut w = Writer::new();
        w.vint(0).vint(0).vint(1).vint(4).vint(400000);
        w.raw(&[0x7f])
            .vint(512 * 26)
            .vint(512 * 25)
            .raw(&[flags])
            .vint(0);
        w.into_bytes()
    };
    // Both combinations with the second packed boolean set are rejected.
    for flags in [2, 3] {
        let bytes = placement(flags);
        let notes = state.apply(&mut home, &EndClientTurn::parse(&bytes).unwrap(), &bytes);
        assert_eq!(notes.len(), 1);
        assert!(notes[0].contains("TempShopObject feature disabled (client error 0xb)"));
        assert_eq!(home, before);
    }
    let bytes = placement(0);
    assert!(state.apply(&mut home, &EndClientTurn::parse(&bytes).unwrap(), &bytes).is_empty());
    assert_eq!(home.avatar_stats[&1900000], 999);
    assert_eq!(
        home.c["Objects"].as_array().unwrap().last().unwrap(),
        &json!({"ID":400000,"X":26,"Y":25})
    );
}

#[test]
fn diamond_decoration_counts_as_its_worth_in_coins() {
    let mut home = crate::game::starter::new_home().unwrap();
    home.avatar_stats.extend([(1900001, 100), (1900002, 13)]);
    home.avatar_stats.remove(&1900023);
    let mut replay = Replay::new(&home).unwrap();
    let fields = vec![json!(300164), json!(-1), json!(5632), json!(5120), json!(false), json!(false), json!(0)];
    replay.execute(&mut home, &schema_command(4, fields)).unwrap();
    assert_eq!(home.avatar_stats[&1900001], 10);
    // 90 diamonds at 928 coins per 100, as in a recorded session.
    assert_eq!(home.avatar_stats[&1900023], 835);
}
