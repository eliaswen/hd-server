use super::*;
use crate::protocol::Message;

fn hex(bytes: &[u8]) -> String {
    crate::net::connection::hex(bytes)
}

#[test]
fn benchmark_file_round_trips() {
    let scenario = Scenario {
        name: "capture #1".into(),
        area: Area::Greg,
        home: "0102".into(),
        entry: Some("0304".into()),
        turns: vec!["00".into(), "0506".into()],
    };
    let benchmark = Benchmark { version: VERSION, scenarios: vec![scenario] };
    let path = std::env::temp_dir().join(format!("hd-benchmark-{}.json", std::process::id()));
    benchmark.save(&path).unwrap();
    assert_eq!(Benchmark::load(&path).unwrap().scenarios, benchmark.scenarios);
    std::fs::write(&path, br#"{"version":99,"scenarios":[]}"#).unwrap();
    let error = Benchmark::load(&path).err().unwrap().to_string();
    assert!(error.contains("version 99"), "{error}");
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn a_home_rebuilt_from_its_message_replays_the_turns_that_followed() {
    let mut home = crate::game::starter::new_home().unwrap();
    home.clock = 1_767_326_645;
    home.avatar_stats.insert(1900003, 25);
    let message = home.message();
    let rebuilt = HomeData::from_message(&message);
    // Everything the message carries comes back: stats, blobs and unlock bits.
    assert_eq!(rebuilt.message(), message);
    assert_eq!(rebuilt.clock, home.clock);
    assert!(rebuilt.table_unlocks);
    assert_eq!(rebuilt.avatar_stats, message.avatar_stats);
    assert_eq!(rebuilt.replay_state, serde_json::json!({}));

    let commands = (400000..400006)
        .flat_map(|id| [vec![2, id, 1], vec![22, id, 1], vec![23, id, 1]])
        .collect::<Vec<_>>();
    let turn = crate::replay::tests::turn(304, &commands);
    let scenario = Scenario {
        name: "starter".into(),
        area: Area::Farm,
        home: hex(&message.to_bytes()),
        entry: None,
        turns: vec![hex(&turn)],
    };
    let result = replay(&scenario, None);
    assert!(result.skipped.is_none() && result.error.is_none(), "{result:?}");
    assert_eq!((result.turns, result.commands), (1, 18));
    assert!(result.notes.is_empty(), "{:?}", result.messages);
    assert_eq!(result.objects, home.c["Objects"].as_array().unwrap().len());
    assert_eq!(result.turn_micros.len(), 1);

    // Bits survive too: a land expansion is not a table unlock.
    let mut expanded = home.clone();
    expanded.replay_state["Bits"] = serde_json::json!({"80": [3, 1]});
    let message = expanded.message();
    let rebuilt = HomeData::from_message(&message);
    assert_eq!(rebuilt.message().unlocked, message.unlocked, "{:?} vs {:?} (tables {:?})", rebuilt.message().unlocked, message.unlocked, crate::game::starter::unlocks(1));
    assert_eq!(rebuilt.message(), message);
    assert_eq!(rebuilt.replay_state["Bits"], serde_json::json!({"80": [3, 1]}));
}

#[test]
fn a_run_times_the_file_and_tells_two_reports_apart() {
    let mut home = crate::game::starter::new_home().unwrap();
    home.clock = 1_767_326_645;
    let message = home.message();
    let turn = crate::replay::tests::turn(304, &(400000..400006).flat_map(|id| [vec![2, id, 1], vec![22, id, 1], vec![23, id, 1]]).collect::<Vec<_>>());
    let benchmark = Benchmark {
        version: VERSION,
        scenarios: vec![Scenario {
            name: "starter".into(),
            area: Area::Farm,
            home: hex(&message.to_bytes()),
            entry: None,
            turns: vec![hex(&turn)],
        }],
    };
    let path = std::env::temp_dir().join(format!("hd-benchmark-run-{}.json", std::process::id()));
    benchmark.save(&path).unwrap();
    let mut options = Options::default();
    options.benchmark = Some(path.clone());
    let report = run(&options, 2).unwrap();
    std::fs::remove_file(&path).unwrap();
    assert_eq!((report.runs, report.wall_secs.len()), (2, 2));
    assert_eq!((report.turns, report.commands), (1, 18));
    assert!(report.failures.is_empty() && report.skipped.is_empty());
    assert_eq!(report.server_version, env!("CARGO_PKG_VERSION"));
    assert_eq!(report.benchmark_digest.len(), 40);
    assert_eq!(report.command_types.len(), 3);
    let text = report.text();
    assert!(text.starts_with("Turn replay benchmark:") && text.contains(&report.benchmark_digest), "{text}");
    assert!(serde_json::to_vec(&report).is_ok());
}

#[test]
fn fit_keeps_every_command_type_within_the_budget() {
    let home = crate::game::starter::new_home().unwrap();
    let message = hex(&home.message().to_bytes());
    // Two cheap scenarios with distinct commands, one expensive with none new.
    let turn = |tick: u32, commands: &[Vec<u32>]| hex(&crate::replay::tests::turn(tick, commands));
    let mut scenarios = Vec::new();
    for (index, commands) in [[vec![34, 3600001, 1]], [vec![35, 3600001, 1]], [vec![1, 400000, 400001, 10]]].iter().enumerate() {
        scenarios.push(Scenario {
            name: format!("s{index}"),
            area: Area::Farm,
            home: message.clone(),
            entry: None,
            turns: (0..index + 1).map(|_| turn(10, commands)).collect(),
        });
    }
    let benchmark = Benchmark { version: VERSION, scenarios };
    let mut results: Vec<ScenarioResult> = benchmark.scenarios.iter().map(|_| ScenarioResult::default()).collect();
    for (index, result) in results.iter_mut().enumerate() {
        result.replay = Duration::from_secs_f64(1.0 + index as f64);
        result.turn_micros = vec![0; index + 1];
    }
    let fitted = fit(&benchmark, &results, 3.0);
    // The first two cover the types; the third costs 3 s and does not fit.
    assert_eq!(fitted.scenarios.iter().map(|scenario| scenario.name.as_str()).collect::<Vec<_>>(), ["s0", "s1"]);
    let fitted = fit(&benchmark, &results, 10.0);
    assert_eq!(fitted.scenarios.len(), 3);
    // A scenario that could not be replayed is never fitted.
    results[0].skipped = Some("no eligible goods".into());
    let fitted = fit(&benchmark, &results, 10.0);
    assert_eq!(fitted.scenarios.iter().map(|scenario| scenario.name.as_str()).collect::<Vec<_>>(), ["s1", "s2"]);
}

#[test]
fn collected_messages_lose_names() {
    let mut message = crate::game::starter::new_home().unwrap().message();
    message.farm_name = Some("My farm".into());
    let body = generate::anonymize(&hex(&message.to_bytes()), false).unwrap();
    message.farm_name = Some("test".into());
    assert_eq!(body, hex(&message.to_bytes()));
}
