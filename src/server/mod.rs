//! Server configuration ([`Options`]) and lifecycle ([`Server`]): everything
//! the `hd-server` binary does, usable from another program (an Android app
//! runs the server in-process).

mod listen;
mod mobile;
mod options;
mod replies;
pub(crate) mod startup;
#[cfg(test)]
mod tests;

pub use options::{Options, TutorialMode};
pub use mobile::FarmSummary;
pub use startup::{console_filter, public_key};

use std::sync::Arc;

use anyhow::{Context, Result};
use tokio::net::TcpListener;

use crate::{
    data,
    net::{
        self,
        connection::{ConnectionActivity, ServerStatus},
        session::{Config, Outgoing},
    },
    protocol::catalogue,
    telemetry::Telemetry,
};
use listen::Listeners;
use replies::{configured_after_ready, configured_replies, parse_outgoing_specs};
use startup::{check_resources, initial_home, load_key, parse_resources, warn_without_fishing};

/// A running server: the bootstrap HTTP listener, the game listener and,
/// when enabled, the admin listener, until [`Server::stop`].
pub struct Server {
    public_key: [u8; 32],
    http_addr: std::net::SocketAddr,
    game_addr: std::net::SocketAddr,
    admin_addr: Option<std::net::SocketAddr>,
    activity: Arc<ConnectionActivity>,
    stop: tokio::sync::watch::Sender<bool>,
    task: Option<tokio::task::JoinHandle<Result<()>>>,
}

