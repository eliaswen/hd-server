//! Turns replayed into the saved farm.
use super::*;

#[test]
fn _trash_skip_unlock_and_visitor_registration_on_encrypted_session() {
    let (store, dir) = crate::storage::test_store("-orders");
    let cfg = Config {
        accounts: Some(store.clone()),
        account_home: true,
        after_ready: Config::default_after_ready(),
        after_ready_every: true,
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
    let mut home = crate::game::starter::new_home().unwrap();
    home.avatar_stats.insert(1900002, 4);
    home.avatar_stats.insert(1900001, 10);
    store
        .replace_home(account.account_id, home.clone())
        .unwrap();
    let ready = session.handle(&ciphers.send(10366, &[])).unwrap();
    let sent = OwnHomeData::from_bytes(&ciphers.receive(&ready.replies[0])).unwrap();
    let seed = sent.blobs[2]["Objects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["ID"] == 3200000)
        .unwrap()["Seed"]
        .clone();
    let trash = crate::replay::tests::turn(10, &[vec![33, 0, 4, 1], vec![27, 0, 2]]);
    assert!(
        session
            .handle(&ciphers.send(11292, &trash))
            .unwrap()
            .replies
            .is_empty()
    );
    let waiting = store.home(account.account_id).unwrap();
    let board = waiting.c["Objects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["ID"] == 3200000)
        .unwrap();
    assert_eq!(board["Seed"], seed);
    assert!(board["Orders"][0]["Timer"]["TicksLeft"].as_u64().unwrap() > 0);
    assert!(waiting.order_board_unlocked);
    assert_eq!(crate::replay::tests::without_offer_stats(&waiting.avatar_stats), home.avatar_stats);
    let skip = crate::replay::tests::turn(20, &[vec![40, 4900000, 11], vec![29, 0, 12]]);
    session.handle(&ciphers.send(11292, &skip)).unwrap();
    let updated = store.home(account.account_id).unwrap();
    assert_eq!(updated.avatar_stats[&1900001], 7);
    assert_eq!(updated.avatar_stats[&1900003], 0);
    assert_eq!(updated.predefined_orders, 3);
    let notes = store.turns(account.account_id).unwrap();
    let last = notes.as_array().unwrap().last().unwrap();
    assert!(!last["replay_notes"].as_array().unwrap().is_empty());
    assert!(
        last["replay_notes"][0]
            .as_str()
            .unwrap()
            .contains("visitor deal")
    );
    let ready = session.handle(&ciphers.send(10366, &[])).unwrap();
    let snapshot = OwnHomeData::from_bytes(&ciphers.receive(&ready.replies[0])).unwrap();
    assert_eq!(crate::replay::tests::without_offer_stats(&snapshot.avatar_stats),
        crate::replay::tests::without_offer_stats(&updated.avatar_stats));
    assert_eq!(snapshot.unlocked[&33], [3]);
    assert!(store.home(account.account_id).unwrap().order_board_unlocked);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn _orders_are_sent_replayed_and_reloaded_without_login_rewrite() {
    use crate::protocol::messages::OwnHomeData;
    for delay in [0, 7000] {
        let (store, dir) = crate::storage::test_store("-orders");
        let cfg = Config {
            accounts: Some(store.clone()),
            account_home: true,
            after_ready: Config::default_after_ready(),
            after_ready_every: true,
            after_ready_delay: std::time::Duration::from_millis(delay),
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
        let mut initial = crate::game::starter::new_home().unwrap();
        initial.avatar_stats.insert(1900002, 4);
        initial.avatar_stats.insert(1500000, 10);
        initial.avatar_stats.insert(400001, 100);
        initial.avatar_stats.insert(400002, 100);
        initial.avatar_stats.insert(2400000, 100);
        store
            .replace_home(account.account_id, initial.clone())
            .unwrap();
        let saved =
            std::fs::read(dir.join(account.account_id.to_string()).join("home.json")).unwrap();
        let home_frame = |session: &mut Session<'_>, ciphers: &mut ClientCiphers| {
            let ready = session.handle(&ciphers.send(10366, &[])).unwrap();
            if delay == 0 {
                ready.replies[0].clone()
            } else {
                session.seal_deferred(&ready.deferred[0]).unwrap().1
            }
        };
        let frame = home_frame(&mut session, &mut ciphers);
        let sent = OwnHomeData::from_bytes(&ciphers.receive(&frame)).unwrap();
        let prepared = prepare_own_home(initial.clone()).unwrap();
        assert_eq!(sent, at_clock_of(&sent, prepared.message()));
        assert_eq!(
            std::fs::read(dir.join(account.account_id.to_string()).join("home.json")).unwrap(),
            saved
        );
        let board = sent.blobs[2]["Objects"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["ID"] == 3200000)
            .unwrap();
        let order = &board["Orders"][0];
        let before_cash = initial.avatar_stats.get(&1900000).copied().unwrap_or(0);
        let complete = crate::replay::tests::turn(10, &[vec![28, 0, 1], vec![41, 2]]);
        assert!(
            session
                .handle(&ciphers.send(11292, &complete))
                .unwrap()
                .replies
                .is_empty()
        );
        let stored = store.home(account.account_id).unwrap();
        assert_eq!(stored.predefined_orders, 3); // B follows the sent A.
        assert_eq!(
            stored.avatar_stats[&1900000],
            before_cash + order["Cash"].as_u64().unwrap() as u32
        );
        assert_eq!(
            stored.avatar_stats[&1900003],
            order["Exp"].as_u64().unwrap() as u32
        );
        let frame = home_frame(&mut session, &mut ciphers);
        // The ages of timed achievement events follow the wall clock.
        let mut sent = OwnHomeData::from_bytes(&ciphers.receive(&frame)).unwrap();
        let mut expected = prepare_own_home(stored.clone()).unwrap().message();
        for home in [&mut sent, &mut expected] { home.blobs[2]["TimeLists"].take(); }
        assert_eq!(sent, at_clock_of(&sent, expected));
        drop(session);
        drop(cfg);
        drop(store);
        let reopened = crate::storage::open_file(dir.join("accounts.json"), initial).unwrap();
        assert_eq!(reopened.home(account.account_id).unwrap(), stored);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn _encrypted_feed_produce_and_offline_reload_then_collect() {
    for delay in [0, 7000] {
        let (store, dir) = crate::storage::test_store("-timers");
        let cfg = Config {
            accounts: Some(store.clone()),
            account_home: true,
            after_ready_every: true,
            after_ready_delay: std::time::Duration::from_millis(delay),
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
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats
            .extend([(1900002, 3), (1900001, 10), (400001, 10)]);
        home.c["Objects"].as_array_mut().unwrap().extend([
            serde_json::json!({"ID":1300000,"Fed":false,"AnimalHabitatIndex":0}),
            serde_json::json!({"ID":600000,"X":25,"Y":25}),
        ]);
        store.replace_home(account.account_id, home).unwrap();
        let ready = session.handle(&ciphers.send(10366, &[])).unwrap();
        let frame = if delay == 0 {
            ready.replies[0].clone()
        } else {
            session.seal_deferred(&ready.deferred[0]).unwrap().1
        };
        ciphers.receive(&frame);
        let turn = crate::replay::tests::turn(
            304,
            &[vec![9, 1300000, 117], vec![10, 2400000, 600000, 118]],
        );
        session.handle(&ciphers.send(11292, &turn)).unwrap();
        let mut saved = store.home(account.account_id).unwrap();
        assert_eq!(saved.avatar_stats[&1600000], 8);
        assert_eq!(saved.avatar_stats[&400001], 7);
        assert!(saved.timer_saved_at_ms.is_some());
        // Simulate a 20-minute offline period without a blocking test wait.
        saved.timer_saved_at_ms = Some(crate::replay::now_ms() - 1_201_000);
        store.replace_home(account.account_id, saved).unwrap();
        let home_path = dir.join(account.account_id.to_string()).join("home.json");
        let unchanged = std::fs::read(&home_path).unwrap();
        let ready = session.handle(&ciphers.send(10366, &[])).unwrap();
        let frame = if delay == 0 {
            ready.replies[0].clone()
        } else {
            session.seal_deferred(&ready.deferred[0]).unwrap().1
        };
        let packet = OwnHomeData::from_bytes(&ciphers.receive(&frame)).unwrap();
        let objects = packet.blobs[2]["Objects"].as_array().unwrap();
        let animal = objects.iter().find(|o| o["ID"] == 1300000).unwrap();
        assert_eq!(animal["Fed"], true);
        assert_eq!(animal["Timer"], serde_json::Value::Null);
        let bakery = objects.iter().find(|o| o["ID"] == 600000).unwrap();
        assert_eq!(
            bakery["ProductionList"]["FinishedProductions"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            std::fs::read(&home_path).unwrap(),
            unchanged,
            "home delivery ages a copy, not the account file"
        );
        let turn =
            crate::replay::tests::turn(304, &[vec![14, 1300000, 1], vec![13, 600000, 1]]);
        session.handle(&ciphers.send(11292, &turn)).unwrap();
        let saved = store.home(account.account_id).unwrap();
        assert_eq!(saved.avatar_stats[&1500000], 1);
        assert_eq!(saved.avatar_stats[&2400000], 1);
        assert_eq!(saved.avatar_stats[&1900003], 5);
        drop(session);
        drop(cfg);
        drop(store);
        let reopened = crate::storage::open_file(
            dir.join("accounts.json"),
            crate::game::starter::new_home().unwrap(),
        )
        .unwrap();
        assert_eq!(reopened.home(account.account_id).unwrap(), saved);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn encrypted_replay_persists_and_reinitializes_after_home_reload() {
    for delay in [0, 7000] {
        let (store, dir) = crate::storage::test_store("encrypted-replay");
        let cfg = Config {
            accounts: Some(store.clone()),
            account_home: true,
            after_ready_every: true,
            after_ready_delay: std::time::Duration::from_millis(delay),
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
        let mut initial = crate::game::starter::new_home().unwrap();
        initial.avatar_stats.insert(1900003, 25);
        store.replace_home(account.account_id, initial).unwrap();
        let step = session.handle(&ciphers.send(10366, &[])).unwrap();
        let frame = if delay == 0 {
            step.replies[0].clone()
        } else {
            session.seal_deferred(&step.deferred[0]).unwrap().1
        };
        let initial = OwnHomeData::from_bytes(&ciphers.receive(&frame)).unwrap();
        assert_eq!(initial.avatar_stats[&1900003], 25);
        assert!(session.replay.is_some());
        let commands = (400000..400006)
            .flat_map(|id| [vec![2, id, 1], vec![22, id, 1], vec![23, id, 1]])
            .collect::<Vec<_>>();
        let bytes = crate::replay::tests::turn(304, &commands);
        session.handle(&ciphers.send(11292, &bytes)).unwrap();
        let saved = store.home(account.account_id).unwrap();
        assert_eq!(saved.avatar_stats[&400001], 12);
        assert_eq!(saved.avatar_stats[&1900002], 2);
        assert_eq!(saved.avatar_stats[&1900003], 4);
        // Every home load rebuilds serials from the exact Objects order sent.
        let step = session.handle(&ciphers.send(10366, &[])).unwrap();
        let frame = if delay == 0 {
            step.replies[0].clone()
        } else {
            session.seal_deferred(&step.deferred[0]).unwrap().1
        };
        let packet = OwnHomeData::from_bytes(&ciphers.receive(&frame)).unwrap();
        assert!(packet.avatar_stats[&1900070] <= saved.avatar_stats[&1900070]);
        assert_eq!(crate::replay::tests::without_offer_stats(&packet.avatar_stats),
            crate::replay::tests::without_offer_stats(&saved.avatar_stats));
        assert_eq!(packet.fields_unlocked, 7);
        let bytes = crate::replay::tests::turn(304, &[vec![1, 400000, 400001, 1]]);
        session.handle(&ciphers.send(11292, &bytes)).unwrap();
        assert_eq!(
            store.home(account.account_id).unwrap().avatar_stats[&400001],
            11
        );
        assert_eq!(
            store.turns(account.account_id).unwrap()[0]["replay_notes"],
            serde_json::json!([])
        );
        // Visiting another home must not replay its instance IDs into ours.
        session.handle(&ciphers.send(13198, &[0])).unwrap();
        assert!(session.replay.is_none());
        let before = store.home(account.account_id).unwrap();
        let bytes = crate::replay::tests::turn(607, &[vec![2, 400006, 305]]);
        session.handle(&ciphers.send(11292, &bytes)).unwrap();
        assert_eq!(store.home(account.account_id).unwrap(), before);
        drop(session);
        drop(cfg);
        drop(store);
        let reopened = crate::storage::open_file(
            dir.join("accounts.json"),
            crate::game::starter::new_home().unwrap(),
        )
        .unwrap();
        assert_eq!(reopened.home(account.account_id).unwrap(), before);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn raw_home_override_records_commands_without_mutating_account() {
    let (store, dir) = crate::storage::test_store("raw-read-only");
    let cfg = Config {
        accounts: Some(store.clone()),
        account_home: false,
        replay_commands: true,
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
    let before = store.home(account.account_id).unwrap();
    let bytes = crate::replay::tests::turn(304, &[vec![34, 3600000, 1], vec![2, 400000, 1]]);
    session.handle(&ciphers.send(11292, &bytes)).unwrap();
    assert_eq!(store.home(account.account_id).unwrap(), before);
    assert_eq!(
        store
            .turns(account.account_id)
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        1
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn checksum_mismatch_ejects_only_when_enabled() {
    for eject in [false, true] {
        let (store, dir) = crate::storage::test_store("checksum-eject");
        let cfg = Config {
            accounts: Some(store.clone()),
            account_home: true,
            replay_commands: true,
            eject_on_checksum_mismatch: eject,
            after_ready: Config::default_after_ready(),
            ..config()
        };
        let client = TestClient::new(&cfg.secret);
        let mut session = Session::new(&cfg);
        let hello = session.handle(&TestClient::hello()).unwrap().replies.remove(0);
        let login = session.handle(&client.login(&hello)).unwrap();
        let (account, mut ciphers) = client.login_ok(&login.replies[0]);
        let own = session.handle(&ciphers.send(10366, &[])).unwrap();
        ciphers.receive(&own.replies[0]);
        // The test turn carries checksum 0, which no farm state produces.
        let bytes = crate::replay::tests::turn(304, &[]);
        let step = session.handle(&ciphers.send(11292, &bytes)).unwrap();
        assert_eq!(step.close, eject);
        assert!(step.replies.is_empty());
        // Another account's login neither shows nor uses up the notice.
        let mut session = Session::new(&cfg);
        let hello = session.handle(&TestClient::hello()).unwrap().replies.remove(0);
        let login = session.handle(&client.login(&hello)).unwrap();
        assert_ne!(client.login_ok(&login.replies[0]).0.account_id, account.account_id);
        // The kicked account's next login explains the kick; the one after works.
        let mut credentials = crate::protocol::stream::Writer::new();
        credentials.long(account.account_id).string(&account.pass_token);
        let credentials = credentials.into_bytes();
        for explained in [eject, false] {
            let mut session = Session::new(&cfg);
            let hello = session.handle(&TestClient::hello()).unwrap().replies.remove(0);
            let step = session.handle(&client.login_body(&hello, &credentials)).unwrap();
            assert_eq!(step.replies.len(), 1);
            if explained {
                let notice = StatusNotice::from_bytes(&step.records[1].body).unwrap();
                assert_eq!(notice.kind, LOGIN_TEXT_NOTICE);
                assert_eq!(
                    notice.message.unwrap(),
                    format!("{CHECKSUM_MISMATCH_TEXT}\nhd-server v{}", env!("CARGO_PKG_VERSION")),
                );
                assert!(session.account.is_none());
            } else {
                assert_eq!(client.login_ok(&step.replies[0]).0.account_id, account.account_id);
            }
        }
        assert_eq!(store.turns(account.account_id).unwrap().as_array().unwrap().len(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn checksum_mismatch_notifies_a_patched_client_once_without_disconnecting() {
    let (store, dir) = crate::storage::test_store("checksum-notice");
    let cfg = Config {
        accounts: Some(store.clone()),
        account_home: true,
        replay_commands: true,
        eject_on_checksum_mismatch: true,
        after_ready: Config::default_after_ready(),
        ..config()
    };
    let client = TestClient::new(&cfg.secret);
    let mut session = Session::new(&cfg);
    let hello = session.handle(&TestClient::hello()).unwrap().replies.remove(0);
    let login = session.handle(&client.login(&hello)).unwrap();
    let (account, mut ciphers) = client.login_ok(&login.replies[0]);
    // The test client is untagged; stand in for a keep-login-on-kick patch.
    session.in_game_notices = true;
    let own = session.handle(&ciphers.send(10366, &[])).unwrap();
    ciphers.receive(&own.replies[0]);
    // The test turns carry checksum 0, which no farm state produces.
    let step = session.handle(&ciphers.send(11292, &crate::replay::tests::turn(304, &[]))).unwrap();
    assert!(!step.close);
    assert_eq!(step.replies.len(), 1);
    assert_eq!(step.replies[0].msg_type, StatusNotice::TYPE);
    let notice = StatusNotice::from_bytes(&step.records.last().unwrap().body).unwrap();
    assert_eq!(notice.kind, 9);
    assert_eq!(
        notice.message.unwrap(),
        format!("{IN_GAME_MISMATCH_TEXT}\nhd-server v{}", env!("CARGO_PKG_VERSION")),
    );
    let step = session.handle(&ciphers.send(11292, &crate::replay::tests::turn(608, &[]))).unwrap();
    assert!(!step.close);
    assert!(step.replies.is_empty());
    assert!(store.take_kick_notice(account.account_id).is_none());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn fishing_area_checksum_mismatch_ejects_only_when_enabled() {
    for eject in [false, true] {
        let (store, dir) = crate::storage::test_store("fishing-checksum");
        let mut cfg = Config {
            accounts: Some(store.clone()),
            account_home: true,
            replay_commands: true,
            eject_on_checksum_mismatch: eject,
            after_ready: Config::default_after_ready(),
            ..config()
        };
        let lake = Outgoing { msg_type: FISHING_DATA, ..Outgoing::new(&OwnHomeData::default()) };
        cfg.replies.push((17534, vec![lake]));
        let client = TestClient::new(&cfg.secret);
        let mut session = Session::new(&cfg);
        let hello = session.handle(&TestClient::hello()).unwrap().replies.remove(0);
        let login = session.handle(&client.login(&hello)).unwrap();
        let (account, mut ciphers) = client.login_ok(&login.replies[0]);
        let own = session.handle(&ciphers.send(10366, &[])).unwrap();
        ciphers.receive(&own.replies[0]);
        let lake = session.handle(&ciphers.send(17534, &[])).unwrap();
        assert_eq!(lake.replies.len(), 1);
        ciphers.receive(&lake.replies[0]);
        let mut turn = |session: &mut Session<'_>, tick: u32, checksum: u32| {
            let mut wire = crate::protocol::stream::Writer::new();
            wire.vint(tick).vint(checksum).vint(0);
            session.handle(&ciphers.send(11292, &wire.into_bytes())).unwrap().close
        };
        // Clock 0, account 0 and level 1 capacities, before any RNG draw.
        assert!(!turn(&mut session, 303, 1384939338));
        assert!(!turn(&mut session, 606, 1318158488));
        assert_eq!(turn(&mut session, 909, 0), eject);
        assert_eq!(store.take_kick_notice(account.account_id).is_some(), eject);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn joining_the_valley_gets_a_one_time_kind_ten_notice_on_reconnect() {
    let (store, dir) = crate::storage::test_store("valley-notice");
    let cfg = Config { accounts: Some(store.clone()), ..config() };
    let client = TestClient::new(&cfg.secret);
    let mut session = Session::new(&cfg);
    let hello = session.handle(&TestClient::hello()).unwrap();
    let login = session.handle(&client.login(&hello.replies[0])).unwrap();
    let (account, mut ciphers) = client.login_ok(&login.replies[0]);
    let ready = session.handle(&ciphers.send(10366, &[])).unwrap();
    assert_eq!(ready.replies[0].msg_type, SessionReady::TYPE);
    let turn = crate::replay::tests::turn(1, &[vec![298, 1]]);
    let step = session.handle(&ciphers.send(11292, &turn)).unwrap();
    assert!(step.close);
    assert!(step.replies.is_empty());
    assert_eq!(store.turns(account.account_id).unwrap().as_array().unwrap().len(), 1);

    let mut credentials = crate::protocol::stream::Writer::new();
    credentials.long(account.account_id).string(&account.pass_token);
    let credentials = credentials.into_bytes();
    for expected in [StatusNotice::TYPE, LoginOk::TYPE] {
        let mut session = Session::new(&cfg);
        let hello = session.handle(&TestClient::hello()).unwrap();
        let login = session.handle(&client.login_body(&hello.replies[0], &credentials)).unwrap();
        assert_eq!(login.replies[0].msg_type, expected);
        if expected == StatusNotice::TYPE {
            let (body, _) = client.login_response(&login.replies[0]);
            let notice = StatusNotice::from_bytes(&body).unwrap();
            assert_eq!(notice.kind, 10);
            assert_eq!(
                notice.message.unwrap(),
                concat!("This server does not support the Valley.\nhd-server v", env!("CARGO_PKG_VERSION")),
            );
        } else {
            assert_eq!(client.login_ok(&login.replies[0]).0.account_id, account.account_id);
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn own_lake_turns_save_separately_and_return_sends_a_fresh_farm() {
    use serde_json::json;
    let (store, dir) = crate::storage::test_store("own-lake");
    let cfg = Config {
        accounts: Some(store.clone()),
        account_home: true,
        after_ready_every: false,
        eject_on_checksum_mismatch: false,
        ..config()
    };
    let client = TestClient::new(&cfg.secret);
    let mut session = Session::new(&cfg);
    let hello = session.handle(&TestClient::hello()).unwrap().replies.remove(0);
    let login = session.handle(&client.login(&hello)).unwrap();
    let (account, mut ciphers) = client.login_ok(&login.replies[0]);
    let mut home = crate::game::starter::new_home().unwrap();
    home.avatar_stats.extend([(1900002, 27), (9800000, 1)]);
    home.c["Objects"].as_array_mut().unwrap().push(json!({"ID": 9500001}));
    home.replay_state["Lake"] = json!({"Objects": [
        {"ID": 9600000, "State": 1, "RandomSeed": 101, "RandomSeedFix": 2, "Net": {"RandomSeed": 201}},
        {"ID": 9900000}
    ]});
    store.replace_home(account.account_id, home).unwrap();

    let ready = session.handle(&ciphers.send(10366, &[])).unwrap();
    ciphers.receive(&ready.replies[0]);
    let entered = session.handle(&ciphers.send(17534, &[])).unwrap();
    assert_eq!(entered.replies[0].msg_type, 22852);
    let lake = OwnHomeData::from_bytes(&ciphers.receive(&entered.replies[0])).unwrap();
    assert_eq!(lake.account_id, account.account_id);
    assert_eq!(lake.blobs[2]["Objects"][0]["ID"], 9600000);
    assert_eq!(session.mode, Some(4));

    let catch = crate::replay::tests::turn(3, &[
        vec![111, 9600000, 33, 9800000, 1],
        vec![110, 1, 9600000, 9700000, 9800000, 2],
    ]);
    session.handle(&ciphers.send(11292, &catch)).unwrap();
    let saved = store.home(account.account_id).unwrap();
    assert_eq!(saved.avatar_stats[&9800000], 0);
    assert_eq!(saved.avatar_stats[&10100000], 1);
    assert_eq!(saved.replay_state["Lake"]["Objects"][0]["State"], 3);
    assert!(saved.c["Objects"].as_array().unwrap().iter().all(|obj| obj["ID"] != 9600000));

    let returned = session.handle(&ciphers.send(10366, &[])).unwrap();
    assert_eq!(returned.replies[0].msg_type, 26017);
    let farm = OwnHomeData::from_bytes(&ciphers.receive(&returned.replies[0])).unwrap();
    assert_eq!(farm.avatar_stats[&10100000], 1);
    assert!(farm.blobs[2]["Objects"].as_array().unwrap().iter().any(|obj| obj["ID"] == 9500001));
    assert_eq!(session.mode, Some(1));
    assert!(session.lake_replay.is_none());
    std::fs::remove_dir_all(dir).unwrap();
}
