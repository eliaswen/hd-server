//! Own-farm delivery, reconnects and deferred snapshots.
use super::*;

/// The clock is the time of delivery, so take it from the sent message.
#[test]
fn persistent_login_reconnect_home_resend_and_turn_capture() {
    for progress in [
        crate::game::progression::Overrides::default(),
        crate::game::progression::Overrides {
            level: None,
            xp: Some(7),
            tutorial_words: None,
        },
        crate::game::progression::Overrides {
            level: Some(5),
            xp: Some(30),
            tutorial_words: None,
        },
    ] {
        let (store, dir) = crate::storage::test_store("session");
        let config = Config {
            accounts: Some(store.clone()),
            account_home: true,
            progress,
            after_ready: Config::default_after_ready(),
            after_ready_every: true,
            login_ok_tail: LoginOkTail::Trimmed,
            ..config()
        };
        let client = TestClient::new(&config.secret);
        let mut session = Session::new(&config);
        let hello = session
            .handle(&TestClient::hello())
            .unwrap()
            .replies
            .remove(0);
        let login = session.handle(&client.login(&hello)).unwrap();
        let (account, mut ciphers) = client.login_ok(&login.replies[0]);
        assert_eq!(account.tail, LoginOkTail::Trimmed);
        assert_ne!(account.pass_token, "token");
        let own = session.handle(&ciphers.send(10366, &[])).unwrap();
        let sent = OwnHomeData::from_bytes(&ciphers.receive(&own.replies[0])).unwrap();
        assert_eq!(
            sent,
            at_clock_of(&sent, progress
                .apply(
                    prepare_own_home(store.home(account.account_id).unwrap())
                        .unwrap()
                        .message()
                )
                .unwrap())
        );
        let mut changed = crate::game::home::HomeData::default();
        changed.c["Objects"] = serde_json::json!([{"ID":400001,"X":19,"Y":20}]);
        store
            .replace_home(account.account_id, changed.clone())
            .unwrap();
        let own = session.handle(&ciphers.send(10366, &[])).unwrap();
        let sent = OwnHomeData::from_bytes(&ciphers.receive(&own.replies[0])).unwrap();
        assert_eq!(
            sent,
            at_clock_of(&sent, progress
                .apply(prepare_own_home(changed.clone()).unwrap().message())
                .unwrap())
        );
        for body in [
            &[0x8d, 0x0e, 0x93, 0x8d, 0x85, 0xad, 0x01, 0x00][..],
            &[255][..],
        ] {
            let step = session.handle(&ciphers.send(11292, body)).unwrap();
            assert!(step.replies.is_empty());
        }
        let turns = store.turns(account.account_id).unwrap();
        assert_eq!(turns[0]["a"], 909);
        assert_eq!(turns[1]["parsed"], false);
        // Reconnect with the actual Login credential prefix.
        let mut reconnect = Session::new(&config);
        let hello = reconnect
            .handle(&TestClient::hello())
            .unwrap()
            .replies
            .remove(0);
        let mut frame = client.login(&hello);
        let public: [u8; 32] = frame.payload[..32].try_into().unwrap();
        let key = crypto::shared(&client.secret, &client.server_public).unwrap();
        let nonce = crypto::nonce(&[&public, &client.server_public]);
        let mut plain = crypto::open(&key, &nonce, &frame.payload[32..]).unwrap();
        let mut body = crate::protocol::stream::Writer::new();
        body.long(account.account_id).string(&account.pass_token);
        plain.truncate(48);
        plain.extend(body.into_bytes());
        frame.payload.truncate(32);
        frame.payload.extend(crypto::seal(&key, &nonce, &plain));
        let login = reconnect.handle(&frame).unwrap();
        let (again, mut ciphers) = client.login_ok(&login.replies[0]);
        assert_eq!(again.account_id, account.account_id);
        assert_eq!(again.pass_token, account.pass_token);
        let own = reconnect.handle(&ciphers.send(10366, &[])).unwrap();
        let sent = OwnHomeData::from_bytes(&ciphers.receive(&own.replies[0])).unwrap();
        assert_eq!(
            sent,
            at_clock_of(&sent, progress
                .apply(prepare_own_home(changed.clone()).unwrap().message())
                .unwrap())
        );
        assert_eq!(store.list().unwrap().as_array().unwrap().len(), 1);
        assert_eq!(store.home(account.account_id).unwrap(), changed);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn delayed_progress_uses_current_account_home_without_writing_it() {
    let (store, dir) = crate::storage::test_store("delayed-progress");
    let config = Config {
        accounts: Some(store.clone()),
        account_home: true,
        progress: crate::game::progression::Overrides {
            level: None,
            xp: Some(7),
            tutorial_words: None,
        },
        after_ready: Config::default_after_ready(),
        after_ready_delay: std::time::Duration::from_secs(7),
        after_ready_every: true,
        ..config()
    };
    let client = TestClient::new(&config.secret);
    let mut session = Session::new(&config);
    let hello = session
        .handle(&TestClient::hello())
        .unwrap()
        .replies
        .remove(0);
    let login = session.handle(&client.login(&hello)).unwrap();
    let (account, mut ciphers) = client.login_ok(&login.replies[0]);
    let ready = session.handle(&ciphers.send(10366, &[])).unwrap();
    assert_eq!(ready.deferred.len(), 1);
    let mut changed = crate::game::home::HomeData {
        avatar_stats: std::collections::BTreeMap::from([
            (1_900_000, 100),
            (1_900_002, 5),
            (1_900_003, 30),
        ]),
        ..crate::game::home::HomeData::default()
    };
    changed.c["Objects"] = serde_json::json!([{"ID":400001,"X":19,"Y":20}]);
    store
        .replace_home(account.account_id, changed.clone())
        .unwrap();
    let path = dir.join(account.account_id.to_string()).join("home.json");
    let saved = std::fs::read(&path).unwrap();
    store.validate_progress(config.progress).unwrap();
    for outgoing in [
        ready.deferred[0].clone(),
        session
            .handle(&ciphers.send(10366, &[]))
            .unwrap()
            .deferred
            .remove(0),
    ] {
        let (_, frame) = session.seal_deferred(&outgoing).unwrap();
        // Framing derives length from the resized encrypted payload.
        let wire = frame.to_wire();
        assert_eq!(
            ((wire[2] as usize) << 16) | ((wire[3] as usize) << 8) | wire[4] as usize,
            frame.payload.len()
        );
        let home = OwnHomeData::from_bytes(&ciphers.receive(&frame)).unwrap();
        assert_eq!(
            home,
            at_clock_of(&home, config
                .progress
                .apply(prepare_own_home(changed.clone()).unwrap().message())
                .unwrap())
        );
        assert_eq!(home.avatar_stats[&1_900_002], 5);
        assert_eq!(home.avatar_stats[&1_900_003], 7);
        assert_eq!(std::fs::read(&path).unwrap(), saved);
    }
    let invalid = crate::game::progression::Overrides {
        level: Some(2),
        xp: None,
        tutorial_words: None,
    };
    assert!(
        store
            .validate_progress(invalid)
            .unwrap_err()
            .to_string()
            .contains("account")
    );
    assert_eq!(store.home(account.account_id).unwrap(), changed);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn default_own_home_is_deferred_once_and_keeps_ping_reply() {
    let config = Config {
        after_ready: Config::default_after_ready(),
        after_ready_delay: std::time::Duration::from_secs(7),
        ..config()
    };
    assert_eq!(
        config.after_ready,
        vec![Outgoing::parse("own-home").unwrap()]
    );
    let mut session = Session::new(&config);
    let client = TestClient::new(&config.secret);
    let hello = session
        .handle(&TestClient::hello())
        .unwrap()
        .replies
        .remove(0);
    let step = session.handle(&client.login(&hello)).unwrap();
    assert_eq!(step.replies.len(), 1);
    assert!(step.deferred.is_empty());
    let (_, mut ciphers) = client.login_ok(&step.replies[0]);
    let ready = session.handle(&ciphers.send(10366, &[])).unwrap();
    assert!(ready.replies.is_empty());
    assert_eq!(ready.deferred.len(), 1);
    assert_eq!(ready.deferred[0].msg_type, OwnHomeData::TYPE);
    let ping = session.handle(&ciphers.send(19336, &[])).unwrap();
    assert_eq!(ping.replies.len(), 1);
    assert_eq!(ping.replies[0].msg_type, PingReply::TYPE);
    assert_eq!(
        ciphers.receive(&ping.replies[0]),
        PingReply::default().to_bytes()
    );
    let (record, frame) = session.seal_deferred(&ready.deferred[0]).unwrap();
    assert_eq!(record.msg_type, OwnHomeData::TYPE);
    assert_eq!(
        OwnHomeData::from_bytes(&ciphers.receive(&frame)).unwrap(),
        OwnHomeData::default()
    );
    let repeated = session.handle(&ciphers.send(10366, &[])).unwrap();
    assert!(repeated.replies.is_empty());
    assert!(repeated.deferred.is_empty());
}
