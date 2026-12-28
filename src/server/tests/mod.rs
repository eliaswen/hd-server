use super::{options::parse_stat, replies::*, *};
use crate::{config, game, protocol, storage};
use std::path::{Path, PathBuf};
use clap::{CommandFactory, FromArgMatches, Parser};
use crate::protocol::{messages::{AiHomeData, OwnHomeData}, Message};

mod options;
mod replies;

#[tokio::test]
async fn stop_waits_for_the_server_after_an_interrupted_wait() {
    use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
    use std::time::Duration;

    let finished = Arc::new(AtomicBool::new(false));
    let (stop, mut stopped) = tokio::sync::watch::channel(false);
    let done = finished.clone();
    let address = "127.0.0.1:0".parse().unwrap();
    let mut server = super::Server {
        public_key: [0; 32],
        http_addr: address,
        game_addr: address,
        admin_addr: None,
        activity: Default::default(),
        stop,
        task: Some(tokio::spawn(async move {
            stopped.changed().await?;
            tokio::time::sleep(Duration::from_millis(50)).await;
            done.store(true, Ordering::SeqCst);
            Ok(())
        })),
    };
    // What the binary does on Ctrl-C.
    assert!(tokio::time::timeout(Duration::from_millis(10), server.wait()).await.is_err());
    server.stop().await.unwrap();
    assert!(finished.load(Ordering::SeqCst));
}
