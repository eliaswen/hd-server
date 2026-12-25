//! Configured messages, friend lists and home files.
use super::*;

#[test]
fn after_login_message_specs() {
    let args = Options::try_parse_from([
        "hd-server",
        "--after-login",
        "notice:9:Login test,22151",
        "--after-login",
        "20103:0000!",
    ])
    .unwrap();
    let messages = parse_outgoing_specs("--after-login", &args.after_login).unwrap();
    assert_eq!(
        messages.iter().map(|out| out.msg_type).collect::<Vec<_>>(),
        vec![20103, 22151, 20103]
    );
    assert!(messages[2].corrupt);
    assert!(parse_outgoing_specs("--after-login", &["none".into()]).unwrap().is_empty());
    assert!(Options::default().after_login.is_empty());
}

#[test]
fn missing_greg_and_experimental_messages() {
    let dir = std::env::temp_dir().join(format!("hd-no-greg-{}", std::process::id()));
    let args =
        Options::try_parse_from(["hd-server", "--resources-dir", dir.to_str().unwrap()]).unwrap();
    let (rules, repeat) = configured_replies(&args).unwrap();
    assert!(!rules.iter().any(|(trigger, _)| *trigger == 13198));
    assert!(!repeat.contains(&13198));
    for spec in ["29997", "session-ready", "notice:3:unsafe", "20103:0000"] {
        assert_eq!(
            after_ready(&[spec.into()]).unwrap(),
            vec![Outgoing::parse(spec).unwrap()]
        );
    }
}

#[test]
fn default_home_and_delay() {
    let args = Options::try_parse_from([
        "hd-server",
        "--game-host",
        "test",
        "--asset-url",
        "http://test/assets/",
    ])
    .unwrap();
    assert_eq!(args.after_ready_delay_ms, 7000);
    assert!(!args.after_ready_once);
    assert_eq!(
        configured_after_ready(&args.after_ready, None, game::progression::Overrides::default())
            .unwrap(),
        vec![Outgoing::new(&OwnHomeData::default())]
    );
    let minimal = std::env::temp_dir().join(format!("hd-home-minimal-{}.json", std::process::id()));
    std::fs::write(
        &minimal,
        r#"{"a":{},"b":{},"c":{"TileMapWidth":85,"TileMapHeight":71,"ObjectVersion":2,"Objects":[]}}"#,
    )
    .unwrap();
    assert_eq!(
        configured_after_ready(&[], Some(&minimal), game::progression::Overrides::default()).unwrap(),
        Config::default_after_ready()
    );
    std::fs::remove_file(minimal).unwrap();
}

#[test]
fn starter_home_loads_with_six_wheat_fields() {
    let path = std::env::temp_dir().join(format!("hd-home-starter-{}.json", std::process::id()));
    let objects: Vec<_> = [(19, 20), (20, 21), (19, 21), (20, 20), (20, 22), (19, 22)]
        .iter()
        .map(|(x, y)| serde_json::json!({"ID": 400001, "X": x, "Y": y}))
        .collect();
    std::fs::write(
        &path,
        serde_json::json!({
            "a": {},
            "b": {},
            "c": {"ObjectVersion": 2, "TileMapWidth": 85, "TileMapHeight": 71, "Objects": objects}
        })
        .to_string(),
    )
    .unwrap();
    let out =
        configured_after_ready(&[], Some(&path), game::progression::Overrides::default()).unwrap();
    std::fs::remove_file(&path).unwrap();
    let home = OwnHomeData::from_bytes(&out[0].body).unwrap();
    assert_eq!(home.blobs[2]["TileMapWidth"], 85);
    assert_eq!(home.blobs[2]["TileMapHeight"], 71);
    let objects = home.blobs[2]["Objects"].as_array().unwrap();
    assert_eq!(objects.len(), 6);
    for (object, (x, y)) in
        objects
            .iter()
            .zip([(19, 20), (20, 21), (19, 21), (20, 20), (20, 22), (19, 22)])
    {
        assert_eq!(object["ID"], 400001);
        assert_eq!(object["X"], x);
        assert_eq!(object["Y"], y);
    }
}

#[test]
fn development_friends_replace_list_and_reject_custom_configuration() {
    let args = Options::try_parse_from(["hd-server", "--dev-friends"]).unwrap();
    let (rules, repeat) = configured_replies(&args).unwrap();
    let reply = &rules.iter().find(|(kind, _)| *kind == 19838).unwrap().1[0];
    let list = protocol::messages::FriendList::from_bytes(&reply.body).unwrap();
    assert_eq!(list.0, game::dev_friends::entries());
    assert!(repeat.contains(&19838));
    let mut args = args;
    // Also enforce the conflict after TOML merging, not just Clap parsing.
    args.friends_file = Some(PathBuf::from("unused.json"));
    assert!(configured_replies(&args)
        .unwrap_err()
        .to_string()
        .contains("requires disabling friends_file"));
}

