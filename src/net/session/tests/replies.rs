//! Configured replies, unknown messages and message specs.
use super::*;

#[test]
fn explicit_unknown_reply_rules_keep_precedence_and_repeat_semantics() {
    for every in [false, true] {
        let config = Config {
            replies: vec![(11292, vec![Outgoing::new(&PingReply::default())])],
            repeat_triggers: if every { vec![11292] } else { vec![] },
            ..config()
        };
        let mut session = Session::new(&config);
        let client = TestClient::new(&config.secret);
        let hello = session
            .handle(&TestClient::hello())
            .unwrap()
            .replies
            .remove(0);
        let login = session.handle(&client.login(&hello)).unwrap();
        let (_, mut ciphers) = client.login_ok(&login.replies[0]);
        for n in 0..2 {
            let step = session.handle(&ciphers.send(11292, &[0, 0, 0])).unwrap();
            assert_eq!(step.replies.len(), usize::from(n == 0 || every));
            for frame in &step.replies {
                assert_eq!(ciphers.receive(frame), PingReply::default().to_bytes());
            }
        }
    }
}

#[test]
fn unknown_farm_messages_are_sampled_without_replies() {
    use std::sync::{Arc, Mutex};
    struct LogBytes(Arc<Mutex<Vec<u8>>>, std::thread::ThreadId);
    impl std::io::Write for LogBytes {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if std::thread::current().id() == self.1 {
                self.0.lock().unwrap().extend_from_slice(bytes);
            }
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let logs = Arc::new(Mutex::new(Vec::new()));
    let captured = logs.clone();
    let owner = std::thread::current().id();
    let subscriber = tracing_subscriber::fmt()
        .without_time()
        .with_ansi(false)
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || LogBytes(captured.clone(), owner))
        .finish();
    // A process-wide subscriber avoids racing the callsite interest cache
    // against parallel tests with no thread-local subscriber. Capture only
    // this test's thread so other handshakes cannot affect the assertions.
    tracing::subscriber::set_global_default(subscriber).unwrap();
    {
        let config = Config {
            after_ready: Vec::new(),
            // No rule for these unknown types: observed, never answered.
            replies: Config::default_replies(),
            ..config()
        };
        let mut session = Session::new(&config);
        let client = TestClient::new(&config.secret);
        let hello = session
            .handle(&TestClient::hello())
            .unwrap()
            .replies
            .remove(0);
        let step = session.handle(&client.login(&hello)).unwrap();
        let (_, mut ciphers) = client.login_ok(&step.replies[0]);
        for count in 1..=21 {
            for kind in [16368, 11292] {
                let body = if kind == 11292 && count == 1 {
                    vec![
                        0xb0, 0x04, 0xc1, 0xe6, 0xbb, 0xa8, 0x00, 0x02, 0x22, 0x91, 0xba, 0xb7,
                        0x03, 0xb5, 0x01, 0x23, 0x80, 0xba, 0xb7, 0x03, 0xb5, 0x01,
                    ]
                } else {
                    vec![0xcd; 8]
                };
                let step = session.handle(&ciphers.send(kind, &body)).unwrap();
                assert!(step.replies.is_empty());
                assert!(step.deferred.is_empty());
                assert_eq!(step.records.len(), 1);
                assert_eq!(step.records[0].body, body);
            }
        }
        let counts = session.seen_counts().unwrap();
        assert_eq!(counts[&16368], 21);
        assert_eq!(counts[&11292], 21);
    }
    let text = String::from_utf8(logs.lock().unwrap().clone()).unwrap();
    for name in ["AvatarHomeIdentityReport", "EndClientTurn"] {
        let lines: Vec<_> = text
            .lines()
            .filter(|l| l.contains(name) && l.contains("INFO"))
            .collect();
        assert_eq!(lines.len(), 3, "{text}");
        for (line, count) in lines.iter().zip([1, 10, 20]) {
            assert!(line.contains("INFO"));
            assert!(line.contains(&format!("count={count} ")), "{line}");
            assert!(line.contains("body="));
        }
    }
    for line in text
        .lines()
        .filter(|line| line.contains("AvatarHomeIdentityReport") && line.contains("INFO"))
    {
        assert!(line.contains("client avatar/home identity report"));
        assert!(!line.contains("unhandled"));
        assert!(!line.contains("turn="));
    }
    assert!(text.contains("b004c1e6bba800022291bab703b5012380bab703b501"));
    assert!(text.contains("a: 304, b: 2189916545, n: 2, commands: [34,"));
    assert!(
        text.lines()
            .any(|line| line.contains("EndClientTurn") && line.contains("turn=None"))
    );
    assert!(text.contains(&"cd".repeat(8)));

    assert_eq!(
        text.lines()
            .filter(|line| line.contains("DEBUG")
                && line.contains("received client message")
                && line.contains("EndClientTurn"))
            .count(),
        21
    );
    assert!(text.contains("decoded turn command"));
    assert!(text.contains("complete tutorial row"));
    // The second turn is deliberately not INFO-sampled. Its warning must
    // still identify the offending 11292, command, tick, and exact body.
    let (store, dir) = crate::storage::test_store("warning-context");
    let config = Config {
        accounts: Some(store.clone()),
        account_home: true,
        ..config()
    };
    let mut session = Session::new(&config);
    let client = TestClient::new(&config.secret);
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
    let rename = ChangeHomeName("Orchard".into()).to_bytes();
    let step = session
        .handle(&ciphers.send(ChangeHomeName::TYPE, &rename))
        .unwrap();
    assert_eq!(step.replies.len(), 1);
    assert_eq!(
        ChangeHomeNameResponse::from_bytes(&ciphers.receive(&step.replies[0])).unwrap(),
        ChangeHomeNameResponse::Ok
    );
    let step = session
        .handle(&ciphers.send(ChangeHomeName::TYPE, &[0xff; 4]))
        .unwrap();
    assert_eq!(
        ChangeHomeNameResponse::from_bytes(&ciphers.receive(&step.replies[0])).unwrap(),
        ChangeHomeNameResponse::Failed
    );
    use crate::protocol::messages::{ChangeLayoutNames, LayoutNameList, LayoutNames, OpenLayoutSlots};
    let names = LayoutNames { names: ["Spring", "", "", "", "Barn"].map(String::from).to_vec(), mode: 1 };
    let step = session.handle(&ciphers.send(ChangeLayoutNames::TYPE, &ChangeLayoutNames(names.clone()).to_bytes())).unwrap();
    assert!(step.replies.is_empty());
    let first = crate::replay::tests::turn(304, &[]);
    session.handle(&ciphers.send(11292, &first)).unwrap();
    // A turn keeps the names.
    let step = session.handle(&ciphers.send(OpenLayoutSlots::TYPE, &[1])).unwrap();
    assert_eq!(LayoutNameList::from_bytes(&ciphers.receive(&step.replies[0])).unwrap().0, names);
    let offending =
        crate::replay::tests::turn(607, &[vec![9, 1300000, 305], vec![2, 400000, 306]]);
    session.handle(&ciphers.send(11292, &offending)).unwrap();
    assert_eq!(
        store.home(account.account_id).unwrap().avatar_stats[&400001],
        2
    );
    let next = crate::replay::tests::turn(910, &[vec![2, 400001, 607]]);
    session.handle(&ciphers.send(11292, &next)).unwrap();
    assert_eq!(
        store.home(account.account_id).unwrap().avatar_stats[&400001],
        4
    );

    assert_eq!(
        store.home(account.account_id).unwrap().farm_name.as_deref(),
        Some("Orchard")
    );
    let text = String::from_utf8(logs.lock().unwrap().clone()).unwrap();
    let warning = text
        .lines()
        .find(|line| {
            line.contains("WARN")
                && line.contains("command replay has partial or rejected effects")
        })
        .expect("warning must explain the unsampled turn");
    assert!(warning.contains("message_type=11292"), "{warning}");
    assert!(warning.contains("turn_tick=Some(607)"), "{warning}");
    assert!(warning.contains("command_index=0 type=9"), "{warning}");
    assert!(
        warning.contains(&crate::net::connection::hex(&offending)),
        "{warning}"
    );
    assert!(text.contains("feed animal"));
    assert!(text.contains("command effects rolled back"));
    assert!(text.contains("prepared own-home snapshot"));
    assert!(!text.contains(&account.pass_token));
    assert!(!text.contains(&crate::net::connection::hex(account.pass_token.as_bytes())));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn outgoing_spec_parsing() {
    assert_eq!(
        Outgoing::parse("26306:00000001").unwrap(),
        Outgoing {
            msg_type: 26306,
            body: vec![0, 0, 0, 1],
            corrupt: false,
        }
    );
    assert_eq!(Outgoing::parse("29997").unwrap().body, Vec::<u8>::new());
    assert!(Outgoing::parse("29997!").unwrap().corrupt);
    let path = std::env::temp_dir().join(format!("hd-body-{}", std::process::id()));
    std::fs::write(&path, [1, 2, 3]).unwrap();
    let from_file = Outgoing::parse(&format!("29950@{}", path.display())).unwrap();
    assert_eq!((from_file.msg_type, from_file.body), (29950, vec![1, 2, 3]));
    std::fs::remove_file(path).unwrap();
    assert_eq!(Outgoing::parse("disconnect:1").unwrap().body, [0, 0, 0, 1]);
    assert_eq!(Outgoing::parse("entity-batch").unwrap().msg_type, 25491);
    let notice = Outgoing::parse("notice:3:hi").unwrap();
    assert_eq!(notice.msg_type, 20103);
    assert_eq!(notice.body, StatusNotice::new(3, "hi").to_bytes());
    assert!(Outgoing::parse("29997:0").is_err());
    assert!(Outgoing::parse("x").is_err());
    let warning = Outgoing::parse("maintenance:300").unwrap();
    assert_eq!((warning.msg_type, warning.body), (20415, vec![0, 0, 1, 44]));
    let warning = Outgoing::parse("chat-silence").unwrap();
    assert_eq!((warning.msg_type, warning.body), (22220, vec![1]));
    for bad in ["22220", "22220:02", "22220:03", "22220:0100"] {
        assert!(Outgoing::parse(bad).is_err(), "{bad}");
    }

    let path = std::env::temp_dir().join(format!("hd-area-home-{}", std::process::id()));
    let home = crate::game::home::HomeData::default();
    std::fs::write(&path, serde_json::to_vec(&home).unwrap()).unwrap();
    for (area, kind) in [
        ("own-fishing", 22852),
        ("other-fishing", 28185),
        ("own-town", 26650),
        ("other-town", 26359),
        ("ai-town", 28557),
    ] {
        let out = Outgoing::parse(&format!("{area}@{}", path.display())).unwrap();
        assert_eq!(out.msg_type, kind);
        let blobs = if matches!(kind, 28185 | 26359) {
            crate::protocol::messages::OtherHomeData::from_bytes(&out.body)
                .unwrap()
                .blobs
        } else {
            OwnHomeData::from_bytes(&out.body).unwrap().blobs
        };
        assert_eq!(blobs, home.blobs());
    }
    std::fs::remove_file(path).unwrap();
}

/// 19797 is answered with command 245, whose echo in the next turn is saved.
#[test]
fn pet_names_are_saved_from_the_command_echo() {
    use crate::protocol::{messages::EditPetName, stream::Writer};
    let (store, dir) = crate::storage::test_store("pet-name");
    let config = Config { accounts: Some(store.clone()), account_home: true, ..config() };
    let mut session = Session::new(&config);
    let client = TestClient::new(&config.secret);
    let hello = session.handle(&TestClient::hello()).unwrap().replies.remove(0);
    let login = session.handle(&client.login(&hello)).unwrap();
    let (account, mut ciphers) = client.login_ok(&login.replies[0]);
    let mut home = crate::game::starter::new_home().unwrap();
    home.c["Objects"].as_array_mut().unwrap().extend([
        serde_json::json!({"ID": 7900001, "X": 23, "Y": 28, "Bowls": [false, false, false]}),
        serde_json::json!({"ID": 7800003, "X": 27, "Y": 28, "State": 5}),
    ]);
    store.replace_home(account.account_id, home).unwrap();
    let ready = session.handle(&ciphers.send(10366, &[])).unwrap();
    ciphers.receive(&ready.replies[0]);
    let mut rename = |session: &mut Session, name: &str, instance| {
        let request = EditPetName { name: name.into(), instance }.to_bytes();
        let step = session.handle(&ciphers.send(EditPetName::TYPE, &request)).unwrap();
        assert_eq!(step.replies.len(), 1);
        assert_eq!(step.replies[0].msg_type, 28430);
        ciphers.receive(&step.replies[0])
    };
    // The success flag follows the type, instance and length-prefixed name.
    for (name, instance) in [("   ", 7800000), ("Rex", 7800001), (&"x".repeat(26), 7800000)] {
        let body = rename(&mut session, name, instance);
        let length = u32::from_be_bytes(body[6..10].try_into().unwrap()) as usize;
        assert!(length > 0, "the client needs a name even on failure");
        assert_eq!(body[10 + length], 0, "{name:?} {instance}");
    }
    let echo = rename(&mut session, " Rex ", 7800000);
    assert_eq!(echo[..14], [0xb5, 0x03, 0x00, 0x77, 0x04, 0xc0, 0, 0, 0, 3, b'R', b'e', b'x', 1]);
    let mut turn = Writer::new();
    turn.vint(10).vint(0).vint(1);
    let mut turn = turn.into_bytes();
    turn.extend(echo);
    session.handle(&ciphers.send(11292, &turn)).unwrap();
    let home = store.home(account.account_id).unwrap();
    let pet = home.c["Objects"].as_array().unwrap().iter().find(|o| o["ID"] == 7800003).unwrap();
    assert_eq!(pet["Name"], "Rex");
    drop(session);
    std::fs::remove_dir_all(dir).unwrap();
}
