use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

use serde_json::{Value, json};

use super::{Account, Balance, StorageConfig, Store, model::Counter};
use crate::{
    game::{
        home::HomeData,
        neighborhood::{
            Entry, Inbox, InboxKind, LEADER, Member, Neighborhood, Neighborhoods, Report, Settings,
            StreamKind,
        },
    },
    protocol::{Message, messages::RoadsideStand, stream::Writer},
};

pub(super) const PLAYER: u64 = u64::MAX - 2;
const ITEM: u32 = 400001;

pub(super) fn initial() -> HomeData {
    HomeData::default()
}

pub(super) fn source() -> (PathBuf, HomeData, Neighborhoods) {
    let (store, root) = super::test_store("storage-migration");
    drop(store);
    fs::create_dir_all(root.join(PLAYER.to_string())).unwrap();
    let account = Account {
        id: PLAYER,
        pass_token: "client\0token".into(),
        created_at: "2026-01-02T03:04:05Z".into(),
    };
    fs::write(
        root.join("accounts.json"),
        serde_json::to_vec(&json!({"accounts":[account]})).unwrap(),
    )
    .unwrap();
    let mut home = HomeData {
        farm_name: Some("Test farm".into()),
        avatar_stats: BTreeMap::from([
            (1900000, 750),
            (1900002, 10),
            (1900003, 8),
            (1900008, 1),
            (1900131, 25),
            (ITEM, 17),
        ]),
        helper_inventory: [BTreeMap::from([(1500000, 4)]), BTreeMap::new()],
        tutorial_words: [17, 0, 8, 0, 0, 0],
        predefined_orders: 7,
        timer_saved_at_ms: Some(1_234),
        roadside_saved_at_ms: Some(2_345),
        roadside_stands: vec![RoadsideStand {
            item: ITEM,
            quantity: 3,
            price: 8,
            buyer: Some(u64::MAX),
            advertised: true,
        }],
        construction_speed_up_costs: BTreeMap::from([(1100000, 1)]),
        replay_state: json!({"ObjectStates":[{"serial": 8}, {"serial": 4}], "Seed": 34}),
        a: json!({"z":1,"a":2}),
        b: json!({"Season":"test"}),
        c: json!({"Objects":[{"X":2,"Y":4,"ID":3500000}, {"Y":5,"ID":400000,"X":1,"Timer":{"TicksLeft":23}},null],
                  "ObjectVersion":2,"TileMapWidth":85,"TileMapHeight":71}),
        ..initial()
    };
    fs::write(
        root.join(PLAYER.to_string()).join("home.json"),
        serde_json::to_vec_pretty(&home).unwrap(),
    )
    .unwrap();
    crate::game::home::merge_free_balances(&mut home.avatar_stats);
    let mut turns = (0..103)
        .map(|turn| format!("{{\"turn\":{turn}}}\n"))
        .collect::<Vec<_>>();
    turns.insert(25, "{partial\n".into());
    fs::write(
        root.join(PLAYER.to_string()).join("turns.jsonl"),
        turns.concat(),
    )
    .unwrap();
    fs::write(
        root.join(".hd-development-resets.json"),
        json!({PLAYER.to_string(): 60_000}).to_string(),
    )
    .unwrap();

    let neighborhood = Neighborhood {
        id: 1,
        settings: Settings {
            name: "Storage Club".into(),
            motto: "Farm together".into(),
            description: String::new(),
            badge: [42, 3, 9],
            kind: 1,
            min_level: 10,
            flag: true,
            language: "EN".into(),
            tags: 0x208,
        },
        members: BTreeMap::from([(
            PLAYER,
            Member {
                name: "Test farm".into(),
                role: LEADER,
                level: 10,
                joined_at: 20,
            },
        )]),
        stream: vec![
            Entry {
                id: 7,
                author: PLAYER,
                name: "Test farm".into(),
                role: LEADER,
                level: 10,
                created_at: 20,
                kind: StreamKind::Chat("hello\0world".into()),
                seen: BTreeSet::from([PLAYER]),
            },
            Entry {
                id: 8,
                author: PLAYER,
                name: "Test farm".into(),
                role: LEADER,
                level: 10,
                created_at: 20,
                kind: StreamKind::Event {
                    kind: 4,
                    other_id: 0,
                    other_name: String::new(),
                },
                seen: BTreeSet::new(),
            },
        ],
        requests: BTreeMap::from([(7, 9)]),
    };
    let social = Neighborhoods {
        next_id: 1,
        groups: BTreeMap::from([(1, neighborhood)]),
        inbox: BTreeMap::from([
            (PLAYER, vec![]),
            (
                7,
                vec![Inbox {
                    id: 1,
                    neighborhood: 1,
                    name: "Storage Club".into(),
                    badge: [42, 3, 9],
                    actor: PLAYER,
                    actor_name: "Test farm".into(),
                    kind: InboxKind::Invitation,
                }],
            ),
        ]),
        next_join_at: BTreeMap::from([(7, 2345)]),
        join_delay_level: BTreeMap::from([(8, 2)]),
        reports: vec![Report {
            reporter: PLAYER,
            target: 7,
            entry: 7,
            reason: 2,
        }],
        player_social: crate::game::player_social::State {
            players: BTreeMap::from([(PLAYER, crate::game::player_social::Player {
                refuse_requests: true,
                following: BTreeSet::from([7]),
                ..Default::default()
            })]),
            ..Default::default()
        },
    };
    fs::write(
        root.join("neighborhoods.json"),
        serde_json::to_vec(&social).unwrap(),
    )
    .unwrap();
    (root, home, social)
}