impl Server {
    /// Validate `options`, load the resources and the account store, bind
    /// the listeners and start serving on the current Tokio runtime.
    pub async fn start(options: Options) -> Result<Self> {
        let args = options;
        let mobile_farm = args.mobile_farm_id()?;
        args.check_telemetry()?;
        let storage = args.storage_config()?;
        let admin = if args.admin && !args.no_admin {
            let token = args.admin_token.clone().context("admin API requires admin_token in the config")?;
            let address = net::admin::address(&args.admin_listen, args.admin_insecure)?;
            Some((address, token))
        } else {
            None
        };
        check_resources(&args.resources_dir)?;
        warn_without_fishing(&args.resources_dir);
        data::resource_data::configure(args.resources_dir.clone())?;
        parse_resources(&args.resources_dir)?;
        let progress = args.progress()?;
        let pinned_patcher_version = args.pinned_patcher_version()?;
        let game_host = args.game_host.clone().context("game_host is required")?;
        let updates = args.updates.as_ref()
            .map(crate::content_update::ContentUpdate::load)
            .transpose()?
            .map(Arc::new);
        let http_listener = TcpListener::bind(&args.http_listen)
            .await
            .with_context(|| format!("binding the HTTP listener to {}", args.http_listen))?;
        let asset_url = if updates.is_some() {
            format!("http://{}:{}/content/", game_host, http_listener.local_addr()?.port())
        } else {
            args.asset_url.clone().context("asset_url is required")?
        };
        let (replies, repeat_triggers) = configured_replies(&args)?;
        let initial_home = initial_home(&args, progress)?;
        // Validate the starter and every existing account before serving clients.
        // Overrides are applied to message copies, never to the store's initializer.
        progress.apply(initial_home.message())?;
        let store = Arc::new(tokio::task::spawn_blocking(move || storage.open(initial_home)).await??);
        store.set_account_recovery(args.recover_accounts);
        store.set_hd_mobile(args.hd_mobile);
        store.set_hd_mobile_farm(mobile_farm)?;
        if args.hd_mobile {
            tracing::warn!("hd-mobile mode: every client shares one account and credentials are not checked");
        }
        store.validate_progress(progress)?;
        let admin_listener = if let Some((address, token)) = admin {
            let listener = TcpListener::bind(address).await
                .with_context(|| format!("binding the admin listener to {address}"))?;
            tracing::info!(admin = %listener.local_addr()?, "admin listener enabled");
            Some((listener, token))
        } else {
            None
        };
        if !args.no_dump {
            tokio::fs::create_dir_all(&args.dump_dir).await?;
        }
        if let Some(path) = &args.env_settings {
            let bytes = tokio::fs::read(path)
                .await
                .context("reading env settings")?;
            let json = serde_json::from_slice::<serde_json::Value>(&bytes)
                .context("invalid env settings JSON")?;
            net::http::Bootstrap::check(&json);
            net::http::Bootstrap::validate(&json)?;
        }
        let secret = load_key(&args.key_file)?;
        let public = x25519_dalek::x25519(secret, x25519_dalek::X25519_BASEPOINT_BYTES);
        tracing::info!(public_key = %net::connection::hex(&public), "server public key; use with hd-patcher --server-public-key");
        let patcher_version_bounds = if pinned_patcher_version.is_some() {
            // The pin replaces the sweep, so its ceiling is never needed.
            crate::patcher_version::BoundsCache::fixed(Default::default())
        } else {
            crate::patcher_version::BoundsCache::fetching(crate::patcher_version::DEFAULT_TTL)
        };
        // Prime it once at startup; later logins refresh it when the TTL lapses.
        patcher_version_bounds.refresh_if_stale().await;
        let config = Arc::new(Config {
            secret,
            account_id: 0,
            pass_token: String::new(),
            accounts: Some(store.clone()),
            account_home: args.after_ready.is_empty() && args.test_status_notice.is_none(),
            replay_commands: args.replay_commands,
            eject_on_checksum_mismatch: args.eject_on_checksum_mismatch,
            dev_friends: args.dev_friends,
            progress,
            updates: updates.clone(),
            after_login: if args.after_login.is_empty() {
                None
            } else {
                Some(parse_outgoing_specs("--after-login", &args.after_login)?)
            },
            after_ready: if let Some(path) = &args.test_status_notice {
                vec![Outgoing {
                    msg_type: 20103,
                    body: std::fs::read(path).with_context(|| format!("reading notice body {}", path.display()))?,
                    corrupt: false,
                }]
            } else {
                configured_after_ready(&args.after_ready, args.home_json.as_deref(), progress)?
            },
            after_ready_delay: std::time::Duration::from_millis(args.after_ready_delay_ms),
            login_ok_tail: args.login_ok_tail,
            s2c_nonce_steps: args.s2c_nonce_steps.clone(),
            replies,
            after_ready_every: !args.after_ready_once,
            repeat_triggers,
            idle: std::time::Duration::from_secs(args.idle_secs),
            scenario: args.scenario.clone(),
            extended_client_integration: args.extended_client_integration,
            hd_mobile: args.hd_mobile,
            hd_mobile_version: args.hd_mobile_version.clone(),
            patcher_version_bounds,
            pinned_patcher_version,
        });
        let config_summary = config_summary(&args, &config);
        let telemetry = if args.no_telemetry {
            None
        } else {
            let id_file = args.key_file.with_file_name("telemetry-id");
            Telemetry::new(&args.telemetry, telemetry_configuration(&args), store.clone(), &id_file)?
        };
        tracing::info!(after_ready = ?config.after_ready.iter().map(|o| catalogue::label(o.msg_type)).collect::<Vec<_>>(),
            "post-login messages");
        let bootstrap = Arc::new(net::http::Bootstrap {
            game_host,
            asset_url,
            explicit_asset_url: args.explicit_asset_url || updates.is_some(),
            updates,
            override_path: args.env_settings.clone(),
        });
        let game = TcpListener::bind(&args.game_listen)
            .await
            .with_context(|| format!("binding the game listener to {}", args.game_listen))?;
        let http_addr = http_listener.local_addr()?;
        let game_addr = game.local_addr()?;
        let admin_addr = admin_listener.as_ref().map(|(listener, _)| listener.local_addr()).transpose()?;
        tracing::info!(http = %http_addr, game = %game_addr, "listening");
        let run = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos();
        let dump_dir = (!args.no_dump).then(|| args.dump_dir.clone());

        let activity = Arc::new(ConnectionActivity::default());
        let (stop, stopped) = tokio::sync::watch::channel(false);
        let listeners = Listeners {
            admin: admin_listener,
            http: http_listener,
            game,
            store,
            bootstrap,
            config,
            config_summary,
            run,
            dump_dir,
            dump_rotate_mb: args.dump_rotate_mb,
            activity: activity.clone(),
            telemetry: telemetry.clone(),
        };
        let task = tokio::spawn(async move {
            let Some(telemetry) = telemetry else {
                return listeners.serve(stopped).await;
            };
            let result = tokio::select! {
                result = listeners.serve(stopped) => result,
                never = telemetry.run() => match never {},
            };
            telemetry.finish().await;
            result
        });
        Ok(Self {
            public_key: public,
            http_addr,
            game_addr,
            admin_addr,
            activity,
            stop,
            task: Some(task),
        })
    }

    /// The X25519 public key the patched client must carry.
    pub fn public_key(&self) -> [u8; 32] {
        self.public_key
    }

    /// [`Self::public_key`] as the 64 hex characters hd-patcher takes.
    pub fn public_key_hex(&self) -> String {
        net::connection::hex(&self.public_key)
    }

    /// Where the HTTP bootstrap (`/env_settings`) listens.
    pub fn http_addr(&self) -> std::net::SocketAddr {
        self.http_addr
    }

    /// Where the game listens.
    pub fn game_addr(&self) -> std::net::SocketAddr {
        self.game_addr
    }

    /// Read a snapshot of the current game TCP connections and last incoming client traffic.
    pub fn status(&self) -> ServerStatus {
        self.activity.status()
    }

    /// Where the admin API listens, when enabled.
    pub fn admin_addr(&self) -> Option<std::net::SocketAddr> {
        self.admin_addr
    }

