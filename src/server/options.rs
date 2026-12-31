//! Command-line options and the settings file that fills them in.
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use clap::{Parser, ValueEnum};

use super::startup::{check_resources, parse_resources};
use crate::{AdminToken, config, data, game, protocol, storage};

/// Initial tutorial state of new accounts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum TutorialMode {
    Completed,
    None,
}

/// Everything the server can be configured with: the `hd-server` command
/// line, which the TOML settings file fills in where a flag was not given.
///
/// [`Options::default`] gives the command-line defaults, with paths relative
/// to the working directory; [`Options::in_dir`] roots them in a directory.
#[derive(Debug, Clone, Parser)]
#[command(
    name = "hd-server",
    about = "Experimental Hay Day bootstrap, login and game-message server",
    long_about = None
)]
pub struct Options {
    /// TOML defaults; explicitly supplied CLI flags override the file.
    #[arg(long)]
    pub config: Option<PathBuf>,
    /// Directory containing runtime data tables; TOML key: resources_dir.
    #[arg(long, default_value = "resources")]
    pub resources_dir: PathBuf,
    /// Console verbosity; overrides TOML log_level and RUST_LOG.
    #[arg(long, value_parser = ["off", "error", "warn", "info", "debug", "trace"])]
    pub log_level: Option<String>,
    /// Account storage backend. Required here or as storage_backend in TOML.
    #[arg(long, value_enum)]
    pub storage_backend: Option<storage::BackendKind>,
    /// JSON account index; per-account files live beside it in <id>/.
    #[arg(long, default_value = "data/accounts.json")]
    pub accounts_file: PathBuf,
    /// Path to the SQLite account database.
    #[arg(long, default_value = "data/accounts.sqlite3")]
    pub sqlite_file: PathBuf,
    /// Read a PostgreSQL connection string from this file, or set HD_POSTGRES_URL.
    #[arg(long)]
    pub postgres_connection_file: Option<PathBuf>,
    /// Verify and migrate a stopped server's file saves into the configured empty destination.
    #[arg(long, value_name = "SOURCE_ACCOUNTS_FILE", conflicts_with = "migrate_saves_from_sqlite")]
    pub migrate_saves_from: Option<PathBuf>,
    /// Verify and export a stopped server's SQLite saves to a new file directory.
    #[arg(long, value_name = "SOURCE_SQLITE_FILE")]
    pub migrate_saves_from_sqlite: Option<PathBuf>,
    /// Replay the turns a benchmark file holds instead of serving, and time
    /// them; see --write-benchmark. Replays with --resources-dir and logs
    /// at `off` unless --log-level or RUST_LOG says otherwise.
    #[arg(long, value_name = "FILE", conflicts_with = "write_benchmark")]
    pub benchmark: Option<PathBuf>,
    /// Collect replay scenarios from the plaintext captures in --dump-dir
    /// into a benchmark file for --benchmark, and exit.
    #[arg(long, value_name = "FILE", conflicts_with = "benchmark")]
    pub write_benchmark: Option<PathBuf>,
    /// Repeat the benchmark this many times and report the fastest run.
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..=100))]
    pub benchmark_runs: u32,
    /// Target running time of the file --write-benchmark writes: every
    /// scenario is replayed once to time it, and as many as fit are kept,
    /// covering every command type and area. 0 keeps every turn.
    #[arg(long, default_value_t = 12.0)]
    pub benchmark_secs: f64,
    /// Also write the benchmark report as JSON to this file.
    #[arg(long, value_name = "FILE")]
    pub benchmark_json: Option<PathBuf>,
    /// Enable the separate admin listener (disabled by default).
    #[arg(long, conflicts_with = "no_admin")]
    pub admin: bool,
    /// Disable admin even when enabled by the config file.
    #[arg(long, conflicts_with = "admin")]
    pub no_admin: bool,
    #[arg(long, default_value = "127.0.0.1:8081")]
    pub admin_listen: String,
    /// Permit the plain HTTP admin listener on a non-loopback IP.
    #[arg(long)]
    pub admin_insecure: bool,
    /// Require this bearer token on every admin request. TOML key: admin_token.
    #[arg(skip)]
    pub admin_token: Option<AdminToken>,
    #[arg(long, default_value = "127.0.0.1:8080")]
    pub http_listen: String,
    #[arg(long, default_value = "127.0.0.1:9339")]
    pub game_listen: String,
    /// Game server hostname/IP (without a port). The client filters local IPv4 ranges.
    #[arg(long)]
    pub game_host: Option<String>,
    /// Asset base URL for clients when managed content updates are disabled.
    #[arg(long)]
    pub asset_url: Option<String>,
    /// Override bootstrap JSON; re-read on each request. Explicit --asset-url replaces assetUrlList.
    #[arg(long)]
    pub env_settings: Option<PathBuf>,
    /// Persistent 32-byte X25519 server secret; created with owner-only permissions.
    #[arg(long, default_value = "dumps/server-key.bin")]
    pub key_file: PathBuf,
    #[arg(long, default_value = "dumps/server")]
    pub dump_dir: PathBuf,
    /// Replace LoginOk with a response to Login (10101). Same specs as
    /// --after-ready; repeat or comma-separate. `none` suppresses the response.
    #[arg(long, value_delimiter = ',')]
    pub after_login: Vec<String>,
    /// Server messages sent after the client's PostLoginReady (10366), as
    /// `TYPE` or `TYPE:HEXBODY`. Repeat or comma-separate; `none` sends nothing.
    /// Default: own-home (26017, verified minimal farm data).
    #[arg(long = "after-ready", value_delimiter = ',')]
    pub after_ready: Vec<String>,
    /// Send a raw 20103 body after PostLoginReady for client notice testing.
    #[arg(long, value_name = "FILE")]
    pub test_status_notice: Option<PathBuf>,
    /// A/B/C initializer for new accounts; existing homes persist. Ignored with explicit --after-ready.
    #[arg(long)]
    pub home_json: Option<PathBuf>,
    /// Explicitly opt existing accounts into supported command replay.
    #[arg(long)]
    pub replay_commands: bool,
    /// Accept unknown account IDs and tokens, to restore accounts after server
    /// data is lost. A wrong token for a stored account is still rejected.
    #[arg(long)]
    pub recover_accounts: bool,
    /// Library only: hd-mobile mode, which signs every client in to one shared
    /// account, whatever ID and token it presents.
    #[arg(skip)]
    pub hd_mobile: bool,
    /// Library only: selected hd-mobile account (default 1).
    #[arg(skip)]
    pub hd_mobile_farm: Option<u64>,
    /// Library only: hd-mobile version to include in custom client notices.
    #[arg(skip)]
    pub hd_mobile_version: Option<String>,
    /// Library only: accept clients from exactly this hd-patcher version
    /// (major, minor, patch), and never look up the latest release. For apps
    /// that patch the client themselves. Used only with `hd_mobile`; ignored
    /// otherwise. Untagged clients are not affected.
    #[arg(skip)]
    pub pinned_patcher_version: Option<(u32, u32, u32)>,
    /// Disconnect the client when its turn checksum differs from the server's,
    /// and explain why at its next login. Only farms with command replay are
    /// checked. On by default; pass --eject-on-checksum-mismatch=false to turn
    /// it off.
    #[arg(
        long,
        action = clap::ArgAction::Set,
        num_args = 0..=1,
        require_equals = true,
        default_value_t = true,
        default_missing_value = "true"
    )]
    pub eject_on_checksum_mismatch: bool,
    /// Disable extended client integration. By default (recommended) the
    /// server requires a tagged client — turning untagged ones away — and
    /// sends login status notices as kind 9; both need a client patched with
    /// hd-patcher > 0.4.0. Pass this to serve stock/untagged clients.
    #[arg(long = "no-extended-client-integration", action = clap::ArgAction::SetFalse)]
    pub extended_client_integration: bool,
    /// New accounts only: plain cash balance (does not replace FreeCash).
    #[arg(long, value_parser = clap::value_parser!(u32).range(0..=i32::MAX as i64))]
    pub cash: Option<u32>,
    /// New accounts only: total diamond balance (FreeDiamonds is merged into it).
    #[arg(long, value_parser = clap::value_parser!(u32).range(0..=i32::MAX as i64))]
    pub diamonds: Option<u32>,
    /// New accounts only: arbitrary sparse stats, repeat --stat DATA_ID=VALUE.
    #[arg(long = "stat", value_parser = parse_stat)]
    pub stats: Vec<(u32, u32)>,
    /// Session-only XP within the current level; TOML key: xp. No automatic level-up.
    /// Cannot be combined with explicit --after-ready, including "none" or "own-home".
    #[arg(long, value_name = "XP", value_parser = clap::value_parser!(u32).range(0..=i32::MAX as i64))]
    pub xp: Option<u32>,
    /// Session-only level (1..=700 for build 1598); TOML key: level.
    /// Omitted XP is preserved. Cannot be combined with explicit --after-ready.
    #[arg(long, value_name = "LEVEL", value_parser = clap::value_parser!(u32).range(1..=700))]
    pub level: Option<u32>,
    /// Tutorial completion bitmap initialization: completed or none.
    #[arg(long, value_enum, conflicts_with = "tutorial_done")]
    pub tutorial: Option<TutorialMode>,
    /// Rows of tutorials.csv to mark complete, comma-separated (0..173).
    #[arg(long, value_delimiter = ',', conflicts_with = "tutorial", value_parser = clap::value_parser!(u32).range(0..=173))]
    pub tutorial_done: Vec<u32>,
    /// Experimental  friend entries JSON; reply to 19838 with this list.
    #[arg(long)]
    pub friends_file: Option<PathBuf>,
    /// Expose reset/resources development friends; incompatible with --friends-file.
    #[arg(long, conflicts_with = "friends_file")]
    pub dev_friends: bool,
    /// Delay in milliseconds between 10366 and after-ready messages.
    /// Farm loading was verified with 7000 ms; shorter delays are untested.
    #[arg(long, default_value_t = 7000)]
    pub after_ready_delay_ms: u64,
    /// Close game connections after this many seconds without client bytes.
    /// Closing after the world is built forces the client into phase 5.
    #[arg(long, default_value_t = 900)]
    pub idle_secs: u64,
    /// Request-triggered replies `TRIGGER=SPEC[+SPEC...]` (SPEC as in
    /// --after-ready), added to the defaults (19336 → 22151; 13447 → 22151,
    /// 23549). Each reply type is sent at most once per connection.
    #[arg(long = "reply")]
    pub replies: Vec<String>,
    /// Like --reply, but the reply is sent on every occurrence of TRIGGER.
    #[arg(long = "reply-every")]
    pub replies_every: Vec<String>,
    /// Send after-ready messages only on the first 10366. By default they
    /// are sent on every 10366, including return home from a visit.
    #[arg(long)]
    pub after_ready_once: bool,
    /// Do not install the default request-triggered replies.
    #[arg(long)]
    pub no_default_replies: bool,
    /// LoginOk ending: trimmed (verified; default), legacy or boxed (research
    /// overrides; other tails have caused intermittent client crashes).
    #[arg(long, default_value = "trimmed")]
    pub login_ok_tail: protocol::messages::LoginOkTail,
    /// Server→client nonce advance per message, comma-separated; the last
    /// value repeats (default 2, matching the client→server direction).
    #[arg(long, value_delimiter = ',', default_value = "2")]
    pub s2c_nonce_steps: Vec<u16>,
    /// Experiment label recorded in every transcript line.
    #[arg(long, default_value = "default")]
    pub scenario: String,
    /// Do not record game connections in the dump directory. Captures grow
    /// with every session and are only useful for protocol research.
    #[arg(long)]
    pub no_dump: bool,
    /// Continue a connection's capture in new files once one of them reaches
    /// this many megabytes. 0 or -1 never rotates. Old files are kept.
    #[arg(long, default_value_t = 0, allow_negative_numbers = true)]
    pub dump_rotate_mb: i64,
    /// Whether `asset_url` came from the command line, which makes it replace
    /// the `assetUrlList` of an `env_settings` override.
    #[arg(skip)]
    pub explicit_asset_url: bool,
    /// Managed content updates (TOML or library configuration).
    #[arg(skip)]
    pub updates: Option<crate::ContentUpdateOptions>,
    /// Library only: send no telemetry, whatever `telemetry` says, and start
    /// without `yes_disable_telemetry`.
    #[arg(skip)]
    pub no_telemetry: bool,
    /// Confirm that telemetry is turned off in the settings. Hidden: the error
    /// for a missing confirmation names it.
    #[arg(long, hide = true)]
    pub yes_disable_telemetry: bool,
    /// Telemetry settings (TOML or library configuration).
    #[arg(skip)]
    pub telemetry: crate::TelemetryOptions,
}

