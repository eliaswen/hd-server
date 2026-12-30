//! Friends, visited farms, trading and Greg.
use super::*;

#[test]
fn development_friends_act_only_on_session_owner_and_force_reload() {
    use crate::game::dev_friends::{RESET_ID, RESOURCES_ID};
    use crate::protocol::messages::VisitPlayer;
    for enabled in [false, true] {
        for target in [RESET_ID, RESOURCES_ID, 77] {
            let (store, dir) = crate::storage::test_store("development-friends");
            store.set_account_recovery(true);
            let cfg = Config {
                accounts: Some(store.clone()),
                dev_friends: enabled,
                ..config()
            };
            let client = TestClient::new(&cfg.secret);
            let mut session = Session::new(&cfg);
            let hello = session
                .handle(&TestClient::hello())
                .unwrap()
                .replies
                .remove(0);
            let login = session.handle(&client.login(&hello)).unwrap();
            let (account, mut ciphers) = client.login_ok(&login.replies[0]);
            let mut home = store.home(account.account_id).unwrap();
            home.avatar_stats.insert(1900000, 350);
            home.avatar_stats.insert(1900001, 35);
            store
                .replace_home(account.account_id, home.clone())
                .unwrap();
            store.capture_turn(account.account_id, &[0, 0, 0]).unwrap();
            let mut writer = crate::protocol::stream::Writer::new();
            writer.long(77).string("other-user");
            store.login(&writer.into_bytes()).unwrap();
            let other = store.home(77).unwrap();
            let visit = VisitPlayer {
                selector: 0,
                target_account_id: target,
            };
            let step = session
                .handle(&ciphers.send(18485, &visit.to_bytes()))
                .unwrap();
            let acts = enabled && target != 77;
            assert!(!step.close);
            assert!(step.deferred.is_empty());
            assert!(!step.replies.iter().any(|f| f.msg_type == 29950));
            if acts {
                assert_eq!(step.replies.len(), 1);
                assert_eq!(step.replies[0].msg_type, 26017);
                let snapshot =
                    OwnHomeData::from_bytes(&ciphers.receive(&step.replies[0])).unwrap();
                assert_eq!(
                    snapshot,
                    at_clock_of(&snapshot, prepare_own_home(store.home(account.account_id).unwrap())
                        .unwrap()
                        .message())
                );
                assert_eq!(session.mode, Some(1));
                assert!(step.clear_deferred);
            } else {
                assert!(step.replies.is_empty());
            }
            if acts && target == RESET_ID {
                assert!(store.contains(account.account_id).unwrap());
                assert!(
                    dir.join(account.account_id.to_string())
                        .join("home.json")
                        .exists()
                );
                assert!(
                    !dir.join(account.account_id.to_string())
                        .join("turns.jsonl")
                        .exists()
                );
                let mut w = crate::protocol::stream::Writer::new();
                w.long(account.account_id).string(&account.pass_token);
                let recreated = store.login(&w.into_bytes()).unwrap();
                assert_eq!(recreated.id, account.account_id);
                assert_eq!(recreated.pass_token, account.pass_token);
                assert_eq!(
                    store.home(recreated.id).unwrap(),
                    crate::game::home::HomeData::default()
                );
            } else {
                let mut expected = home;
                if acts {
                    expected.avatar_stats.insert(1900000, 10350);
                    expected.avatar_stats.insert(1900001, 10035);
                }
                assert_eq!(store.home(account.account_id).unwrap(), expected);
            }
            assert_eq!(store.home(77).unwrap(), other);
            std::fs::remove_dir_all(dir).unwrap();
        }
    }
}

