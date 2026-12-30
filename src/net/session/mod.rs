//! Per-connection protocol state machine, independent of I/O.
//!
//! The client's connection layer (`0x2aad40` frame decoder) moves through
//! states 3 (await ServerHello) → 4 (await LoginOk) → 5 (terminal,
//! encrypted). This mirrors it from the server side. Server→client messages
//! after LoginOk are sealed with the session key and the server nonce from
//! LoginOk, advanced by 2 per message; live-verified with a StatusNotice
//! (20103) that the client decoded and displayed.
//!
//! A server frame that fails the client's decryption is reported with 10099
//! (body: BE32 type of that frame), after which the client closes the
//! connection and logs in again. A server-sent 29997 is not decrypted by the
//! client and does not consume a nonce (LIVE_TEST_FEEDBACK.md §6).

mod cipher;
mod config;
mod delivery;
mod established;
mod handshake;
mod notices;
mod outgoing;
mod records;
mod replies;
mod social;
#[cfg(test)]
pub(crate) mod tests;
mod turns;
mod visits;

pub use config::Config;
pub use outgoing::Outgoing;
pub use records::{Direction, Record};

use anyhow::{Context, Result, bail, ensure};

use crate::{
    protocol::{
        Message, catalogue, crypto,
        messages::{
            ChangeHomeName, ChangeHomeNameResponse, ClientHello, EndClientTurn, FriendIdReport,
            FriendListRequest, GregPurchaseRequest, LoginOk, NewspaperRequest, OwnHomeData,
            PostLoginReady, RoadsideStandRefill, RoadsideStandSold, ServerHello, StatusNotice,
            TurnCommand, ids,
        },
        scframe::Frame,
    },
    replay::Replay,
    storage::{BadCredentials, Store},
    telemetry,
};
use cipher::{Cipher, seal};
use delivery::log_home_delivery;
use records::{push_clear, record_in};
use visits::{VisitOutcome, update_visit_stand};

/// 20103 kind that shows "Server offline" with the server's own text and a
/// retry button. Send only while the client is loading, since it writes to
/// the loading screen. Kind 9 can erase the saved login.
const LOGIN_TEXT_NOTICE: u32 = 10;

/// FishingDataMessage: loads the player's own fishing area.
const FISHING_DATA: u16 = 22852;

/// Status-notice kind used under extended client integration. Kind 9 is the
/// richer notice; its OK button clears the login on a stock client, but a
/// client patched with hd-patcher > 0.4.0 suppresses that logout.
const EXTENDED_TEXT_NOTICE: u32 = 9;

/// The 20103 kind for a login refusal. Kind 9 is used only for an extended
/// client that was patched with keep-login-on-kick (the flag that suppresses
/// the kind-9 logout). Untagged clients, clients patched without that flag, and
/// servers with extended integration off all get the always-safe kind 10.
fn login_notice_kind(extended_client_integration: bool, tag: u32) -> u32 {
    let keeps_login =
        crate::protocol::client_tag::decode(tag).is_some_and(|d| d.keep_login_on_kick);
    if extended_client_integration && keeps_login {
        EXTENDED_TEXT_NOTICE
    } else {
        LOGIN_TEXT_NOTICE
    }
}

#[derive(Default)]
pub struct Step {
    /// Frames to send now; `records` covers them and the inbound frame.
    pub replies: Vec<Frame>,
    pub records: Vec<Record>,
    /// Messages to send after `Config::after_ready_delay`. They are sealed
    /// only when sent ([`Session::seal_deferred`]), keeping nonce order.
    pub deferred: Vec<Outgoing>,
    /// Close shortly after writing the immediate replies; discard queued input/deferred output.
    pub close: bool,
    /// A replacement home invalidates snapshots queued before the reset.
    pub clear_deferred: bool,
    account_home_delivered: bool,
}

#[allow(clippy::large_enum_variant)] // one per connection
enum State {
    AwaitHello,
    AwaitLogin {
        challenge: [u8; 24],
        fingerprint: String,
    },
    UpdateSent,
    LoginRejected,
    Established {
        rx: Cipher,
        tx: Cipher,
        ready_handled: bool,
        sent: u32,
        acked: u32,
        replied_types: std::collections::HashSet<u16>,
        seen: std::collections::HashMap<u16, u32>,
    },
}