pub(super) fn verify_backend(store: &Store, home: &HomeData, social: &Neighborhoods) {
    assert_eq!(
        store.home(PLAYER).unwrap().message().to_bytes(),
        home.message().to_bytes()
    );
    assert_eq!(&store.home(PLAYER).unwrap(), home);
    let mut delivered = home.clone();
    delivered.clock = 1_767_326_645;
    store.replace_home(PLAYER, delivered).unwrap();
    assert_eq!(&store.home(PLAYER).unwrap(), home);
    let account = store
        .login(&{
            let mut credentials = Writer::new();
            credentials.long(PLAYER).string("client\0token");
            credentials.into_bytes()
        })
        .unwrap();
    assert_eq!(account.created_at, "2026-01-02T03:04:05Z");
    assert_eq!(account.pass_token, "client\0token");
    assert_eq!(store.lock().unwrap().load_neighborhoods().unwrap(), *social);
    let turns = store.turns(PLAYER).unwrap();
    assert_eq!(turns.as_array().unwrap().len(), 100);
    assert_eq!(turns[0]["turn"], 3);
    assert_eq!(turns[99]["turn"], 102);
    assert_eq!(store.progress(PLAYER).unwrap().coins, 775);
    assert_eq!(store.inventory_quantity(PLAYER, ITEM).unwrap(), 17);

    let invalid = [
        (Counter::Balance(Balance::Coins), -1),
        (Counter::Inventory(ITEM), -18),
    ];
    assert!(
        store
            .lock()
            .unwrap()
            .adjust_counters(PLAYER, &invalid)
            .is_err()
    );
    assert_eq!(store.progress(PLAYER).unwrap().coins, 775);
    assert!(store.adjust_inventory(PLAYER, 1900000, 1).is_err());
    assert_eq!(store.adjust_inventory(PLAYER, ITEM, 5).unwrap(), 22);
    assert_eq!(
        store.adjust_balance(PLAYER, Balance::Coins, -20).unwrap(),
        755
    );
    store.rename_home(PLAYER, "Updated farm".into()).unwrap();
    assert!(store.move_object(PLAYER, 2, 6, 9).is_err());
    store.move_object(PLAYER, 1, 6, 9).unwrap();
    let updated = store.home(PLAYER).unwrap();
    assert_eq!(updated.farm_name.as_deref(), Some("Updated farm"));
    assert_eq!(updated.c["Objects"][1]["X"], 6);
    assert_eq!(updated.c["Objects"][1]["Y"], 9);
    assert_eq!(
        updated.c["Objects"][1]["Timer"],
        home.c["Objects"][1]["Timer"]
    );
    assert_eq!(updated.replay_state, home.replay_state);
    assert_eq!(updated.helper_inventory, home.helper_inventory);
    assert_eq!(updated.roadside_stands, home.roadside_stands);
    let mut backend = store.lock().unwrap();
    assert!(
        !backend
            .reset_home(
                PLAYER,
                &super::model::Farm::from_home(initial()).unwrap(),
                89_999
            )
            .unwrap()
    );
    assert_eq!(backend.load_home(PLAYER).unwrap(), updated);
}

