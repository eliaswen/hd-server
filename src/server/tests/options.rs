//! Option precedence, new-account defaults and progress overrides.
use super::*;

#[test]
fn log_level_precedence_and_validation() {
    let path = std::env::temp_dir().join(format!("hd-log-config-{}.toml", std::process::id()));
    std::fs::write(&path, "log_level = 'debug'\n").unwrap();
    let matches = Options::command()
        .try_get_matches_from(["hd-server", "--config", path.to_str().unwrap()])
        .unwrap();
    let mut args = Options::from_arg_matches(&matches).unwrap();
    args.apply_config(&matches).unwrap();
    
    assert_eq!(
        console_filter(args.log_level.as_deref(), Some("hd_server=error"))
            .unwrap()
            .to_string(),
        "hd_server=debug"
    );
    let matches = Options::command()
        .try_get_matches_from([
            "hd-server",
            "--config",
            path.to_str().unwrap(),
            "--log-level",
            "info",
        ])
        .unwrap();
    let mut args = Options::from_arg_matches(&matches).unwrap();
    args.apply_config(&matches).unwrap();
    assert_eq!(
        console_filter(args.log_level.as_deref(), Some("hd_server=trace"))
            .unwrap()
            .to_string(),
        "hd_server=info"
    );
    assert_eq!(
        console_filter(None, Some("hd_server::session=trace"))
            .unwrap()
            .to_string(),
        "hd_server::session=trace"
    );
    assert_eq!(
        console_filter(None, None).unwrap().to_string(),
        "hd_server=info"
    );
    assert!(Options::try_parse_from(["hd-server", "--log-level", "verbose"]).is_err());
    assert!(console_filter(Some("verbose"), None).is_err());
    for level in ["off", "error", "warn", "info", "debug", "trace"] {
        assert!(console_filter(Some(level), None).is_ok());
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn library_only_options_are_refused_on_the_command_line_and_in_the_config() {
    let defaults = Options::default();
    assert!(!defaults.hd_mobile);
    assert_eq!(defaults.hd_mobile_farm, None);
    assert_eq!(defaults.hd_mobile_version, None);
    assert_eq!(defaults.pinned_patcher_version, None);
    for flag in ["--hd-mobile", "--hd-mobile-farm=2", "--hd-mobile-version=1.2.3", "--pinned-patcher-version=0.5.0", "--no-telemetry"] {
        assert!(Options::try_parse_from(["hd-server", flag]).is_err(), "{flag}");
    }
    let path = std::env::temp_dir().join(format!("library-only-{}.toml", std::process::id()));
    for line in ["hd_mobile = true\n", "hd_mobile_farm = 2\n", "hd_mobile_version = \"1.2.3\"\n", "pinned_patcher_version = [0, 5, 0]\n", "no_telemetry = true\n"] {
        std::fs::write(&path, line).unwrap();
        let matches = Options::command()
            .try_get_matches_from(["hd-server", "--config", path.to_str().unwrap()])
            .unwrap();
        let mut args = Options::from_arg_matches(&matches).unwrap();
        assert!(args.apply_config(&matches).is_err(), "{line}");
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn checksum_ejection_is_on_unless_turned_off() {
    let parse = |path: &std::path::Path, extra: &[&str]| {
        let mut argv = vec!["hd-server", "--config", path.to_str().unwrap()];
        argv.extend(extra);
        let matches = Options::command().try_get_matches_from(argv).unwrap();
        let mut args = Options::from_arg_matches(&matches).unwrap();
        args.apply_config(&matches).unwrap();
        args.eject_on_checksum_mismatch
    };
    let path = std::env::temp_dir().join(format!("hd-eject-config-{}.toml", std::process::id()));
    std::fs::write(&path, "").unwrap();
    assert!(parse(&path, &[]));
    assert!(!parse(&path, &["--eject-on-checksum-mismatch=false"]));
    std::fs::write(&path, "eject_on_checksum_mismatch = false\n").unwrap();
    assert!(!parse(&path, &[]));
    assert!(parse(&path, &["--eject-on-checksum-mismatch"]));
    std::fs::remove_file(path).unwrap();
}

#[test]
fn new_account_defaults_overrides_and_config_precedence() {
    let path =
        std::env::temp_dir().join(format!("hd-starter-config-{}.toml", std::process::id()));
    std::fs::write(
        &path,
        "cash = 500\ndiamonds = 20\nstats = ['1600000=12','1900000=7']\n",
    )
    .unwrap();
    let matches = Options::command()
        .try_get_matches_from([
            "hd-server",
            "--config",
            path.to_str().unwrap(),
            "--cash",
            "900",
            "--stat",
            "1600000=15",
            "--tutorial",
            "completed",
        ])
        .unwrap();
    let mut args = Options::from_arg_matches(&matches).unwrap();
    args.apply_config(&matches).unwrap();
    let home = initial_home(&args, args.progress().unwrap()).unwrap();
    assert_eq!(home.avatar_stats[&1900000], 900);
    assert_eq!(home.avatar_stats[&1900001], 20);
    assert_eq!(home.avatar_stats[&1600000], 15);
    assert!(!home.avatar_stats.contains_key(&1900131));
    assert!(home.table_unlocks);
    assert!(!home.c["Objects"]
        .as_array()
        .unwrap()
        .iter()
        .any(|o| o["ID"] == 2100003));
    assert_eq!(
        serde_json::from_value::<game::home::HomeData>(serde_json::to_value(&home).unwrap()).unwrap(),
        home
    );
    for pair in ["-1=0", "1=-1", "2147483648=1", "1=2147483648", "1", "x=2"] {
        assert!(parse_stat(pair).is_err());
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn config_file_and_explicit_cli_precedence() {
    let path = std::env::temp_dir().join(format!("hd-settings-{}.toml", std::process::id()));
    std::fs::write(
        &path,
        r#"
http_listen = "127.0.0.1:18080"
game_listen = "127.0.0.1:19339"
game_host = "file-host"
asset_url = "http://file/assets/"
key_file = "file-key"
dump_dir = "file-dumps"
login_ok_tail = "trimmed"
home_delay_ms = 7500
idle_secs = 1800
storage_backend = "file"
accounts_file = "data/test-accounts.json"
sqlite_file = "data/test-accounts.sqlite3"
starter_home_file = "home-starter.json"
admin_enabled = true
admin_listen = "127.0.0.1:18081"
admin_token = "test-admin-token"
dump_enabled = false
dump_rotate_mb = 50
level = 5
xp = 30
"#,
    )
    .unwrap();
    let matches = Options::command()
        .try_get_matches_from(["hd-server", "--config", path.to_str().unwrap()])
        .unwrap();
    let mut args = Options::from_arg_matches(&matches).unwrap();
    args.apply_config(&matches).unwrap();
    assert_eq!(args.http_listen, "127.0.0.1:18080");
    assert_eq!((args.level, args.xp), (Some(5), Some(30)));
    args.progress()
        .unwrap()
        .apply(OwnHomeData::default())
        .unwrap();
    assert_eq!(args.game_listen, "127.0.0.1:19339");
    assert_eq!(args.game_host.as_deref(), Some("file-host"));
    assert_eq!(args.after_ready_delay_ms, 7500);
    assert_eq!(args.idle_secs, 1800);
    assert!(args.admin);
    assert!(args.admin_token.is_some());
    assert!(!format!("{args:?}").contains("test-admin-token"));
    assert!(args.no_dump);
    assert_eq!(args.dump_rotate_mb, 50);
    assert_eq!(args.storage_backend, Some(storage::BackendKind::File));
    assert_eq!(args.accounts_file, PathBuf::from("data/test-accounts.json"));
    assert_eq!(args.sqlite_file, PathBuf::from("data/test-accounts.sqlite3"));
    let matches = Options::command()
        .try_get_matches_from([
            "hd-server",
            "--config",
            path.to_str().unwrap(),
            "--http-listen",
            "127.0.0.1:8080",
            "--game-host",
            "cli-host",
            "--after-ready-delay-ms",
            "7000",
            "--idle-secs",
            "900",
            "--storage-backend",
            "sqlite",
            "--sqlite-file",
            "data/cli.sqlite3",
            "--accounts-file",
            "data/cli.json",
            "--level",
            "1",
            "--xp",
            "0",
            "--no-admin",
            "--dump-rotate-mb",
            "-1",
        ])
        .unwrap();
    let mut args = Options::from_arg_matches(&matches).unwrap();
    args.apply_config(&matches).unwrap();
    assert_eq!(args.dump_rotate_mb, -1);
    assert_eq!(args.http_listen, "127.0.0.1:8080");
    assert_eq!(args.game_host.as_deref(), Some("cli-host"));
    assert_eq!((args.level, args.xp), (Some(1), Some(0)));
    args.progress()
        .unwrap()
        .apply(OwnHomeData::default())
        .unwrap();
    assert_eq!(args.after_ready_delay_ms, 7000);
    assert_eq!(args.idle_secs, 900);
    assert!(args.no_admin);
    assert!(!args.admin);
    assert_eq!(args.storage_backend, Some(storage::BackendKind::Sqlite));
    assert_eq!(args.accounts_file, PathBuf::from("data/cli.json"));
    assert!(matches!(args.storage_config().unwrap(), storage::StorageConfig::Sqlite { database_file }
        if database_file == PathBuf::from("data/cli.sqlite3")));
    for (flag, value, expected) in [
        ("--xp", "0", (Some(5), Some(0))),
        ("--level", "6", (Some(6), Some(30))),
    ] {
        let matches = Options::command()
            .try_get_matches_from([
                "hd-server",
                "--config",
                path.to_str().unwrap(),
                flag,
                value,
            ])
            .unwrap();
        let mut args = Options::from_arg_matches(&matches).unwrap();
        args.apply_config(&matches).unwrap();
        assert_eq!((args.level, args.xp), expected);
    }
    std::fs::write(&path, "sqlite_file = 'data/explicit-path.sqlite3'").unwrap();
    let config_only = ["hd-server", "--config", path.to_str().unwrap()];
    let matches = Options::command().try_get_matches_from(config_only).unwrap();
    let mut args = Options::from_arg_matches(&matches).unwrap();
    args.apply_config(&matches).unwrap();
    let error = args.storage_config().err().unwrap();
    assert!(error.to_string().contains("storage backend is required"));
    let matches = Options::command()
        .try_get_matches_from(config_only.into_iter().chain(["--storage-backend", "sqlite"]))
        .unwrap();
    let mut args = Options::from_arg_matches(&matches).unwrap();
    args.apply_config(&matches).unwrap();
    assert!(matches!(args.storage_config().unwrap(), storage::StorageConfig::Sqlite { database_file }
        if database_file == Path::new("data/explicit-path.sqlite3")));
    std::fs::write(&path, "unknown_key = true").unwrap();
    assert!(config::settings::FileConfig::load(&path).is_err());
    std::fs::write(&path, "storage_backend = 'sqlite'").unwrap();
    let file = config::settings::FileConfig::load(&path).unwrap();
    assert_eq!(file.storage_backend, Some(storage::BackendKind::Sqlite));
    std::fs::write(&path, "storage_backend = 'unsupported'").unwrap();
    let error = config::settings::FileConfig::load(&path).err().unwrap();
    assert!(format!("{error:#}").contains("unknown variant `unsupported`"));
    let error = Options::try_parse_from(["hd-server", "--storage-backend", "unsupported"])
        .err()
        .unwrap();
    assert_eq!(error.kind(), clap::error::ErrorKind::InvalidValue);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn progress_cli_generates_verified_bytes_and_rejects_invalid_values() {
    for (flags, expected) in [
        (vec!["--xp", "0"], vec![1, 0xa3, 0xf7, 0xe7, 1, 0]),
        (vec!["--xp", "7"], vec![1, 0xa3, 0xf7, 0xe7, 1, 7]),
        (
            vec!["--level", "1", "--xp", "7"],
            vec![2, 0xa2, 0xf7, 0xe7, 1, 1, 0xa3, 0xf7, 0xe7, 1, 7],
        ),
        (
            vec!["--level", "5", "--xp", "30"],
            vec![2, 0xa2, 0xf7, 0xe7, 1, 5, 0xa3, 0xf7, 0xe7, 1, 30],
        ),
        (vec!["--level", "5"], vec![1, 0xa2, 0xf7, 0xe7, 1, 5]),
    ] {
        let args = Options::try_parse_from(std::iter::once("hd-server").chain(flags)).unwrap();
        let messages =
            configured_after_ready(&args.after_ready, None, args.progress().unwrap()).unwrap();
        let original = OwnHomeData::default().to_bytes();
        assert_eq!(&messages[0].body[365..365 + expected.len()], expected);
        assert_eq!(&messages[0].body[365 + expected.len()..], &original[366..]);
    }
    for flags in [
        ["--xp", "-1"],
        ["--xp", "2147483648"],
        ["--xp", "4294967296"],
        ["--xp", "seven"],
        ["--level", "0"],
        ["--level", "701"],
        ["--level", "-1"],
    ] {
        assert!(Options::try_parse_from(std::iter::once("hd-server").chain(flags)).is_err());
    }
    let args = Options::try_parse_from(["hd-server", "--xp", "27"]).unwrap();
    assert!(configured_after_ready(&[], None, args.progress().unwrap())
        .unwrap_err()
        .to_string()
        .contains("below 27"));
}

#[test]
fn starter_home_stats_and_progress_are_merged() {
    let path =
        std::env::temp_dir().join(format!("hd-progress-home-{}.json", std::process::id()));
    let home = game::home::HomeData {
        avatar_stats: std::collections::BTreeMap::from([
            (1_900_000, 100),
            (1_900_002, 5),
            (1_900_003, 30),
        ]),
        ..game::home::HomeData::default()
    };
    let saved = serde_json::to_vec(&home).unwrap();
    std::fs::write(&path, &saved).unwrap();
    let progress = game::progression::Overrides {
        level: None,
        xp: Some(7),
        tutorial_words: None,
    };
    let out = configured_after_ready(&[], Some(&path), progress).unwrap();
    let decoded = OwnHomeData::from_bytes(&out[0].body).unwrap();
    assert_eq!(decoded, progress.apply(home.message()).unwrap());
    assert_eq!(decoded.avatar_stats.len(), 3);
    assert_eq!(std::fs::read(&path).unwrap(), saved);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn progress_rejects_explicit_after_ready_including_config_defaults() {
    for spec in [
        "none",
        "own-home",
        "26017:00",
        "26017@missing-file.bin",
        "ping-reply",
    ] {
        let args =
            Options::try_parse_from(["hd-server", "--xp", "0", "--after-ready", spec]).unwrap();
        assert!(args
            .progress()
            .unwrap_err()
            .to_string()
            .contains("explicit --after-ready"));
        // Conflict is detected before touching a supplied raw file.
        assert!(configured_after_ready(
            &args.after_ready,
            None,
            game::progression::Overrides {
                level: Some(1),
                xp: None,
                tutorial_words: None,
            }
        )
        .unwrap_err()
        .to_string()
        .contains("explicit --after-ready"));
        // Existing raw behavior remains exact without progress overrides.
        if spec == "26017:00" {
            assert_eq!(
                configured_after_ready(
                    &args.after_ready,
                    None,
                    game::progression::Overrides::default()
                )
                .unwrap()[0]
                    .body,
                [0]
            );
        }
    }
    let path = std::env::temp_dir().join(format!("hd-progress-{}.toml", std::process::id()));
    for content in ["level = 0", "level = 701", "xp = 27", "xp = 2147483648"] {
        std::fs::write(&path, content).unwrap();
        let matches = Options::command()
            .try_get_matches_from(["hd-server", "--config", path.to_str().unwrap()])
            .unwrap();
        let mut args = Options::from_arg_matches(&matches).unwrap();
        args.apply_config(&matches).unwrap();
        assert!(configured_after_ready(&[], None, args.progress().unwrap()).is_err());
    }
    for content in ["xp = -1", "level = -1", "xp = 4294967296"] {
        std::fs::write(&path, content).unwrap();
        assert!(config::settings::FileConfig::load(&path).is_err());
    }
    std::fs::write(&path, "xp = 7").unwrap();
    let matches = Options::command()
        .try_get_matches_from([
            "hd-server",
            "--config",
            path.to_str().unwrap(),
            "--after-ready",
            "26017:00",
        ])
        .unwrap();
    let mut args = Options::from_arg_matches(&matches).unwrap();
    args.apply_config(&matches).unwrap();
    assert!(args.progress().is_err());
    std::fs::remove_file(path).unwrap();
}

#[test]
fn telemetry_configuration_has_no_secrets_addresses_or_paths() {
    let mut options = Options::in_dir("/secret-dir");
    options.admin_token = Some(crate::AdminToken::new(&"5ecret".repeat(8)).unwrap());
    options.game_host = Some("secret-host.example".into());
    options.asset_url = Some("http://secret-host.example/".into());
    options.postgres_connection_file = Some("/secret-dir/postgres".into());
    options.home_json = Some("/secret-dir/home.json".into());
    options.updates = Some(crate::ContentUpdateOptions {
        assets_dir: "/secret-dir/assets".into(),
        files: [("data/a.csv".into(), "/secret-dir/a.csv".into())].into(),
        ..Default::default()
    });
    let text = crate::server::telemetry_configuration(&options).to_string();
    for secret in ["secret", "5ecret", "127.0.0.1"] {
        assert!(!text.contains(secret), "{text}");
    }
    assert!(text.contains("data/a.csv") && text.contains("\"custom_starter_home\":true"), "{text}");
}

#[test]
fn turning_telemetry_off_in_the_config_needs_a_confirmation() {
    let path = std::env::temp_dir().join(format!("hd-telemetry-config-{}.toml", std::process::id()));
    let load = |text: &str, extra: &[&str]| {
        std::fs::write(&path, text).unwrap();
        let mut argv = vec!["hd-server", "--config", path.to_str().unwrap()];
        argv.extend(extra);
        let matches = Options::command().try_get_matches_from(argv).unwrap();
        let mut args = Options::from_arg_matches(&matches).unwrap();
        args.apply_config(&matches).unwrap();
        args
    };
    let off = "[telemetry]\nenabled = false\n";
    let mut args = load(off, &[]);
    let error = args.check_telemetry().unwrap_err().to_string();
    assert!(error.contains("--yes-disable-telemetry") && error.contains("very useful"), "{error}");
    args.no_telemetry = true;
    args.check_telemetry().unwrap();
    load(off, &["--yes-disable-telemetry"]).check_telemetry().unwrap();
    load("", &[]).check_telemetry().unwrap();
    std::fs::remove_file(&path).unwrap();
    assert!(!Options::command().render_long_help().to_string().contains("disable-telemetry"));
}