/// A visited player: account ID, delivered home and simulated farm.
type PlayerVisit = (u64, crate::game::home::HomeData, Replay);

/// What [`Session::next_push`] waited for.
pub(crate) enum Push {
    /// Another game took over the shared hd-mobile account.
    Displaced,
    /// A neighborhood update, or `None` once the queue has closed.
    Social(Option<Outgoing>),
}

pub struct Session<'a> {
    config: &'a Config,
    state: State,
    account: Option<crate::storage::Account>,
    replay: Option<Replay>,
    // The client retains its own world while visiting. Without a resent 26017,
    // returning must resume these serials, not invent a fresh loaded world.
    away_replay: Option<Replay>,
    greg_replay: Option<Replay>,
    pending_help: Vec<std::sync::Arc<crate::storage::help::FarmHelp>>,
    pending_purchases: Vec<std::sync::Arc<crate::storage::market::Purchase>>,
    own_world_replaced: bool,
    player_visit: Option<PlayerVisit>,
    /// Set while the client is in the fishing area this server sent.
    lake_checksum: Option<crate::replay::LakeChecksum>,
    lake_replay: Option<Replay>,
    town_replay: Option<Replay>,
    mode: Option<u8>,
    social: Option<crate::storage::Subscription>,
    follower_cursor: Option<u64>,
    pending_donation: Option<std::sync::Arc<crate::storage::request_board::Donation>>,
    deferred_donation: Option<crate::protocol::neighborhood::DonationRequest>,
    delivered_neighborhood: Option<crate::protocol::neighborhood::AvatarNeighborhood>,
    neighborhood_kicks: std::collections::VecDeque<[u8; 24]>,
    /// The ID and token the client keeps while playing the shared account;
    /// hd-mobile mode only.
    client_identity: Option<(u64, String)>,
    /// Version reported by this client's login tag, when available.
    patcher_version: Option<(u32, u32, u32)>,
    /// Whether this client takes a kind-9 notice during a game without losing
    /// its saved login. Set at login, see [`login_notice_kind`].
    in_game_notices: bool,
    /// The out-of-sync notice was already sent on this connection.
    desync_notified: bool,
    /// Resolves when another game signs in; hd-mobile mode only.
    displaced: Option<tokio::sync::oneshot::Receiver<()>>,
}

impl<'a> Session<'a> {
    pub fn new(config: &'a Config) -> Self {
        Self {
            config,
            state: State::AwaitHello,
            account: None,
            replay: None,
            away_replay: None,
            greg_replay: None,
            player_visit: None,
            own_world_replaced: false,
            lake_checksum: None,
            lake_replay: None,
            town_replay: None,
            pending_purchases: Vec::new(),
            pending_help: Vec::new(),
            mode: None,
            social: None,
            follower_cursor: None,
            pending_donation: None,
            deferred_donation: None,
            delivered_neighborhood: None,
            neighborhood_kicks: Default::default(),
            client_identity: None,
            patcher_version: None,
            in_game_notices: false,
            desync_notified: false,
            displaced: None,
        }
    }

    /// : mode entry is a notification. Only a new home packet warrants
    /// rebuilding object IDs; visiting and returning preserve the own world.
    fn enter_mode(
        current: &mut Option<u8>,
        replay: &mut Option<Replay>,
        away: &mut Option<Replay>,
        mode: u8,
    ) {
        let previous = current.replace(mode);
        if mode == 1 {
            if replay.is_none() {
                *replay = away.take();
            }
            if let Some(replay) = replay { replay.away_mode = 1; }
        } else if replay.is_some() {
            *away = replay.take();
        }
        tracing::debug!(
            ?previous,
            mode,
            replay_active = replay.is_some(),
            area = match mode {
                1 => "own farm",
                2 => "other farm",
                3 => "Greg's farm",
                4 => "own fishing",
                5 => "other fishing",
                6 => "own town",
                7 => "other town",
                8 => "Greg's town",
                _ => "unknown",
            },
            "client entered mode"
        );
    }

