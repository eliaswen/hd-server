//! Turns in the player's own town.
use super::*;
use serde_json::json;

#[test]
fn town_turns_are_saved_and_leave_the_farm_alone() {
    let (store, dir) = crate::storage::test_store("town-turns");
    let cfg = Config {
        accounts: Some(store.clone()), account_home: true,
        after_ready: Config::default_after_ready(), ..config()
    };
    let client = TestClient::new(&cfg.secret);
    let mut session = Session::new(&cfg);
    let hello = session.handle(&TestClient::hello()).unwrap();
    let login = session.handle(&client.login(&hello.replies[0])).unwrap();
    let (login, mut cipher) = client.login_ok(&login.replies[0]);
    let id = login.account_id;
    let mut home = crate::game::starter::new_home().unwrap();
    home.avatar_stats.insert(1900002, 34);
    home.c["Objects"].as_array_mut().unwrap().push(json!({"ID": 13000001, "X": 20, "Y": 42}));
    home.replay_state["Town"] = json!({"TileMapWidth": 60, "TileMapHeight": 32, "ObjectVersion": 0, "Objects": [
        {"ID": 13800000, "X": 13, "Y": 8},
        {"ID": 13700000, "X": 19, "Y": 16},
        {"ID": 13500000, "X": -28, "Y": 21, "State": 1, "RandomSeed": 5, "Passengers": 3},
    ]});
    store.replace_home(id, home).unwrap();
    session.handle(&cipher.send(10366, &[])).unwrap();
    let entered = session.handle(&cipher.send(19214, &[])).unwrap();
    assert_eq!(entered.replies[0].msg_type, 26650);
    let train = |home: &crate::game::home::HomeData| home.replay_state["Town"]["Objects"].as_array().unwrap().iter()
        .find(|o| o["ID"] == 13500000).unwrap()["State"].clone();
    // Timers go on in real time.
    let farm = |home: &crate::game::home::HomeData| home.c["Objects"].as_array().unwrap().iter()
        .map(|o| [&o["ID"], &o["X"], &o["Y"], &o["Phase"], &o["State"]].map(Clone::clone)).collect::<Vec<_>>();
    let before = store.home(id).unwrap();
    assert_eq!(train(&before), 1);
    // Calling the train is only possible here, and a farm command is not.
    let turn = crate::replay::tests::turn(10, &[vec![146, 10]]);
    session.handle(&cipher.send(11292, &turn)).unwrap();
    let harvest = crate::replay::tests::turn(20, &[vec![2, 400001, 20]]);
    session.handle(&cipher.send(11292, &harvest)).unwrap();
    let after = store.home(id).unwrap();
    assert_eq!(train(&after), 2);
    assert_eq!(farm(&after), farm(&before));
    // It is still there after going home and connecting again.
    session.handle(&cipher.send(10366, &[])).unwrap();
    drop(session);
    assert_eq!(train(&store.town_for_delivery(id, true).unwrap().unwrap()), 2);
    std::fs::remove_dir_all(dir).unwrap();
}