impl Options {
    pub(super) fn mobile_farm_id(&self) -> Result<u64> {
        ensure!(self.hd_mobile || self.hd_mobile_farm.is_none(), "hd_mobile_farm requires hd_mobile");
        let id = self.hd_mobile_farm.unwrap_or(1);
        ensure!(id > 0 && id <= i64::MAX as u64, "mobile farm ID must be between 1 and i64::MAX");
        Ok(id)
    }

    pub(super) fn storage_config(&self) -> Result<storage::StorageConfig> {
        let backend = self.storage_backend.as_ref().context(
            "storage backend is required; set storage_backend in TOML or pass --storage-backend",
        )?;
        match backend {
            storage::BackendKind::File => Ok(storage::StorageConfig::File {
                accounts_file: self.accounts_file.clone(),
            }),
            storage::BackendKind::Sqlite => Ok(storage::StorageConfig::Sqlite {
                database_file: self.sqlite_file.clone(),
            }),
            storage::BackendKind::Postgres => {
                let connection = match &self.postgres_connection_file {
                    Some(path) => std::fs::read_to_string(path)
                        .with_context(|| format!("reading PostgreSQL connection file {}", path.display()))?,
                    None => std::env::var("HD_POSTGRES_URL")
                        .context("PostgreSQL storage requires HD_POSTGRES_URL or --postgres-connection-file")?,
                };
                let connection = connection.trim().to_owned();
                ensure!(!connection.is_empty(), "PostgreSQL connection string is empty");
                Ok(storage::StorageConfig::Postgres { connection })
            }
        }
    }