    /// Run until [`Self::stop`] is called elsewhere or a listener fails.
    pub async fn wait(&mut self) -> Result<()> {
        // Keep the handle until the task is done: this call may be cancelled,
        // and `stop` must still be able to wait.
        let Some(task) = &mut self.task else { return Ok(()) };
        let result = task.await;
        self.task = None;
        result.context("server task panicked")?
    }

    /// Close the listeners and every open connection, and wait until they
    /// are gone, so the ports can be bound again. Saved accounts are written
    /// atomically, so no farm is left half-saved.
    pub async fn stop(mut self) -> Result<()> {
        let _ = self.stop.send(true);
        self.wait().await
    }
}

/// The settings reported by telemetry. Tokens, connection strings, host names,
/// addresses and paths are left out: add a setting here only if it is none of
/// these.
fn telemetry_configuration(args: &Options) -> serde_json::Value {
    let updates = args.updates.as_ref().map(|updates| serde_json::json!({
        "disable_visitors": updates.disable_visitors,
        "replaced_files": updates.files.keys().collect::<Vec<_>>(),
        "recommended_patches": {
            "enabled": updates.recommended_patches.enabled,
            "disable_supercell_id": updates.recommended_patches.disable_supercell_id,
            "show_server_version_tip": updates.recommended_patches.show_server_version_tip,
            "remove_default_community_links": updates.recommended_patches.remove_default_community_links,
            "disable_social_integrations": updates.recommended_patches.disable_social_integrations,
        },
    }));
    serde_json::json!({
        "storage_backend": args.storage_backend.as_ref().map(|backend| format!("{backend:?}").to_lowercase()),
        "log_level": args.log_level,
        "admin": args.admin && !args.no_admin,
        "dump_enabled": !args.no_dump,
        "dump_rotate_mb": args.dump_rotate_mb,
        "after_ready_delay_ms": args.after_ready_delay_ms,
        "after_ready_once": args.after_ready_once,
        "idle_secs": args.idle_secs,
        "replay_commands": args.replay_commands,
        "recover_accounts": args.recover_accounts,
        "eject_on_checksum_mismatch": args.eject_on_checksum_mismatch,
        "extended_client_integration": args.extended_client_integration,
        "dev_friends": args.dev_friends,
        "hd_mobile": args.hd_mobile,
        "hd_mobile_version": args.hd_mobile_version,
        "pinned_patcher_version": args.pinned_patcher_version,
        "login_ok_tail": format!("{:?}", args.login_ok_tail).to_lowercase(),
        "s2c_nonce_steps": args.s2c_nonce_steps,
        "cash": args.cash,
        "diamonds": args.diamonds,
        "stats": args.stats,
        "xp": args.xp,
        "level": args.level,
        "tutorial": args.tutorial.map(|mode| format!("{mode:?}").to_lowercase()),
        "tutorial_done": args.tutorial_done,
        "custom_replies": args.replies.len() + args.replies_every.len(),
        "custom_after_login": !args.after_login.is_empty(),
        "custom_after_ready": !args.after_ready.is_empty(),
        "default_replies": !args.no_default_replies,
        "custom_starter_home": args.home_json.is_some(),
        "custom_friends": args.friends_file.is_some(),
        "custom_env_settings": args.env_settings.is_some(),
        "updates": updates,
    })
}

/// The effective session configuration, recorded with every capture.
fn config_summary(args: &Options, config: &Config) -> serde_json::Value {
    serde_json::json!({
        "xp": args.xp,
        "level": args.level,
        "after_login": config.after_login.as_ref().map(|outs| outs.iter().map(|o| serde_json::json!({
            "type": o.msg_type,
            "label": catalogue::label(o.msg_type),
            "body": net::connection::hex(&o.body),
            "corrupt": o.corrupt,
        })).collect::<Vec<_>>()),
        "after_ready": config.after_ready.iter().map(|o| serde_json::json!({
            "type": o.msg_type,
            "label": catalogue::label(o.msg_type),
            "body": net::connection::hex(&o.body),
            "corrupt": o.corrupt,
        })).collect::<Vec<_>>(),
        "after_ready_delay_ms": args.after_ready_delay_ms,
        "after_ready_every": config.after_ready_every,
        "repeat_triggers": config.repeat_triggers,
        "login_ok_tail": format!("{:?}", args.login_ok_tail),
        "s2c_nonce_steps": args.s2c_nonce_steps,
        "replies": config.replies.iter().map(|(t, outs)| serde_json::json!({
            "trigger": t,
            "send": outs.iter().map(|o| format!("{}:{}", o.msg_type, net::connection::hex(&o.body))).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "idle_secs": args.idle_secs,
        "env_settings": args.env_settings,
        "game_host": args.game_host,
        "version": env!("CARGO_PKG_VERSION"),
    })
}