#[test]
fn experimental_friend_file_replaces_empty_reply() {
    let path = std::env::temp_dir().join(format!("hd-friends-{}.json", std::process::id()));
    std::fs::write(
        &path,
        r#"[{"id":1,"name":"Test","facebook_id":null,"gamecenter_id":null,"values":[1,0,0,0]}]"#,
    )
    .unwrap();
    let args =
        Options::try_parse_from(["hd-server", "--friends-file", path.to_str().unwrap()]).unwrap();
    let (rules, repeat) = configured_replies(&args).unwrap();
    std::fs::remove_file(&path).unwrap();
    assert_eq!(rules.iter().filter(|(kind, _)| *kind == 19838).count(), 1);
    let reply = &rules.iter().find(|(kind, _)| *kind == 19838).unwrap().1[0];
    let list = protocol::messages::FriendList::from_bytes(&reply.body).unwrap();
    assert_eq!(list.0.len(), 1);
    assert_eq!(list.0[0].name, "Test");
    assert!(repeat.contains(&19838));
}

#[test]
fn greg_rule_is_repeated_and_does_not_change_own_home() {
    let dir = std::env::temp_dir().join(format!("hd-greg-rule-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(GREG_HOME_FILE);
    std::fs::write(&path, r#"{"a":{},"b":{},"c":{}}"#).unwrap();
    let args = Options::try_parse_from([
        "hd-server",
        "--game-host",
        "test",
        "--asset-url",
        "http://test/",
        "--resources-dir",
        dir.to_str().unwrap(),
        "--reply-every",
        "16368=ping-reply",
        "--after-ready-once",
    ])
    .unwrap();
    assert!(args.after_ready_once);
    let (rules, repeat) = configured_replies(&args).unwrap();
    assert!(repeat.contains(&19838));
    let friends = &rules.iter().find(|(kind, _)| *kind == 19838).unwrap().1[0];
    assert_eq!(
        (friends.msg_type, friends.body.as_slice()),
        (26656, &[0][..])
    );
    assert!(repeat.contains(&13198));
    assert!(repeat.contains(&16368));
    let ai = &rules.iter().find(|(t, _)| *t == 13198).unwrap().1[0];
    assert_eq!(ai.msg_type, 28383);
    assert_eq!(
        AiHomeData::from_bytes(&ai.body).unwrap().home.blobs,
        load_home_json(&path, "Greg home").unwrap()
    );
    assert_eq!(
        configured_after_ready(
            &args.after_ready,
            args.home_json.as_deref(),
            game::progression::Overrides::default()
        )
        .unwrap(),
        Config::default_after_ready()
    );
    assert!(rules.iter().any(|(t, _)| *t == 19336));
}

#[test]
fn home_json_validation_and_explicit_override() {
    let path = std::env::temp_dir().join(format!("hd-home-json-{}.json", std::process::id()));
    std::fs::write(&path, br#"{"a":{"x":1},"b":{},"c":{"Objects":[]}}"#).unwrap();
    let out =
        configured_after_ready(&[], Some(&path), game::progression::Overrides::default()).unwrap();
    let home = OwnHomeData::from_bytes(&out[0].body).unwrap();
    assert_eq!(home.blobs[0], serde_json::json!({"x":1}));
    for json in [
        "not json",
        r#"{"a":{},"b":{}}"#,
        r#"{"a":{},"c":{}}"#,
        r#"{"b":{},"c":{}}"#,
        r#"{"a":null,"b":{},"c":{}}"#,
    ] {
        std::fs::write(&path, json).unwrap();
        assert!(
            configured_after_ready(&[], Some(&path), game::progression::Overrides::default())
                .unwrap_err()
                .to_string()
                .contains("--home-json")
        );
    }
    std::fs::remove_file(&path).unwrap();
    assert!(
        configured_after_ready(&[], Some(&path), game::progression::Overrides::default()).is_err()
    );
    // Explicit specs, including own-home and none, never open the file.
    for spec in ["none", "own-home", "ping-reply"] {
        assert_eq!(
            configured_after_ready(
                &[spec.into()],
                Some(&path),
                game::progression::Overrides::default()
            )
            .unwrap(),
            after_ready(&[spec.into()]).unwrap()
        );
    }
}