    /// Migrate the specified file saves and return the number of verified accounts.
    pub fn migrate_saves(&self, source: PathBuf) -> Result<usize> {
        let storage = self.storage_config()?;
        check_resources(&self.resources_dir)?;
        data::resource_data::configure(self.resources_dir.clone())?;
        parse_resources(&self.resources_dir)?;
        storage.migrate_from_file(source)
    }

    /// Export a stopped SQLite save to the configured file destination.
    /// Returns the number of accounts after full read-back verification.
    pub fn migrate_saves_from_sqlite(&self, source: PathBuf) -> Result<usize> {
        let storage = self.storage_config()?;
        ensure!(matches!(storage, storage::StorageConfig::File { .. }), "SQLite export requires a file destination");
        check_resources(&self.resources_dir)?;
        data::resource_data::configure(self.resources_dir.clone())?;
        parse_resources(&self.resources_dir)?;
        storage.migrate_from_sqlite(source)
    }

    /// Refuse settings that turn telemetry off without a confirmation.
    pub(super) fn check_telemetry(&self) -> Result<()> {
        if self.no_telemetry {
            return Ok(());
        }
        let disabled = self.telemetry.disabled();
        ensure!(
            !disabled || self.yes_disable_telemetry,
            "telemetry is disabled in the config. Telemetry is very useful to development: its \
             reports show which turns and messages the server fails on, so that they can be fixed. \
             Please consider leaving it on. \
             To start without telemetry anyway, pass --yes-disable-telemetry"
        );
        if self.yes_disable_telemetry && !disabled {
            tracing::trace!("CLI arg ignored");
        }
        Ok(())
    }

