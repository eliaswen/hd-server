//! Accepting admin, HTTP and game connections until the server stops.
use std::{path::PathBuf, sync::Arc};

use anyhow::Result;
use tokio::net::TcpListener;
use tracing::Instrument;

use crate::{
    net::{self, connection::ConnectionActivity, session::Config},
    storage,
    telemetry::{self, Telemetry},
};

pub(super) struct Listeners {
    pub(super) admin: Option<(TcpListener, net::admin::AdminToken)>,
    pub(super) http: TcpListener,
    pub(super) game: TcpListener,
    pub(super) store: Arc<storage::Store>,
    pub(super) bootstrap: Arc<net::http::Bootstrap>,
    pub(super) config: Arc<Config>,
    /// Written into the `start` event of every capture.
    pub(super) config_summary: serde_json::Value,
    /// Start time, the first part of every connection ID.
    pub(super) run: u128,
    pub(super) dump_dir: Option<PathBuf>,
    pub(super) dump_rotate_mb: i64,
    pub(super) activity: Arc<ConnectionActivity>,
    pub(super) telemetry: Option<Arc<Telemetry>>,
}

impl Listeners {
    pub(super) async fn serve(self, mut stopped: tokio::sync::watch::Receiver<bool>) -> Result<()> {
        let Self { admin, http, game, store, bootstrap, config, config_summary, run, dump_dir, dump_rotate_mb, activity, telemetry } = self;
        let mut session = 0u64;
        // Every connection task, so stopping closes them too.
        let mut connections = tokio::task::JoinSet::new();
        let result = loop {
            tokio::select! {
                _ = stopped.changed() => break Ok(()),
                Some(_) = connections.join_next(), if !connections.is_empty() => {}
                accepted = async {
                    match &admin {
                        Some((listener, token)) => listener.accept().await
                            .map(|(stream, peer)| (stream, peer, token.clone())),
                        None => std::future::pending().await,
                    }
                } => {
                    let (stream, peer, token) = match accepted { Ok(a) => a, Err(e) => break Err(e.into()) };
                    let store = store.clone();
                    connections.spawn(async move {
                        if let Err(error) = net::admin::serve(stream, store, &token).await {
                            tracing::warn!(%peer, %error, "admin connection failed");
                        }
                    });
                }
                accepted = http.accept() => {
                    let (stream, peer) = match accepted { Ok(a) => a, Err(e) => break Err(e.into()) };
                    let bootstrap = bootstrap.clone();
                    connections.spawn(async move {
                        if let Err(error) = net::http::serve(stream, &bootstrap).await {
                            tracing::warn!(%peer, %error, "HTTP request failed");
                        }
                    });
                }
                accepted = game.accept() => {
                    let (stream, peer) = match accepted { Ok(a) => a, Err(e) => break Err(e.into()) };
                    let connection = activity.open();
                    let id = format!("{run}-{session}");
                    let stem = dump_dir.as_ref().map(|dir| dir.join(&id));
                    session += 1;
                    let config = config.clone();
                    let summary = config_summary.clone();
                    let telemetry = telemetry.clone();
                    let span=tracing::info_span!("game_connection",peer=%peer,connection_id=%id,scenario=%config.scenario);
                    connections.spawn(async move {
                        tracing::info!(%peer, dump = ?stem, scenario = %config.scenario, "game connection accepted");
                        let result = telemetry::observe(telemetry, async {
                            let mut dumps = match &stem {
                                Some(stem) => net::connection::Dumps::create(stem, &config.scenario)
                                    .await?
                                    .rotate_after(dump_rotate_mb),
                                None => net::connection::Dumps::disabled(),
                            };
                            dumps.event("start", serde_json::json!({ "peer": peer.to_string(), "config": summary })).await?;
                            net::connection::serve(stream, dumps, &config, &connection).await
                        }).await;
                        if let Err(error) = result {
                            tracing::warn!(%peer, error = format!("{error:#}"), "game connection ended");
                        }
                    }.instrument(span));
                }
            }
        };
        connections.shutdown().await;
        result
    }
}