    /// Waits for something other than client input or a deferred message.
    pub(crate) async fn next_push(&mut self) -> Push {
        let (displaced, social) = (&mut self.displaced, &mut self.social);
        tokio::select! {
            biased;
            _ = async { displaced.as_mut().unwrap().await }, if displaced.is_some() => Push::Displaced,
            out = async { social.as_mut().unwrap().receiver.recv().await }, if social.is_some() => {
                Push::Social(out)
            }
            else => std::future::pending().await,
        }
    }

    /// Per-type count of client messages received after login.
    pub fn seen_counts(&self) -> Option<std::collections::BTreeMap<u16, u32>> {
        match &self.state {
            State::Established { seen, .. } => Some(seen.iter().map(|(k, v)| (*k, *v)).collect()),
            _ => None,
        }
    }

    /// Number of server frames sent after login, and how many 10099
    /// decrypt-failure reports the client sent.
    pub fn post_login_counts(&self) -> Option<(u32, u32)> {
        match self.state {
            State::Established { sent, acked, .. } => Some((sent, acked)),
            _ => None,
        }
    }

    pub fn handle(&mut self, frame: &Frame) -> Result<Step> {
        let mut step = self.handle_inner(frame)?;
        if !step.close {
            self.sync_social(frame, &mut step)?;
        }
        Ok(step)
    }

    fn handle_inner(&mut self, frame: &Frame) -> Result<Step> {
        let mut step = Step::default();
        match &self.state {
            State::AwaitHello => self.hello(frame, &mut step)?,
            State::AwaitLogin { challenge, fingerprint } => {
                ensure!(
                    frame.msg_type == ids::LOGIN,
                    "expected Login, got {}",
                    catalogue::label(frame.msg_type)
                );
                let challenge = *challenge;
                let needs_update = self.config.after_login.is_none()
                    && self.config.updates.as_ref().is_some_and(|update| update.master != *fingerprint);
                self.login(frame, challenge, needs_update, &mut step)?;
            }
            State::UpdateSent => bail!("expected reconnect after content update"),
            State::LoginRejected => bail!("message after rejected login"),
            State::Established { .. } => self.established(frame, &mut step)?,
        }
        Ok(step)
    }

    /// The account store and the signed-in account's ID.
    fn signed_in(&self) -> Option<(&'a std::sync::Arc<Store>, u64)> {
        self.config
            .accounts
            .as_ref()
            .zip(self.account.as_ref().map(|account| account.id))
    }

    /// The ID the client knows its own account by. Differs from the stored
    /// account's ID only in hd-mobile mode.
    fn client_account_id(&self, account_id: u64) -> u64 {
        self.client_identity.as_ref().map_or(account_id, |(id, _)| *id)
    }

    /// Seals a message into the step and counts it as sent.
    fn reply(&mut self, step: &mut Step, out: &Outgoing) -> Result<()> {
        self.reply_uncounted(step, out)?;
        self.count_sent();
        Ok(())
    }

    /// Like [`Self::reply`], without counting it in [`Self::post_login_counts`].
    fn reply_uncounted(&mut self, step: &mut Step, out: &Outgoing) -> Result<()> {
        let out = self.versioned_notice(out);
        let State::Established { tx, .. } = &mut self.state else {
            bail!("encrypted reply before login");
        };
        if out.msg_type == FISHING_DATA {
            // A hand-made body may not decode; its turns are then not checked.
            self.lake_checksum = OwnHomeData::from_bytes(&out.body)
                .inspect_err(|error| tracing::warn!(%error, "fishing area does not decode; its turn checksums are not checked"))
                .ok()
                .map(|message| crate::replay::LakeChecksum::new(&message));
        }
        let (record, reply) = seal(tx, &out);
        step.records.push(record);
        step.replies.push(reply);
        Ok(())
    }

    fn count_sent(&mut self) {
        if let State::Established { sent, .. } = &mut self.state {
            *sent += 1;
        }
    }
}
