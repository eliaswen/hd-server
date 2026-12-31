//! The `hd-server` binary: parse the command line and settings file, log to
//! the console, and serve until Ctrl-C.

use anyhow::Result;
use clap::{CommandFactory, FromArgMatches};
use hd_server::{Options, Server};

#[tokio::main]
async fn main() -> Result<()> {
    let matches = Options::command().get_matches();
    let mut options = Options::from_arg_matches(&matches)?;
    options.apply_config(&matches)?;
    options.explicit_asset_url =
        matches.value_source("asset_url") == Some(clap::parser::ValueSource::CommandLine);

    let env_log = std::env::var("RUST_LOG").ok();
    // Replay notes would otherwise be formatted and logged for every turn.
    let quiet = options.benchmark.is_some() && options.log_level.is_none() && env_log.is_none();
    tracing_subscriber::fmt()
        .with_env_filter(hd_server::console_filter(
            if quiet { Some("off") } else { options.log_level.as_deref() },
            env_log.as_deref(),
        )?)
        .init();

    if let Some(source) = options.migrate_saves_from.take() {
        let count = tokio::task::spawn_blocking(move || options.migrate_saves(source)).await??;
        println!("Migrated and verified {count} accounts.");
        return Ok(());
    }

    if let Some(source) = options.migrate_saves_from_sqlite.take() {
        let count = tokio::task::spawn_blocking(move || options.migrate_saves_from_sqlite(source)).await??;
        println!("Migrated and verified {count} accounts.");
        return Ok(());
    }

    if let Some(path) = options.write_benchmark.take() {
        hd_server::benchmark::write(&options, &path, (options.benchmark_secs > 0.0).then_some(options.benchmark_secs))?;
        return Ok(());
    }

    if options.benchmark.is_some() {
        let report = hd_server::benchmark::run(&options, options.benchmark_runs as usize)?;
        print!("{}", report.text());
        if let Some(path) = options.benchmark_json.take() {
            std::fs::write(&path, serde_json::to_vec_pretty(&report)?)?;
        }
        // A scenario that stopped early means a replay failed, not a slow one.
        if !report.failures.is_empty() {
            std::process::exit(1);
        }
        return Ok(());
    }

    let mut server = match Server::start(options).await {
        Ok(server) => server,
        Err(error) => {
            tracing::error!("{error:#}");
            std::process::exit(1);
        }
    };
    tokio::select! {
        result = server.wait() => result,
        _ = tokio::signal::ctrl_c() => server.stop().await,
    }
}