    /// The patcher version to pin, or `None` to accept the whole sweep.
    pub(super) fn pinned_patcher_version(&self) -> Result<Option<(u32, u32, u32)>> {
        let Some((major, minor, patch)) = self.pinned_patcher_version else {
            return Ok(None);
        };
        // The client tag has 4 bits for major and 6 each for minor and patch.
        ensure!(
            major <= 0xf && minor <= 0x3f && patch <= 0x3f,
            "pinned_patcher_version {major}.{minor}.{patch} is out of range (at most 15.63.63)"
        );
        if !self.hd_mobile {
            tracing::warn!("pinned_patcher_version is ignored without hd_mobile");
            return Ok(None);
        }
        Ok(self.pinned_patcher_version)
    }

    /// Fill in settings from the TOML file named by `config`, for every
    /// option `matches` did not get explicitly on the command line.
    pub fn apply_config(&mut self, matches: &clap::ArgMatches) -> Result<()> {
        let Some(path) = &self.config else {
            return Ok(());
        };
        let file = config::settings::FileConfig::load(path)?;
        let explicit =
            |id| matches.value_source(id) == Some(clap::parser::ValueSource::CommandLine);
        macro_rules! merge {
            ($field:ident, $value:expr) => {
                if !explicit(stringify!($field)) {
                    if let Some(value) = $value {
                        self.$field = value;
                    }
                }
            };
        }
        if !explicit("log_level") {
            self.log_level = file.log_level;
        }
        merge!(resources_dir, file.resources_dir);
        merge!(http_listen, file.http_listen);
        merge!(game_listen, file.game_listen);
        if !explicit("game_host") {
            self.game_host = file.game_host;
        }
        if !explicit("asset_url") {
            self.asset_url = file.asset_url;
        }
        self.updates = file.updates;
        self.telemetry = file.telemetry.unwrap_or_default();
        merge!(key_file, file.key_file);
        merge!(dump_dir, file.dump_dir);
        if !explicit("no_dump")
            && let Some(enabled) = file.dump_enabled
        {
            self.no_dump = !enabled;
        }
        merge!(dump_rotate_mb, file.dump_rotate_mb);
        if !explicit("storage_backend") {
            self.storage_backend = file.storage_backend;
        }
        merge!(accounts_file, file.accounts_file);
        merge!(sqlite_file, file.sqlite_file);
        if !explicit("postgres_connection_file") {
            self.postgres_connection_file = file.postgres_connection_file;
        }
        merge!(after_ready_delay_ms, file.after_ready_delay_ms);
        merge!(idle_secs, file.idle_secs);
        merge!(admin_listen, file.admin_listen);
        if let Some(token) = file.admin_token {
            self.admin_token = Some(AdminToken::new(&token)?);
        }
        if !explicit("admin") && !explicit("no_admin") {
            self.admin = file.admin_enabled.unwrap_or(false);
        }
        if !explicit("login_ok_tail") {
            if let Some(tail) = file.login_ok_tail {
                self.login_ok_tail = tail.parse().context("config login_ok_tail")?;
            }
        }
        if !explicit("friends_file") {
            self.friends_file = file.friends_file;
        }
        if !explicit("dev_friends") {
            self.dev_friends = file.dev_friends.unwrap_or(false);
        }
        if !explicit("home_json") {
            self.home_json = file.starter_home_file;
        }
        if !explicit("env_settings") {
            self.env_settings = file.env_settings;
        }
        if !explicit("replay_commands") {
            self.replay_commands = file.replay_commands.unwrap_or(false);
        }
        if !explicit("recover_accounts") {
            self.recover_accounts = file.recover_accounts.unwrap_or(false);
        }
        if !explicit("eject_on_checksum_mismatch") {
            self.eject_on_checksum_mismatch = file.eject_on_checksum_mismatch.unwrap_or(true);
        }
        if !explicit("extended_client_integration") {
            self.extended_client_integration =
                file.extended_client_integration.unwrap_or(true);
        }
        if !explicit("cash") {
            self.cash = file.cash;
        }
        if !explicit("diamonds") {
            self.diamonds = file.diamonds;
        }
        if !explicit("stats") {
            self.stats = file
                .stats
                .unwrap_or_default()
                .iter()
                .map(|s| parse_stat(s))
                .collect::<std::result::Result<_, _>>()
                .map_err(anyhow::Error::msg)?;
        }
        if !explicit("xp") {
            self.xp = file.xp;
        }
        if !explicit("level") {
            self.level = file.level;
        }
        if !explicit("tutorial") {
            if let Some(mode) = file.tutorial {
                self.tutorial = Some(match mode.as_str() {
                    "completed" => TutorialMode::Completed,
                    "none" => TutorialMode::None,
                    other => {
                        return Err(anyhow::anyhow!(
                            "invalid tutorial mode {other:?}; expected completed or none"
                        ))
                    }
                });
            }
        }
        if !explicit("tutorial_done") {
            if let Some(rows) = file.tutorial_done {
                ensure!(
                    rows.iter().all(|&row| row < 174),
                    "tutorial-done rows must be 0..173"
                );
                self.tutorial_done = rows;
            }
        }
        Ok(())
    }