#[test]
fn _friend_request_preserves_replay_and_return_without_snapshot_resumes_serials() {
    use crate::protocol::messages::AiHomeData;
    let (store, dir) = crate::storage::test_store("-mode");
    let ai = AiHomeData {
        home: OwnHomeData::default(),
    };
    let mut cfg = Config {
        accounts: Some(store.clone()),
        account_home: true,
        progress: crate::game::progression::Overrides {
            tutorial_words: Some([0x55, 1, 0, 0, 0, 0]),
            ..Default::default()
        },
        after_ready_every: false,
        repeat_triggers: vec![19838, 13198],
        ..config()
    };
    cfg.replies.push((13198, vec![Outgoing::new(&ai)]));
    let experimental_modes = [17534, 16986, 19214, 14581, 11833];
    cfg.replies.extend(experimental_modes.map(|kind| (kind, vec![])));
    let client = TestClient::new(&cfg.secret);
    let mut session = Session::new(&cfg);
    let hello = session
        .handle(&TestClient::hello())
        .unwrap()
        .replies
        .remove(0);
    let login = session.handle(&client.login(&hello)).unwrap();
    let (account, mut ciphers) = client.login_ok(&login.replies[0]);
    store
        .replace_home(
            account.account_id,
            crate::game::starter::new_home().unwrap(),
        )
        .unwrap();
    let ready = session.handle(&ciphers.send(10366, &[])).unwrap();
    ciphers.receive(&ready.replies[0]);
    assert_eq!(session.mode, Some(1));
    assert!(session.replay.is_some());
    let harvest = crate::replay::tests::turn(304, &[vec![2, 400000, 1], vec![23, 400000, 1]]);
    session.handle(&ciphers.send(11292, &harvest)).unwrap();
    for _ in 0..2 {
        let friends = session.handle(&ciphers.send(19838, &[])).unwrap();
        assert_eq!(friends.replies.len(), 1);
        assert_eq!(friends.replies[0].msg_type, 26656);
        assert_eq!(ciphers.receive(&friends.replies[0]), [0]);
        assert_eq!(session.mode, Some(1));
        assert!(session.replay.is_some());
    }
    let visit = session.handle(&ciphers.send(13198, &[0])).unwrap();
    assert_eq!(visit.replies.len(), 1);
    assert_eq!(visit.replies[0].msg_type, 28383);
    let mut expected = cfg
        .progress
        .apply(store.home(account.account_id).unwrap().message())
        .unwrap();
    expected.blobs = ai.home.blobs.clone();
    let sent = AiHomeData::from_bytes(&ciphers.receive(&visit.replies[0])).unwrap().home;
    assert_eq!(sent, at_clock_of(&sent, expected));
    // Each visit rereads the account, even without another own-home send.
    let mut updated = store.home(account.account_id).unwrap();
    updated.avatar_stats.insert(1900000, 9876);
    updated.farm_name = Some("Updated visitor".into());
    store
        .replace_home(account.account_id, updated.clone())
        .unwrap();
    let repeat = session.handle(&ciphers.send(13198, &[0])).unwrap();
    let visit_home = AiHomeData::from_bytes(&ciphers.receive(&repeat.replies[0]))
        .unwrap()
        .home;
    let mut expected = cfg.progress.apply(updated.message()).unwrap();
    expected.blobs = ai.home.blobs.clone();
    assert_eq!(visit_home, at_clock_of(&visit_home, expected));
    assert_eq!(session.mode, Some(3));
    assert!(session.replay.is_none());
    assert!(session.away_replay.is_some());
    let before = store.home(account.account_id).unwrap();
    let foreign_turn = crate::replay::tests::turn(607, &[vec![2, 400001, 1]]);
    session.handle(&ciphers.send(11292, &foreign_turn)).unwrap();
    assert_eq!(store.home(account.account_id).unwrap(), before);
    let returned = session.handle(&ciphers.send(10366, &[])).unwrap();
    assert!(returned.replies.is_empty());
    assert!(returned.deferred.is_empty());
    assert_eq!(session.mode, Some(1));
    assert!(session.replay.is_some());
    assert!(session.away_replay.is_none());
    // The client retained its EmptyField instance 400006 during the visit.
    let plant = crate::replay::tests::turn(607, &[vec![1, 400006, 400001, 305]]);
    session.handle(&ciphers.send(11292, &plant)).unwrap();
    assert_eq!(
        store.home(account.account_id).unwrap().avatar_stats[&400001],
        1
    );
    for message in experimental_modes {
        let entered = session.handle(&ciphers.send(message, &[0])).unwrap();
        assert!(entered.replies.is_empty());
        assert!(session.replay.is_none());
        if matches!(message, 19214 | 14581) {
            let before = store.home(account.account_id).unwrap();
            let harvest = crate::replay::tests::turn(920, &[vec![2, 400001, 1]]);
            session.handle(&ciphers.send(11292, &harvest)).unwrap();
            assert!(store.home(account.account_id).unwrap() == before, "town turn changed the farm in mode {:?}", session.mode);
        }
        let returned = session.handle(&ciphers.send(10366, &[])).unwrap();
        assert!(returned.replies.is_empty());
        assert!(session.replay.is_some());
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn player_visit_newspaper_and_roadside_echo() {
    use crate::protocol::messages::{Newspaper, NewspaperRequest, OtherHomeData, VisitPlayer};
    use crate::protocol::stream::Writer;
    let (store, dir) = crate::storage::test_store("player-roadside");
    let cfg = Config {
        accounts: Some(store.clone()), account_home: true, after_ready_every: false,
        after_ready: Config::default_after_ready(), ..config()
    };
    let client = TestClient::new(&cfg.secret);
    let connect = |name: &str| {
        let mut session = Session::new(&cfg);
        let hello = session.handle(&TestClient::hello()).unwrap();
        let login = session.handle(&client.login(&hello.replies[0])).unwrap();
        let (login, mut cipher) = client.login_ok(&login.replies[0]);
        let id = login.account_id;
        let mut home = crate::game::starter::new_home().unwrap();
        home.farm_name = Some(name.into());
        home.avatar_stats.extend([(1900002, 9), (400001, 10)]);
        store.replace_home(id, home).unwrap();
        let ready = session.handle(&cipher.send(10366, &[])).unwrap();
        let home = OwnHomeData::from_bytes(&cipher.receive(&ready.replies[0])).unwrap();
        assert_eq!((home.account_id, home.second_id), (id, id));
        (id, session, cipher)
    };
    let (owner, mut seller, mut seller_cipher) = connect("Seller");
    let (buyer, mut visitor, mut visitor_cipher) = connect("Buyer");

    let mut listing = Writer::new();
    listing.vint(1).vint(0).vint(1).vint(32).raw(&0u16.to_be_bytes())
        .vint(400001).raw(&3u16.to_be_bytes()).vint(10).u8(3).vint(1);
    seller.handle(&seller_cipher.send(11292, &listing.into_bytes())).unwrap();

    let request = NewspaperRequest { phone_layout: true, level: 9, capacity: 36, language: "EN".into() };
    let paper = visitor.handle(&visitor_cipher.send(10219, &request.to_bytes())).unwrap();
    assert_eq!(paper.replies[0].msg_type, 28054);
    let paper = Newspaper::from_bytes(&visitor_cipher.receive(&paper.replies[0])).unwrap();
    assert_eq!(paper.0.len(), 1);
    assert_eq!((paper.0[0].seller, paper.0[0].item, paper.0[0].quantity), (owner, 400001, 3));

    let visit = VisitPlayer { selector: 0, target_account_id: owner };
    let loaded = visitor.handle(&visitor_cipher.send(18485, &visit.to_bytes())).unwrap();
    assert_eq!(loaded.replies[0].msg_type, 29950);
    let loaded = OtherHomeData::from_bytes(&visitor_cipher.receive(&loaded.replies[0])).unwrap();
    assert_eq!((loaded.owner.account_id, loaded.owner.second_id), (owner, owner));
    assert_eq!((loaded.visitor.account_id, loaded.visitor.second_id), (buyer, buyer));
    assert_eq!(loaded.owner.farm_name.as_deref(), Some("Seller"));

    let before = store.home(buyer).unwrap();
    let sabotage = crate::replay::tests::turn(9, &[vec![2, 400000, 1]]);
    visitor.handle(&visitor_cipher.send(11292, &sabotage)).unwrap();
    assert_eq!(store.home(buyer).unwrap(), before);

    let mut buy = Writer::new();
    buy.vint(10).vint(0).vint(1).vint(242).int(400001).int(0).vint(9);
    let responses = visitor.handle(&visitor_cipher.send(11292, &buy.into_bytes())).unwrap();
    assert_eq!(responses.replies.iter().map(|reply| reply.msg_type).collect::<Vec<_>>(), [28430, 23066]);
    let command = visitor_cipher.receive(&responses.replies[0]);
    let reservation = RoadsidePurchaseResult::from_bytes(&visitor_cipher.receive(&responses.replies[1])).unwrap();
    assert_eq!(reservation.kind, 0);
    assert_eq!(store.home(buyer).unwrap(), before);
    assert_eq!(store.home(owner).unwrap().roadside_stands[0].buyer, None);

    let mut bad_command = command.clone();
    let price_byte = bad_command.len() - 3;
    bad_command[price_byte] ^= 1;
    let echo = |bytes: &[u8]| Writer::new().vint(12).vint(0).vint(1).raw(bytes).clone().into_bytes();
    visitor.handle(&visitor_cipher.send(11292, &echo(&bad_command))).unwrap();
    assert_eq!(store.home(buyer).unwrap(), before);
    for _ in 0..2 {
        visitor.handle(&visitor_cipher.send(11292, &echo(&command))).unwrap();
    }
    let purchased = store.home(buyer).unwrap();
    assert_eq!(purchased.avatar_stats[&400001], before.avatar_stats[&400001] + 3);
    assert_eq!(purchased.avatar_stats[&1900000], before.avatar_stats[&1900000] - 10);
    let sold = store.home(owner).unwrap();
    assert_eq!(sold.roadside_stands[0].buyer, Some(buyer));
    assert_eq!(sold.avatar_stats[&1900000], 350);
    let returned = visitor.handle(&visitor_cipher.send(10366, &[])).unwrap();
    assert_eq!(OwnHomeData::from_bytes(&visitor_cipher.receive(&returned.replies[0])).unwrap().account_id, buyer);
    let missing = VisitPlayer { target_account_id: 999, ..visit };
    let refused = visitor.handle(&visitor_cipher.send(18485, &missing.to_bytes())).unwrap();
    assert_eq!(refused.replies[0].msg_type, 26017);
    assert_eq!(OwnHomeData::from_bytes(&visitor_cipher.receive(&refused.replies[0])).unwrap().account_id, buyer);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn roadside_sale_request_persists_and_pays_once_across_reconnect() {
    use crate::protocol::stream::Writer;
    let (store, dir) = crate::storage::test_store("roadside-sale");
    let cfg = Config {
        accounts: Some(store.clone()), account_home: true,
        after_ready: Config::default_after_ready(), after_ready_every: true,
        // Keep both areas available to exercise the sandbox market replay.
        replies: [(14581, vec![]), (17534, vec![])].into_iter().chain(Config::default_replies()).collect(),
        ..config()
    };
    let client = TestClient::new(&cfg.secret);
    let mut session = Session::new(&cfg);
    let hello = session.handle(&TestClient::hello()).unwrap();
    let login = session.handle(&client.login(&hello.replies[0])).unwrap();
    let (account, mut ciphers) = client.login_ok(&login.replies[0]);
    let mut home = crate::game::starter::new_home().unwrap();
    home.avatar_stats.extend([(1900002, 9), (400001, 10)]);
    store.replace_home(account.account_id, home).unwrap();
    let ready = session.handle(&ciphers.send(10366, &[])).unwrap();
    let snapshot = OwnHomeData::from_bytes(&ciphers.receive(&ready.replies[0])).unwrap();
    assert_eq!(snapshot.avatar_stats[&1900008], 4);

    let mut turn = Writer::new();
    turn.vint(1).vint(0).vint(1).vint(32).raw(&0u16.to_be_bytes())
        .vint(400001).raw(&3u16.to_be_bytes()).vint(10).u8(2).vint(1);
    session.handle(&ciphers.send(11292, &turn.into_bytes())).unwrap();
    let listed = store.home(account.account_id).unwrap();
    assert_eq!(listed.roadside_stands[0].quantity, 3);
    assert_eq!(listed.avatar_stats[&400001], 7);
    let request = GregPurchaseRequest { stand: 0, item: 400001, quantity: 3, price: 10 };
    let mismatch = GregPurchaseRequest { price: 9, ..request };
    assert!(session.handle(&ciphers.send(12215, &mismatch.to_bytes())).unwrap().replies.is_empty());
    assert_eq!(store.home(account.account_id).unwrap(), listed);
    let away = session.handle(&ciphers.send(14581, &[0])).unwrap();
    assert!(away.replies.is_empty());
    assert!(session.handle(&ciphers.send(12215, &request.to_bytes())).unwrap().replies.is_empty());
    let ready = session.handle(&ciphers.send(10366, &[])).unwrap();
    let snapshot = OwnHomeData::from_bytes(&ciphers.receive(&ready.replies[0])).unwrap();
    assert_eq!(snapshot.roadside_stands, listed.roadside_stands);
    let reply = session.handle(&ciphers.send(12215, &request.to_bytes())).unwrap();
    assert_eq!(reply.replies[0].msg_type, RoadsideStandSold::TYPE);
    let sold = RoadsideStandSold::from_bytes(&ciphers.receive(&reply.replies[0])).unwrap();
    assert_eq!(sold, RoadsideStandSold { stand: 0, buyer: u64::MAX, seller: account.account_id });
    assert!(session.handle(&ciphers.send(12215, &request.to_bytes())).unwrap().replies.is_empty());
    let saved = store.home(account.account_id).unwrap();
    assert_eq!(saved.roadside_stands[0].buyer, Some(u64::MAX));
    assert_eq!(saved.avatar_stats[&1900000], listed.avatar_stats[&1900000]);
    drop(session);
    let mut session = Session::new(&cfg);
    let hello = session.handle(&TestClient::hello()).unwrap();
    let mut credentials = Writer::new();
    credentials.long(account.account_id).string(&account.pass_token);
    let login = session.handle(&client.login_body(&hello.replies[0], &credentials.into_bytes())).unwrap();
    let (again, mut ciphers) = client.login_ok(&login.replies[0]);
    assert_eq!(again.account_id, account.account_id);
    let ready = session.handle(&ciphers.send(10366, &[])).unwrap();
    let snapshot = OwnHomeData::from_bytes(&ciphers.receive(&ready.replies[0])).unwrap();
    assert_eq!(snapshot.roadside_stands[0].buyer, Some(u64::MAX));
    assert!(session.handle(&ciphers.send(17534, &[0])).unwrap().replies.is_empty());
    let mut turn = Writer::new();
    turn.vint(2).vint(0).vint(1).vint(31).raw(&0u16.to_be_bytes()).vint(2);
    let body = turn.into_bytes();
    session.handle(&ciphers.send(11292, &body)).unwrap();
    session.handle(&ciphers.send(11292, &body)).unwrap();
    let collected = store.home(account.account_id).unwrap();
    assert_eq!(collected.avatar_stats[&1900000], listed.avatar_stats[&1900000] + 10);
    assert_eq!(collected.roadside_stands[0].item, 0);
    // A sale while disconnected must be saved before the next snapshot.
    let mut offline = collected;
    offline.roadside_stands[0] = crate::protocol::messages::RoadsideStand {
        item: 400001, quantity: 1, price: 1, ..Default::default()
    };
    offline.roadside_saved_at_ms = Some(crate::replay::now_ms() - 5 * 3600 * 1000);
    store.replace_home(account.account_id, offline).unwrap();
    drop(session);
    let mut session = Session::new(&cfg);
    let hello = session.handle(&TestClient::hello()).unwrap();
    let mut credentials = Writer::new();
    credentials.long(account.account_id).string(&account.pass_token);
    let login = session.handle(&client.login_body(&hello.replies[0], &credentials.into_bytes())).unwrap();
    let (_, mut ciphers) = client.login_ok(&login.replies[0]);
    let ready = session.handle(&ciphers.send(10366, &[])).unwrap();
    let snapshot = OwnHomeData::from_bytes(&ciphers.receive(&ready.replies[0])).unwrap();
    assert_eq!(snapshot.roadside_stands[0].buyer, Some(u64::MAX));
    assert_eq!(store.home(account.account_id).unwrap().roadside_stands[0].buyer, Some(u64::MAX));
    assert_eq!(snapshot.avatar_stats[&1900000], listed.avatar_stats[&1900000] + 10);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn greg_purchase_persists_across_visits_and_return_without_replacing_home_objects() {
    use crate::protocol::messages::AiHomeData;
    use crate::replay::greg_shop::{LAST_VISIT_DAY, PURCHASED_BITS};
    let (store, dir) = crate::storage::test_store("greg-purchase");
    let ai = AiHomeData { home: OwnHomeData::default() };
    let mut cfg = Config {
        accounts: Some(store.clone()),
        account_home: true,
        after_ready_every: false,
        repeat_triggers: vec![13198],
        ..config()
    };
    cfg.replies.push((13198, vec![Outgoing::new(&ai)]));
    let client = TestClient::new(&cfg.secret);
    let mut session = Session::new(&cfg);
    let hello = session.handle(&TestClient::hello()).unwrap().replies.remove(0);
    let login = session.handle(&client.login(&hello)).unwrap();
    let (account, mut ciphers) = client.login_ok(&login.replies[0]);
    let mut home = crate::game::starter::new_home().unwrap();
    home.avatar_stats.insert(1900000, 1000);
    home.avatar_stats.insert(LAST_VISIT_DAY, 1);
    home.avatar_stats.insert(PURCHASED_BITS, 63);
    store.replace_home(account.account_id, home).unwrap();
    let ready = session.handle(&ciphers.send(10366, &[])).unwrap();
    ciphers.receive(&ready.replies[0]);
    let before = store.home(account.account_id).unwrap();
    let visit = session.handle(&ciphers.send(13198, &[0])).unwrap();
    let avatar = AiHomeData::from_bytes(&ciphers.receive(&visit.replies[0])).unwrap().home;
    let day = (crate::replay::now_ms() / 86_400_000) as u32;
    assert_eq!(avatar.avatar_stats[&LAST_VISIT_DAY], day);
    assert_eq!(avatar.avatar_stats[&PURCHASED_BITS], 0);
    assert_eq!(store.home(account.account_id).unwrap().avatar_stats[&LAST_VISIT_DAY], day);
    assert!(session.greg_replay.is_some());
    assert!(session.away_replay.is_some());
    let purchase = crate::replay::tests::turn(1, &[vec![47, 0, 1]]);
    session.handle(&ciphers.send(11292, &purchase)).unwrap();
    let bought = store.home(account.account_id).unwrap();
    assert_eq!(bought.avatar_stats[&PURCHASED_BITS], 1);
    assert!(bought.avatar_stats[&1900000] < before.avatar_stats[&1900000]);
    assert_eq!(bought.c, before.c);
    assert_eq!(bought.replay_state, before.replay_state);
    session.handle(&ciphers.send(11292, &purchase)).unwrap();
    assert_eq!(store.home(account.account_id).unwrap(), bought);
    let repeat = session.handle(&ciphers.send(13198, &[0])).unwrap();
    let avatar = AiHomeData::from_bytes(&ciphers.receive(&repeat.replies[0])).unwrap().home;
    assert_eq!(avatar.avatar_stats[&PURCHASED_BITS], 1);
    let duplicate = crate::replay::tests::turn(2, &[vec![47, 0, 2]]);
    session.handle(&ciphers.send(11292, &duplicate)).unwrap();
    assert_eq!(store.home(account.account_id).unwrap(), bought);
    let returned = session.handle(&ciphers.send(10366, &[])).unwrap();
    assert!(returned.replies.is_empty());
    assert!(session.greg_replay.is_none());
    assert!(session.replay.is_some());
    assert_eq!(store.home(account.account_id).unwrap(), bought);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn greg_tutorial_completion_survives_reentry() {
    area_tutorial_reentry(13198, 28383, 36);
}

#[test]
fn fishing_tutorial_completion_survives_reentry() {
    area_tutorial_reentry(17534, 22852, 75);
}

fn area_tutorial_reentry(request: u16, reply: u16, row: u32) {
    use crate::protocol::messages::AiHomeData;
    use crate::replay::tests::turn;
    let (store, dir) = crate::storage::test_store(&format!("area-tutorial-{request}"));
    let mut cfg = Config {
        accounts: Some(store.clone()), account_home: true,
        after_ready: Config::default_after_ready(), repeat_triggers: vec![13198], ..config()
    };
    cfg.replies.push((13198, vec![Outgoing::new(&AiHomeData { home: OwnHomeData::default() })]));
    let client = TestClient::new(&cfg.secret);
    let mut session = Session::new(&cfg);
    let hello = session.handle(&TestClient::hello()).unwrap();
    let login = session.handle(&client.login(&hello.replies[0])).unwrap();
    let (account, mut cipher) = client.login_ok(&login.replies[0]);
    let mut home = crate::game::starter::new_home().unwrap();
    home.tutorial_words = [1, 0, 0, 0, 0, 0];
    home.avatar_stats.insert(1900002, 30);
    home.c["Objects"].as_array_mut().unwrap().push(serde_json::json!({"ID":9500001,"X":1,"Y":1}));
    home.replay_state["Lake"] = serde_json::json!({"Objects":[]});
    store.replace_home(account.account_id, home).unwrap();
    let body: &[u8] = if request == 13198 { &[0] } else { &[] };
    for rows in [&[0][..], &[0, row][..]] {
        for frame in session.handle(&cipher.send(10366, &[])).unwrap().replies {
            cipher.receive(&frame);
        }
        let step = session.handle(&cipher.send(request, body)).unwrap();
        assert_eq!(step.replies[0].msg_type, reply);
        let area = OwnHomeData::from_bytes(&cipher.receive(&step.replies[0])).unwrap();
        assert_eq!(area.tutorial_words, crate::game::progression::tutorial_words(rows).unwrap());
        if rows.len() == 1 {
            let commands = turn(10, &[vec![34, 3600000 + row, 9], vec![35, 3600001 + row, 10]]);
            session.handle(&cipher.send(11292, &commands)).unwrap();
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn greg_visits_and_return_home_repeat_on_one_connection() {
    use crate::protocol::messages::AiHomeData;
    let ai = AiHomeData {
        home: OwnHomeData::default(),
    };
    let mut config = Config {
        after_ready: Config::default_after_ready(),
        after_ready_every: true,
        repeat_triggers: vec![13198],
        ..config()
    };
    config.replies.push((13198, vec![Outgoing::new(&ai)]));
    let mut session = Session::new(&config);
    let client = TestClient::new(&config.secret);
    let hello = session
        .handle(&TestClient::hello())
        .unwrap()
        .replies
        .remove(0);
    let login = session.handle(&client.login(&hello)).unwrap();
    let (_, mut ciphers) = client.login_ok(&login.replies[0]);
    // The first 13198 arrives during login, before the own home.
    for trigger in [13198, 10366, 19838, 13198, 10213, 10366] {
        let body: &[u8] = if trigger == 13198 { &[0] } else { &[] };
        let step = session.handle(&ciphers.send(trigger, body)).unwrap();
        match trigger {
            13198 => {
                assert_eq!(step.replies.len(), 1);
                assert_eq!(step.replies[0].msg_type, 28383);
                assert_eq!(
                    AiHomeData::from_bytes(&ciphers.receive(&step.replies[0])).unwrap(),
                    ai
                );
            }
            10366 => {
                assert_eq!(step.replies.len(), 1);
                assert_eq!(step.replies[0].msg_type, 26017);
                assert_eq!(
                    OwnHomeData::from_bytes(&ciphers.receive(&step.replies[0])).unwrap(),
                    OwnHomeData::default()
                );
            }
            19838 => {
                assert_eq!(step.replies.len(), 1);
                assert_eq!(step.replies[0].msg_type, 26656);
                assert_eq!(ciphers.receive(&step.replies[0]), [0]);
            }
            _ => assert!(step.replies.is_empty()),
        }
    }
    assert!(
        session
            .handle(&ciphers.send(11292, &[0, 0, 0]))
            .unwrap()
            .replies
            .is_empty()
    );
}

#[test]
fn missing_fishing_files_are_explained_and_reported() {
    use super::super::delivery::{AreaRefusal, FISHING_DISABLED_TEXT, HD_MOBILE_FISHING_TEXT, LAKE_ERROR_TEXT};
    let missing = anyhow::Error::new(crate::replay::lake::MissingLayout).context("preparing");
    for (hd_mobile, text) in [(false, FISHING_DISABLED_TEXT), (true, HD_MOBILE_FISHING_TEXT)] {
        let refusal = AreaRefusal::lake_error(&missing, hd_mobile);
        assert_eq!((refusal.text, refusal.kind), (text, "missing_resource"));
        assert_eq!(refusal.detail, "preparing: fishing_0.csv is missing from the resources");
    }
    let other = AreaRefusal::lake_error(&anyhow::anyhow!("lake has no Objects array"), true);
    assert_eq!((other.text, other.kind, other.detail.as_str()), (LAKE_ERROR_TEXT, "error", "lake has no Objects array"));
}

#[test]
fn unsupported_areas_disconnect_and_explain_at_the_next_login() {
    for (kind, area) in [
        (17534, "your fishing area"),
        (16986, "visiting another player's fishing area"),
        (19214, "your Town"),
        (14581, "visiting another player's Town"),
        (11833, "visiting Greg's Town"),
    ] {
        let (store, dir) = crate::storage::test_store("unsupported-area");
        let cfg = Config {
            accounts: Some(store.clone()),
            account_home: true,
            after_ready: Config::default_after_ready(),
            hd_mobile_version: Some("1.2.3".into()),
            ..config()
        };
        let client = TestClient::new(&cfg.secret);
        let mut session = Session::new(&cfg);
        let hello = session.handle(&TestClient::hello()).unwrap();
        let login = session.handle(&client.login(&hello.replies[0])).unwrap();
        let (account, mut ciphers) = client.login_ok(&login.replies[0]);
        session.handle(&ciphers.send(10366, &[])).unwrap();
        let target = u64::MAX.to_be_bytes();
        let body: &[u8] = if kind == 14581 { &target } else { &[] };
        let step = session.handle(&ciphers.send(kind, body)).unwrap();
        // A notice sent now would crash the client.
        assert!(step.close && step.clear_deferred);
        assert!(step.replies.is_empty() && step.deferred.is_empty());
        assert_eq!(session.mode, Some(1));

        let mut credentials = crate::protocol::stream::Writer::new();
        credentials.long(account.account_id).string(&account.pass_token);
        let mut session = Session::new(&cfg);
        let hello = session.handle(&TestClient::hello()).unwrap();
        let step = session.handle(&client.login_body(&hello.replies[0], &credentials.into_bytes())).unwrap();
        let notice = StatusNotice::from_bytes(&step.records[1].body).unwrap();
        assert_eq!(notice.kind, 10);
        let reason = if matches!(kind, 19214 | 14581) {
            "This town is unavailable".to_owned()
        } else {
            format!("This server does not support {area}")
        };
        assert_eq!(
            notice.message.unwrap(),
            format!("{reason}. Please close the game completely and open it again to return to your farm.\nhd-server v{}\nhd-mobile v1.2.3", env!("CARGO_PKG_VERSION")),
        );

        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn player_towns_keep_separate_maps_and_reload_the_farm() {
    use crate::protocol::messages::OtherHomeData;
    use serde_json::json;
    let (store, dir) = crate::storage::test_store("player-towns");
    let cfg = Config {
        accounts: Some(store.clone()), account_home: true, after_ready_every: false,
        after_ready: Config::default_after_ready(), ..config()
    };
    let client = TestClient::new(&cfg.secret);
    let connect = |x: u32| {
        let mut session = Session::new(&cfg);
        let hello = session.handle(&TestClient::hello()).unwrap();
        let login = session.handle(&client.login(&hello.replies[0])).unwrap();
        let (login, mut cipher) = client.login_ok(&login.replies[0]);
        let id = login.account_id;
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.insert(1900002, 34);
        home.c["Objects"].as_array_mut().unwrap().push(json!({"ID":13000001,"X":20,"Y":42}));
        home.replay_state["Town"] = json!({"TileMapWidth":60,"TileMapHeight":32,"ObjectVersion":0,
            "Objects":[{"ID":13800000,"X":x,"Y":8}]});
        store.replace_home(id, home).unwrap();
        let ready = session.handle(&cipher.send(10366, &[])).unwrap();
        cipher.receive(&ready.replies[0]);
        (id, session, cipher)
    };
    let (other, _, _) = connect(15);
    let (id, mut session, mut cipher) = connect(13);
    for _ in 0..2 {
        let step = session.handle(&cipher.send(19214, &[])).unwrap();
        assert!(!step.close && step.clear_deferred);
        assert_eq!(step.replies[0].msg_type, 26650);
        let own = OwnHomeData::from_bytes(&cipher.receive(&step.replies[0])).unwrap();
        assert_eq!(own.account_id, id);
        assert_eq!(own.blobs[2]["Objects"][0]["X"], 13);
        let saved = store.home(id).unwrap();
        assert_eq!(saved.replay_state["Town"], own.blobs[2]);
        assert_eq!(saved.avatar_stats[&1900105], 1);
        let before_visit = store.home(other).unwrap();
        assert!(own.blobs[0]["AvatarDataObjects"]["Town"].is_array());
        assert_eq!(session.mode, Some(6));
        let step = session.handle(&cipher.send(14581, &other.to_be_bytes())).unwrap();
        assert_eq!(step.replies[0].msg_type, 26359);
        let visit = OtherHomeData::from_bytes(&cipher.receive(&step.replies[0])).unwrap();
        assert_eq!((visit.owner.account_id, visit.visitor.account_id), (other, id));
        assert_eq!(visit.blobs[2]["Objects"][0]["X"], 15);
        assert!(store.home(other).unwrap() == before_visit);
        assert_eq!(session.mode, Some(7));
        let step = session.handle(&cipher.send(10366, &[])).unwrap();
        assert_eq!(step.replies[0].msg_type, 26017);
        let farm = OwnHomeData::from_bytes(&cipher.receive(&step.replies[0])).unwrap();
        assert_eq!(farm.account_id, id);
        assert!(farm.blobs[2]["Objects"].as_array().unwrap().iter().any(|o| o["ID"] == 13000001));
        assert_eq!(session.mode, Some(1));
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn greg_town_visits_carry_the_player_and_returning_reloads_the_farm() {
    use crate::protocol::messages::AiTownData;
    let (store, dir) = crate::storage::test_store("greg-town");
    let mut town = OwnHomeData::default();
    town.blobs[2] = serde_json::json!({"TileMapWidth": 60, "TileMapHeight": 32, "Objects": []});
    let mut cfg = Config {
        accounts: Some(store.clone()),
        account_home: true,
        after_ready: Config::default_after_ready(),
        repeat_triggers: vec![11833],
        ..config()
    };
    cfg.replies.push((11833, vec![Outgoing::new(&AiTownData { home: town.clone() })]));
    let client = TestClient::new(&cfg.secret);
    let mut session = Session::new(&cfg);
    let hello = session.handle(&TestClient::hello()).unwrap();
    let login = session.handle(&client.login(&hello.replies[0])).unwrap();
    let (account, mut ciphers) = client.login_ok(&login.replies[0]);
    for reply in &session.handle(&ciphers.send(10366, &[])).unwrap().replies {
        ciphers.receive(reply);
    }

    for _ in 0..2 {
        let step = session.handle(&ciphers.send(11833, &[])).unwrap();
        assert!(!step.close && step.clear_deferred);
        assert_eq!(step.replies.len(), 1);
        assert_eq!(session.mode, Some(8));
        assert!(session.replay.is_none() && session.greg_replay.is_none());
        assert_eq!(step.replies[0].msg_type, AiTownData::TYPE);
        let visit = AiTownData::from_bytes(&ciphers.receive(&step.replies[0])).unwrap();
        assert_eq!(visit.home.account_id, account.account_id);
        assert_eq!(visit.home.blobs, town.blobs);

        let step = session.handle(&ciphers.send(10366, &[])).unwrap();
        assert_eq!(step.replies.len(), 1);
        assert_eq!(step.replies[0].msg_type, OwnHomeData::TYPE);
        ciphers.receive(&step.replies[0]);
        assert_eq!(session.mode, Some(1));
    }
    std::fs::remove_dir_all(dir).unwrap();
}