fn destination(root: &Path) -> PathBuf {
    root.join("converted").join("accounts.json")
}

#[test]
fn file_migration_reopens_with_identical_snapshot_and_accepts_hand_edits() {
    let (root, home, social) = source();
    let path = destination(&root);
    let target = StorageConfig::File {
        accounts_file: path.clone(),
    };
    assert_eq!(
        target
            .migrate_from_file(root.join("accounts.json"))
            .unwrap(),
        1
    );
    let store = super::open_file(path.clone(), initial()).unwrap();
    verify_backend(&store, &home, &social);
    assert!(super::open_file(path.clone(), initial()).is_err());
    drop(store);

    let home_path = path
        .parent()
        .unwrap()
        .join(PLAYER.to_string())
        .join("home.json");
    let mut edited: Value = serde_json::from_slice(&fs::read(&home_path).unwrap()).unwrap();
    assert_eq!(edited["version"], 1);
    assert_eq!(edited["balances"]["coins"], 755);
    assert_eq!(edited["inventory"][super::json_save::data_name(ITEM)], 22);
    edited["balances"]["coins"] = json!(901);
    edited["balances"]["roadside_coins"] = json!(17);
    edited["inventory"][super::json_save::data_name(ITEM)] = json!(5);
    fs::write(&home_path, serde_json::to_vec_pretty(&edited).unwrap()).unwrap();
    let store = super::open_file(path.clone(), initial()).unwrap();
    assert_eq!(store.progress(PLAYER).unwrap().coins, 918);
    assert_eq!(store.inventory_quantity(PLAYER, ITEM).unwrap(), 5);
    assert_eq!(store.adjust_balance(PLAYER, Balance::Coins, -8).unwrap(), 910);
    drop(store);
    assert_eq!(super::open_file(path.clone(), initial()).unwrap().progress(PLAYER).unwrap().coins, 910);
    let normalized: Value = serde_json::from_slice(&fs::read(&home_path).unwrap()).unwrap();
    assert!(normalized["balances"]["roadside_coins"].is_null());

    edited["progress"]["level"] = json!(0);
    fs::write(&home_path, serde_json::to_vec_pretty(&edited).unwrap()).unwrap();
    let error = super::open_file(path, initial()).err().unwrap();
    assert!(format!("{error:#}").contains("level must be in"));
    assert_eq!(
        super::load_home(&root.join(PLAYER.to_string()).join("home.json")).unwrap(),
        home
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn editable_format_rejects_duplicate_inventory_keys_and_unknown_versions() {
    let save = br#"{"version":1,"inventory":{"id:400001":1,"id:400001":2},"map":{}}"#;
    let err = super::decode_home(save).unwrap_err();
    assert!(err.to_string().contains("duplicate game identifier"));
    let err = super::decode_home(br#"{"version":99,"map":{}}"#).unwrap_err();
    assert!(err.to_string().contains("unsupported farm save version 99"));
}
