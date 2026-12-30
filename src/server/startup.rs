//! Startup inputs: resource checks, the server key, new farms and logging.
use std::{
    io::{Read, Write},
    path::Path,
};

use anyhow::{Context, Result, bail, ensure};

use super::Options;
use crate::{game, protocol, replay};

pub(super) fn initial_home(args: &Options, progress: game::progression::Overrides) -> Result<game::home::HomeData> {
    if !args.after_ready.is_empty() {
        return Ok(game::home::HomeData::default());
    }
    let mut home = match args.home_json.as_deref() {
        Some(path) => game::home::HomeData::load(path)?,
        None => game::starter::new_home()?,
    };
    for &(id, value) in &args.stats {
        home.avatar_stats.insert(id, value);
    }
    if !args.stats.iter().any(|&(id, _)| id == 1900008)
        && (args.home_json.is_none() || !home.avatar_stats.contains_key(&1900008))
    {
        let friend_count = home.avatar_stats.get(&1900027).copied().unwrap_or(0);
        home.avatar_stats.insert(1900008, crate::replay::market::initial_count().saturating_sub(friend_count));
    }
    crate::replay::market::advance(&mut home, 0, false);
    for (id, value) in [(1900000, args.cash), (1900001, args.diamonds)] {
        if let Some(value) = value {
            home.avatar_stats.insert(id, value);
        }
    }
    // Persist initial tutorial selection for new accounts; session overrides
    // for existing accounts continue to operate on message copies only.
    if let Some(words) = progress.tutorial_words {
        home.tutorial_words = words;
    }
    game::starter::complete_tutorial_farm(&mut home.c, home.tutorial_words);
    home.validate()?;
    Ok(home)
}

pub(super) fn load_key(path: &std::path::Path) -> Result<[u8; 32]> {
    match std::fs::File::open(path) {
        Ok(mut file) => {
            let mut key = [0; 32];
            file.read_exact(&mut key)?;
            let mut extra = [0];
            if file.read(&mut extra)? != 0 {
                bail!("server key file must be exactly 32 bytes");
            }
            Ok(key)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            use std::os::unix::fs::OpenOptionsExt;
            if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
                std::fs::create_dir_all(parent)?;
            }
            let key = protocol::crypto::random()?;
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path)?;
            file.write_all(&key)?;
            file.sync_all()?;
            Ok(key)
        }
        Err(e) => Err(e.into()),
    }
}

/// The console log filter: `level` (the `log_level` option) wins over `env`
/// (`RUST_LOG`), which wins over `hd_server=info`.
pub fn console_filter(level: Option<&str>, env: Option<&str>) -> Result<tracing_subscriber::EnvFilter> {
    if let Some(level) = level {
        ensure!(
            ["off", "error", "warn", "info", "debug", "trace"].contains(&level),
            "invalid log_level {level:?}; expected off, error, warn, info, debug or trace"
        );
        return tracing_subscriber::EnvFilter::try_new(format!("hd_server={level}"))
            .context("invalid log level");
    }
    Ok(env
        .and_then(|value| tracing_subscriber::EnvFilter::try_new(value).ok())
        .unwrap_or_else(|| "hd_server=info".into()))
}

/// Every runtime table the server reads from `resources_dir`, as hd-dumper
/// writes them. `home-greg.json` and `ai_town.json` (Greg visits) and
/// `fishing_0.csv` (see [`warn_without_fishing`]) and `train_station_0.csv` are optional.
const RESOURCES: [&str; 11] = [
    "exp-levels.csv",
    "starter/level_0.json",
    "starter/game_config.json",
    "starter/tables.json",
    "starter/layout.json",
    "replay-tables.json",
    "replay-type-tables.json",
    "replay-config.json",
    "money-ids.json",
    "order-resources.json",
    "command-schema.json",
];

/// Check that every resource file exists, so a missing one fails
/// [`Server::start`](super::Server::start) instead of a game session later on.
pub(super) fn check_resources(dir: &Path) -> Result<()> {
    ensure!(
        dir.is_dir(),
        "resources directory {} does not exist; generate it with hd-dumper",
        dir.display()
    );
    let missing: Vec<&str> = RESOURCES
        .iter()
        .copied()
        .filter(|name| !dir.join(name).is_file())
        .collect();
    ensure!(
        missing.is_empty(),
        "resources directory {} is missing {}; regenerate it with hd-dumper",
        dir.display(),
        missing.join(", ")
    );
    Ok(())
}

/// Warn when players cannot fish: resources from hd-dumper 0.3.0 and older do
/// not have the lake's layout.
pub(super) fn warn_without_fishing(dir: &Path) {
    let path = dir.join(replay::lake::LAYOUT);
    if !path.is_file() {
        tracing::warn!(
            "{} is missing, so players cannot open their fishing area; \
             regenerate the resources with a newer hd-dumper (with hd-mobile: update the app first)",
            path.display()
        );
    }
}

/// Parse every table the server caches, so a broken file fails
/// [`Server::start`](super::Server::start) too.
pub(super) fn parse_resources(dir: &Path) -> Result<()> {
    std::panic::catch_unwind(|| {
        game::progression::preload();
        game::commands::preload();
        game::starter::preload();
        replay::preload();
    })
    .map_err(|panic| {
        let message = panic
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| panic.downcast_ref::<&str>().copied())
            .unwrap_or("unknown error");
        anyhow::anyhow!(
            "a runtime table in {} could not be parsed ({message}); regenerate it with hd-dumper",
            dir.display()
        )
    })
}

/// The server's X25519 public key for the secret in `key_file`, creating the
/// secret (owner-only) if it does not exist yet. This is the key to pass to
/// hd-patcher, which can happen before the server first starts.
pub fn public_key(key_file: &Path) -> Result<[u8; 32]> {
    let secret = load_key(key_file)
        .with_context(|| format!("loading server key {}", key_file.display()))?;
    Ok(x25519_dalek::x25519(secret, x25519_dalek::X25519_BASEPOINT_BYTES))
}