    pub(crate) fn progress(&self) -> Result<game::progression::Overrides> {
        let tutorial_words = if !self.tutorial_done.is_empty() {
            Some(game::progression::tutorial_words(&self.tutorial_done)?)
        } else {
            match self.tutorial {
                Some(TutorialMode::Completed) => {
                    Some(game::progression::tutorial_words(&(0..174).collect::<Vec<_>>())?)
                }
                Some(TutorialMode::None) => Some([0; 6]),
                None => None,
            }
        };
        let progress = game::progression::Overrides {
            level: self.level,
            xp: self.xp,
            tutorial_words,
        };
        progress.check_after_ready(&self.after_ready)?;
        Ok(progress)
    }
}

pub(super) fn parse_stat(value: &str) -> std::result::Result<(u32, u32), String> {
    let (id, quantity) = value.split_once('=').ok_or("expected DATA_ID=VALUE")?;
    let id = id.parse::<u32>().map_err(|_| "invalid data ID")?;
    let quantity = quantity
        .parse::<u32>()
        .map_err(|_| "invalid stat quantity")?;
    if id > i32::MAX as u32 || quantity > i32::MAX as u32 {
        return Err("stat IDs and quantities must fit nonnegative int32".into());
    }
    Ok((id, quantity))
}

impl Default for Options {
    /// The command-line defaults, with no settings file applied.
    fn default() -> Self {
        Self::parse_from(["hd-server"])
    }
}

impl Options {
    /// The defaults, with every relative path (resources, accounts, key,
    /// captures) placed inside `dir` instead of the working directory.
    pub fn in_dir(dir: impl AsRef<Path>) -> Self {
        let dir = dir.as_ref();
        let mut options = Self::default();
        for path in [
            &mut options.resources_dir,
            &mut options.accounts_file,
            &mut options.sqlite_file,
            &mut options.key_file,
            &mut options.dump_dir,
        ] {
            *path = dir.join(&*path);
        }
        options
    }
}
