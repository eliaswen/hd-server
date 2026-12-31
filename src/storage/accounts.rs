//! Account operations shared by all storage backends.
use super::{Backend, Balance, PlayerProgress, model::{Counter, Farm, TurnRecord, inventory_item}};
use crate::{game::home::HomeData, protocol::messages::EndClientTurn};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use tokio::sync::oneshot;

/// The account every client uses in hd-mobile mode.
const HD_MOBILE_ACCOUNT_ID: u64 = 1;

/// Login presented an account ID and token that the store does not accept.
#[derive(Debug)]
pub struct BadCredentials;

impl std::fmt::Display for BadCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("account ID and token do not match a stored account")
    }
}

impl std::error::Error for BadCredentials {}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub id: u64,
    pub pass_token: String,
    pub created_at: String,
}

fn new_pass_token() -> Result<String> {
    Ok(crate::net::connection::hex(&crate::protocol::crypto::random::<32>()?))
}

pub struct Store {
    initial: Farm,
    // Hold the lock across read/modify/write operations, including replay and login.
    backend: Mutex<Box<dyn Backend>>,
    pub(super) neighborhood_hub: Mutex<super::neighborhoods::Hub>,
    pub(super) reservations: Mutex<super::market::Reservations>,
    recover_accounts: AtomicBool,
    hd_mobile: AtomicBool,
    hd_mobile_farm: AtomicU64,
    /// Dropped, waking the game that holds the receiver, when another signs in.
    hd_mobile_session: Mutex<Option<oneshot::Sender<()>>>,
    /// Why each kicked account was disconnected, until its next login shows it.
    kick_notices: Mutex<HashMap<u64, (&'static str, Option<u32>)>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TurnScope {
    Farm,
    Greg,
    Fishing,
    LogOnly,
}

impl Store {
    pub(super) fn new(backend: impl Backend + 'static, initial: HomeData) -> Result<Self> {
        let mut backend: Box<dyn Backend> = Box::new(backend);
        initial.validate()?;
        backend.load_neighborhoods()?;
        for account in backend.accounts()? {
            let home = backend.load_home(account.id)?;
            if home.replay_state[crate::replay::gifts::OUTBOX].as_array().is_some_and(|pending| !pending.is_empty()) {
                super::gifts::flush_gifts(&mut *backend, account.id)?;
            }
        }
        Ok(Self {
            initial: Farm::from_home(initial)?,
            backend: Mutex::new(backend),
            neighborhood_hub: Mutex::new(Default::default()),
            reservations: Mutex::new(Default::default()),
            recover_accounts: AtomicBool::new(false),
            hd_mobile: AtomicBool::new(false),
            hd_mobile_farm: AtomicU64::new(HD_MOBILE_ACCOUNT_ID),
            hd_mobile_session: Mutex::new(None),
            kick_notices: Mutex::new(HashMap::new()),
        })
    }

    pub(super) fn lock(&self) -> Result<MutexGuard<'_, Box<dyn Backend>>> {
        self.backend
            .lock()
            .map_err(|_| anyhow::anyhow!("account store lock poisoned"))
    }

    /// Let Login create an account for an unknown ID and token, to restore
    /// identities after server data is lost. Off by default. A wrong token for
    /// a stored account is rejected either way.
    pub fn set_account_recovery(&self, enabled: bool) {
        self.recover_accounts.store(enabled, Ordering::Relaxed);
    }

    /// Sign every client in to one shared account without checking the ID or
    /// token it presents. Off by default.
    pub fn set_hd_mobile(&self, enabled: bool) {
        self.hd_mobile.store(enabled, Ordering::Relaxed);
    }

    pub(crate) fn set_hd_mobile_farm(&self, id: u64) -> Result<()> {
        ensure!(id > 0 && id <= i64::MAX as u64, "mobile farm ID must be between 1 and i64::MAX");
        self.hd_mobile_farm.store(id, Ordering::Relaxed);
        Ok(())
    }

    /// Make the caller the only signed-in game in hd-mobile mode, displacing the
    /// previous one. The receiver resolves when another game signs in.
    pub(crate) fn claim_hd_mobile_session(&self) -> Option<oneshot::Receiver<()>> {
        if !self.hd_mobile.load(Ordering::Relaxed) {
            return None;
        }
        let (sender, receiver) = oneshot::channel();
        *self.hd_mobile_session.lock().unwrap() = Some(sender);
        Some(receiver)
    }

    /// Keep the reason for a kick until the account's next login. It is not
    /// stored, so a restart drops it.
    pub(crate) fn set_kick_notice(&self, account_id: u64, text: &'static str, kind: Option<u32>) {
        self.kick_notices.lock().unwrap().insert(account_id, (text, kind));
    }

    /// Take the reason for the account's last kick, if it was not shown yet.
    pub(crate) fn take_kick_notice(&self, account_id: u64) -> Option<(&'static str, Option<u32>)> {
        self.kick_notices.lock().unwrap().remove(&account_id)
    }

    /// The ID and token a client presented, to be sent back to it in hd-mobile
    /// mode. `None` when the mode is off or the client has no ID yet.
    pub(crate) fn hd_mobile_identity(&self, body: &[u8]) -> Option<(u64, String)> {
        if !self.hd_mobile.load(Ordering::Relaxed) {
            return None;
        }
        let mut reader = crate::protocol::stream::Reader::new(body);
        let id = reader.long().ok().filter(|id| *id != 0)?;
        Some((id, reader.string().ok()?.unwrap_or_default()))
    }

    /// Read-only preflight of session overrides against every stored home.
    pub fn validate_progress(&self, progress: crate::game::progression::Overrides) -> Result<()> {
        let backend = self.lock()?;
        for Account { id, .. } in backend.accounts()? {
            let home = backend.load_home(id)?;
            progress
                .apply(home.message())
                .with_context(|| format!("XP/level overrides for account {id}"))?;
        }
        Ok(())
    }

    /// Parse only the established Login prefix. The remaining application body
    /// is unrelated to credentials and must never be searched for tokens.
    pub fn login(&self, body: &[u8]) -> Result<Account> {
        if self.hd_mobile.load(Ordering::Relaxed) {
            return self.hd_mobile_login();
        }
        let mut reader = crate::protocol::stream::Reader::new(body);
        let high = reader.int().context("Login ID high")?;
        let low = reader.int().context("Login ID low")?;
        let id = (u64::from(high) << 32) | u64::from(low);
        let token = reader.string().context("Login token")?.unwrap_or_default();
        ensure!(
            token.len() <= 4096,
            "Login token exceeds local credential limit"
        );
        if id == 0 {
            ensure!(token.is_empty(), "Login token without an account ID");
        } else {
            ensure!(!token.is_empty(), "nonzero Login ID requires a token");
        }
        let mut backend = self.lock()?;
        if id != 0 {
            match backend.account(id)? {
                Some(account) if account.pass_token == token => {
                    tracing::debug!(
                        account_id = id,
                        "matched Login ID and token; reusing stored account"
                    );
                    return Ok(account);
                }
                Some(_) => return Err(BadCredentials.into()),
                None if !self.recover_accounts.load(Ordering::Relaxed) => {
                    return Err(BadCredentials.into());
                }
                None => tracing::info!(account_id = id, "recovering unknown account"),
            }
        }
        let account = Account {
            id: if id == 0 { backend.next_account_id()? } else { id },
            pass_token: if id == 0 {
                new_pass_token()?
            } else {
                token
            },
            created_at: chrono::Utc::now().to_rfc3339(),
        };
        backend.save_account(&account, &self.initial)?;
        Ok(account)
    }

    /// The shared account, created on first use. An existing account 1 keeps
    /// its farm and token.
    fn hd_mobile_login(&self) -> Result<Account> {
        let mut backend = self.lock()?;
        let id = self.hd_mobile_farm.load(Ordering::Relaxed);
        if let Some(account) = backend.account(id)? {
            return Ok(account);
        }
        let account = Account {
            id,
            pass_token: new_pass_token()?,
            created_at: chrono::Utc::now().to_rfc3339(),
        };
        backend.save_account(&account, &self.initial)?;
        Ok(account)
    }

    fn mobile_summary(backend: &dyn Backend, account: &Account) -> Result<crate::server::FarmSummary> {
        let (name, _) = backend.player_identity(account.id)?;
        let progress = backend.progress(account.id)?;
        Ok(crate::server::FarmSummary {
            id: account.id, name, level: progress.level, coins: progress.coins,
            diamonds: progress.diamonds, created_at: account.created_at.clone(),
        })
    }

    pub(crate) fn mobile_summaries(&self) -> Result<Vec<crate::server::FarmSummary>> {
        let backend = self.lock()?;
        backend.accounts()?.iter().map(|account| Self::mobile_summary(&**backend, account)).collect()
    }

    pub(crate) fn mobile_create(&self) -> Result<crate::server::FarmSummary> {
        let mut backend = self.lock()?;
        let id = backend.next_account_id()?;
        ensure!(id > 0 && id <= i64::MAX as u64, "mobile farm IDs exhausted");
        let account = Account { id, pass_token: new_pass_token()?, created_at: chrono::Utc::now().to_rfc3339() };
        backend.save_account(&account, &self.initial)?;
        Self::mobile_summary(&**backend, &account)
    }

    pub(crate) fn mobile_duplicate(&self, source: u64) -> Result<crate::server::FarmSummary> {
        let mut backend = self.lock()?;
        ensure!(backend.account(source)?.is_some(), "account {source} not found");
        let mut farm = backend.load_farm(source)?;
        // A queued delivery belongs to the original account, not its copy.
        if let Some(state) = farm.replay.extensions.as_object_mut() {
            state.remove(crate::replay::gifts::OUTBOX);
        }
        let id = backend.next_account_id()?;
        ensure!(id > 0 && id <= i64::MAX as u64, "mobile farm IDs exhausted");
        let account = Account { id, pass_token: new_pass_token()?, created_at: chrono::Utc::now().to_rfc3339() };
        backend.save_account(&account, &farm)?;
        Self::mobile_summary(&**backend, &account)
    }

    pub fn list(&self) -> Result<Value> {
        Ok(Value::Array(
            self.lock()?
                .accounts()?
                .into_iter()
                .map(|a| json!({"id":a.id,"created_at":a.created_at}))
                .collect(),
        ))
    }

    /// The number of accounts, and the creation time and level of each of
    /// `ids` that exists. Unlocks in between, so that players are not held up.
    pub(crate) fn user_details(&self, ids: &[u64]) -> Result<(usize, Vec<(u64, String, u32)>)> {
        let count = self.lock()?.accounts()?.len();
        let mut details = Vec::new();
        for &id in ids {
            let backend = self.lock()?;
            if let Some(account) = backend.account(id)? {
                details.push((id, account.created_at, backend.player_identity(id)?.1));
            }
        }
        Ok((count, details))
    }

    pub fn contains(&self, id: u64) -> Result<bool> {
        Ok(self.lock()?.account(id)?.is_some())
    }

    pub fn home(&self, id: u64) -> Result<HomeData> {
        let backend = self.lock()?;
        ensure!(backend.account(id)?.is_some(), "account {id} not found");
        backend.load_home(id)
    }

    pub(crate) fn own_home_for_delivery(&self, id: u64) -> Result<HomeData> {
        self.materialize_donations(id)?;
        self.home_for_delivery(id)
    }

    /// Only the owner commits the initial layout. A visitor can see a newly
    /// repaired station without changing the target account's save.
    pub(crate) fn town_for_delivery(&self, id: u64, own: bool) -> Result<Option<HomeData>> {
        let mut backend = self.lock()?;
        if backend.account(id)?.is_none() { return Ok(None); }
        let mut home = backend.load_home(id)?;
        let claimed = home.c["Objects"].as_array().into_iter().flatten().any(|o| o["ID"] == 13000001);
        if !claimed || home.avatar_stats.get(&1900002).copied().unwrap_or_default() < 34 {
            return Ok(None);
        }
        let now = crate::replay::now_ms();
        let previous = home.clone();
        if own { crate::replay::market::catch_up_reserved(&mut home, now, &self.reserved_stands(id)); }
        let mut home = crate::replay::elapsed_home(home, now);
        crate::replay::town::prepare(&mut home)?;
        crate::replay::town::catch_up(&mut home, now)?;
        if own && home != previous {
            home.validate()?;
            backend.save_home(id, &home)?;
        }
        Ok(Some(home))
    }

    /// Initialize and age the lake under the same lock used to commit turns.
    pub(crate) fn lake_for_delivery(&self, id: u64) -> Result<Option<HomeData>> {
        let mut backend = self.lock()?;
        ensure!(backend.account(id)?.is_some(), "account {id} not found");
        let mut home = backend.load_home(id)?;
        if !crate::replay::lake::boat_claimed(&home) {
            return Ok(None);
        }
        let now = crate::replay::now_ms();
        let previous = home.clone();
        crate::replay::market::catch_up_reserved(&mut home, now, &self.reserved_stands(id));
        let mut home = crate::replay::elapsed_home(home, now);
        crate::replay::lake::prepare(&mut home, now)?;
        if home != previous {
            home.validate()?;
            backend.save_home(id, &home)?;
        }
        Ok(Some(home))
    }

    /// Persist roadside catch-up before advertising sold stands to a client.
    /// Persist generated boats and expiry rewards together before delivery.
    pub(crate) fn home_for_delivery(&self, id: u64) -> Result<HomeData> {
        let mut backend = self.lock()?;
        ensure!(backend.account(id)?.is_some(), "account {id} not found");
        let mut home = backend.load_home(id)?;
        let previous = home.clone();
        let now = crate::replay::now_ms();
        crate::replay::market::catch_up_reserved(&mut home, now, &self.reserved_stands(id));
        if home != previous {
            home.validate()?;
            backend.save_home(id, &home)?;
        }
        let mut prepared = crate::replay::orders::prepare(crate::replay::elapsed_home(home, now))?;
        // The message carries refreshed stats, and turns are only replayed when
        // they equal the ones prepared here.
        crate::replay::achievements::refresh(&mut prepared);
        let has_order = |h: &HomeData| h.c["Objects"].as_array().into_iter().flatten()
            .any(|o| o["ID"] == 5800000 && o["boat_order"].is_object());
        if has_order(&prepared) && (!has_order(&previous) || prepared.avatar_stats != previous.avatar_stats) {
            prepared.timer_saved_at_ms.get_or_insert(now);
            let boats = crate::replay::derby::boat_count(&prepared)
                .saturating_sub(crate::replay::derby::boat_count(&previous));
            let derby = if boats > 0 {
                let original = backend.load_neighborhoods()?;
                if original.membership(id).is_some() {
                    let mut next = original.clone();
                    let update = self.derby_turn(&**backend, &mut next, id, &mut prepared,
                        vec![crate::game::derby::Event::Progress { kind: 4, item: None, count: boats }],
                        Vec::new(), now / 1000)?;
                    Some((original, next, update))
                } else { None }
            } else { None };
            prepared.validate()?;
            if let Some((original, next, update)) = derby {
                backend.save_farm_and_social(id, &Farm::from_home(prepared.clone())?, (&original, &next))?;
                self.deliver_derby(&next, update, now / 1000);
            } else {
                backend.save_home(id, &prepared)?;
            }
        }
        Ok(prepared)
    }

    pub(crate) fn newspaper(&self, requester: u64, capacity: usize) -> Result<crate::protocol::messages::Newspaper> {
        use crate::protocol::messages::{Newspaper, NewspaperListing};

        let backend = self.lock()?;
        let now = crate::replay::now_ms();
        let mut listings = Vec::new();
        for account in backend.accounts()? {
            if account.id == requester {
                continue;
            }
            let mut home = backend.load_home(account.id)?;
            let reserved = self.reserved_stands(account.id);
            crate::replay::market::catch_up_reserved(&mut home, now, &reserved);
            let level = home.avatar_stats.get(&1900002).copied().unwrap_or(1);
            for (index, stand) in home.roadside_stands.into_iter().enumerate() {
                if !reserved.contains(&index) && stand.advertised && stand.item != 0 && stand.buyer.is_none() {
                    listings.push(NewspaperListing {
                        level, seller: account.id, price: stand.price,
                        quantity: stand.quantity, item: stand.item,
                    });
                    if listings.len() == capacity {
                        return Ok(Newspaper(listings));
                    }
                }
            }
        }
        Ok(Newspaper(listings))
    }

    /// Serialize sale requests with turn replay and account writes. An already
    /// sold stand is a no-op, even across reconnects or concurrent requests.
    pub(crate) fn greg_purchase(&self, id: u64, request: &crate::protocol::messages::GregPurchaseRequest) -> Result<bool> {
        ensure!(id != crate::replay::market::GREG_ID, "Greg cannot buy his own stand");
        let mut backend = self.lock()?;
        ensure!(backend.account(id)?.is_some(), "account {id} not found");
        let mut home = backend.load_home(id)?;
        if self.reserved_stands(id).contains(&(request.stand as usize)) {
            return Ok(false);
        }
        let sold = crate::replay::market::purchase(&mut home, request)?;
        if sold {
            home.validate()?;
            backend.save_home(id, &home)?;
        }
        Ok(sold)
    }

    /// Atomically persist the visit seed/mask before constructing message 28383.
    pub fn greg_visit_home(&self, id: u64, now_ms: u64) -> Result<HomeData> {
        let mut backend = self.lock()?;
        ensure!(backend.account(id)?.is_some(), "account {id} not found");
        let mut home = backend.load_home(id)?;
        let previous = home.clone();
        crate::replay::market::catch_up(&mut home, now_ms);
        crate::replay::greg_shop::refresh_day(&mut home, now_ms)?;
        if home != previous {
            home.validate()?;
            backend.save_home(id, &home)?;
        }
        Ok(home)
    }

    pub(crate) fn editable_home(&self, id: u64) -> Result<Value> {
        let backend = self.lock()?;
        ensure!(backend.account(id)?.is_some(), "account {id} not found");
        super::migration::editable_home(&backend.load_farm(id)?)
    }

    pub fn replace_home(&self, id: u64, home: HomeData) -> Result<()> {
        home.validate()?;
        let mut backend = self.lock()?;
        ensure!(backend.account(id)?.is_some(), "account {id} not found");
        backend.save_home(id, &home)
    }

    pub fn rename_home(&self, id: u64, name: String) -> Result<()> {
        let mut backend = self.lock()?;
        ensure!(backend.account(id)?.is_some(), "account {id} not found");
        backend.rename_farm(id, name)
    }

    /// The names of the saved layouts in a context mode (see `LayoutNames`).
    pub fn layout_names(&self, id: u64, mode: u32) -> Result<Vec<String>> {
        let home = self.home(id)?;
        Ok(serde_json::from_value(home.replay_state[crate::replay::LAYOUT_NAMES][mode.to_string()].clone())
            .unwrap_or_else(|_| vec![String::new(); crate::protocol::messages::LAYOUT_SLOTS]))
    }

    pub fn rename_layouts(&self, id: u64, mode: u32, names: &[String]) -> Result<()> {
        let mut backend = self.lock()?;
        ensure!(backend.account(id)?.is_some(), "account {id} not found");
        let mut home = backend.load_home(id)?;
        let saved = &mut home.replay_state[crate::replay::LAYOUT_NAMES];
        if !saved.is_object() { *saved = serde_json::json!({}); }
        saved[mode.to_string()] = serde_json::json!(names);
        backend.save_home(id, &home)
    }

    pub fn progress(&self, id: u64) -> Result<PlayerProgress> {
        let backend = self.lock()?;
        ensure!(backend.account(id)?.is_some(), "account {id} not found");
        backend.progress(id)
    }

    pub fn inventory_quantity(&self, id: u64, item: u32) -> Result<u32> {
        ensure!(inventory_item(item), "data ID {item} is not a farm inventory item");
        let backend = self.lock()?;
        ensure!(backend.account(id)?.is_some(), "account {id} not found");
        backend.inventory_quantity(id, item)
    }

    /// Adjust a saved quantity. Gameplay callers apply capacity and purchase
    /// rules before requesting an adjustment.
    pub fn adjust_inventory(&self, id: u64, item: u32, delta: i64) -> Result<u32> {
        ensure!(inventory_item(item), "data ID {item} is not a farm inventory item");
        self.adjust_counters(id, &[(Counter::Inventory(item), delta)]).map(|total| total[0])
    }

    pub fn adjust_balance(&self, id: u64, balance: Balance, delta: i64) -> Result<u32> {
        self.adjust_counters(id, &[(Counter::Balance(balance), delta)]).map(|total| total[0])
    }

    fn adjust_counters(&self, id: u64, changes: &[(Counter, i64)]) -> Result<Vec<u32>> {
        let mut backend = self.lock()?;
        ensure!(backend.account(id)?.is_some(), "account {id} not found");
        backend.adjust_counters(id, changes)
    }

    /// Move the map object at its saved ordinal, preserving its other state.
    /// Gameplay still decides whether a placement is legal.
    pub fn move_object(&self, id: u64, position: usize, x: i32, y: i32) -> Result<()> {
        let mut backend = self.lock()?;
        ensure!(backend.account(id)?.is_some(), "account {id} not found");
        backend.move_object(id, position, x, y)
    }

    /// Explicitly requested development action, always scoped to the session owner.
    pub fn development_action(
        &self,
        id: u64,
        action: crate::game::dev_friends::Action,
    ) -> Result<()> {
        self.development_action_at(id, action, crate::replay::now_ms())
    }
    fn development_action_at(
        &self,
        id: u64,
        action: crate::game::dev_friends::Action,
        now_ms: u64,
    ) -> Result<()> {
        let mut backend = self.lock()?;
        ensure!(backend.account(id)?.is_some(), "account {id} not found");
        match action {
            crate::game::dev_friends::Action::Reset => {
                if !backend.reset_home(id, &self.initial, now_ms)? {
                    return Ok(());
                }
            }
            crate::game::dev_friends::Action::Resources => {
                backend.adjust_counters(id, &[
                    (Counter::Balance(Balance::Coins), 10_000),
                    (Counter::Balance(Balance::Diamonds), 10_000),
                ])?;
            }
            crate::game::dev_friends::Action::SkipTimers => {
                let mut home = backend.load_home(id)?;
                crate::replay::finish_timers(&mut home);
                home.validate()?;
                backend.save_home(id, &home)?;
            }
            crate::game::dev_friends::Action::SkipTutorial => {
                let mut home = backend.load_home(id)?;
                home.tutorial_words =
                    crate::game::progression::tutorial_words(&(0..174).collect::<Vec<_>>())?;
                crate::game::starter::complete_tutorial_farm(&mut home.c, home.tutorial_words);
                home.validate()?;
                backend.save_home(id, &home)?;
            }
        }
        tracing::info!(
            account_id = id,
            ?action,
            "applied development friend action to signed-in account"
        );
        Ok(())
    }
    #[cfg(test)]
    pub fn capture_turn(&self, id: u64, body: &[u8]) -> Result<bool> {
        self.capture_turn_with_replay(id, body, None)
    }
    /// The capture functions return whether the server's turn checksum differs
    /// from the client's. Turns that are not checked report no difference.
    pub fn capture_turn_with_replay(
        &self,
        id: u64,
        body: &[u8],
        replay: Option<&mut crate::replay::Replay>,
    ) -> Result<bool> {
        self.capture_turn_impl(id, body, replay, TurnScope::Farm)
    }
    pub fn capture_turn_log_only(&self, id: u64, body: &[u8]) -> Result<bool> {
        self.capture_turn_impl(id, body, None, TurnScope::LogOnly)
    }
    pub fn capture_greg_turn(
        &self, id: u64, body: &[u8], replay: Option<&mut crate::replay::Replay>,
    ) -> Result<bool> {
        self.capture_turn_impl(id, body, replay, TurnScope::Greg)
    }
    pub(crate) fn capture_market_turn(&self, id: u64, body: &[u8], replay: Option<&mut crate::replay::Replay>) -> Result<bool> {
        self.capture_turn_impl(id, body, replay, TurnScope::Fishing)
    }
    fn capture_turn_impl(
        &self,
        id: u64,
        body: &[u8],
        mut replay: Option<&mut crate::replay::Replay>,
        scope: TurnScope,
    ) -> Result<bool> {
        // Tutorial completion belongs to the player even when the map is not
        // their farm. Request-board receipts and help updates remain farm-only.
        let persist_tutorials = scope != TurnScope::LogOnly;
        let market_only = scope == TurnScope::Fishing;
        let mut backend = self.lock()?;
        ensure!(backend.account(id)?.is_some(), "account {id} not found");
        let turn = EndClientTurn::parse(body);
        let completed = if persist_tutorials {
            EndClientTurn::completed_tutorial_rows(body)
        } else {
            Vec::new()
        };
        let mut replay_notes = Vec::new();
        let mut duplicate = false;
        let mut server_checksum = None;
        let mut lake_mismatch = false;
        let mut rng_recovery = Value::Null;
        let mut saved_farm = None;
        let mut has_pending_gifts = false;
        let mut help_changes = None;
        let mut candidate = None;
        let mut social_change = None;
        let mut board_change = None;
        let mut derby_update = None;
        let now = crate::replay::now_ms() / 1000;
        let receipt_echo = scope == TurnScope::Farm && turn.as_ref().is_some_and(|turn| {
            turn.decoded.iter().any(|command| command.command_type() == 198)
        });
        if receipt_echo || !completed.is_empty() || (replay.is_some() && turn.is_some()) {
            let mut home = backend.load_home(id)?;
            let previous = home.clone();
            if receipt_echo && let Some(turn) = &turn {
                let receipts = &turn.decoded;
                crate::replay::request_board::settle_receipts(&mut home, |receipt| receipts.iter().any(|command| {
                    matches!(command, crate::protocol::messages::TurnCommand::Schema { command_type: 198, raw, .. }
                        if crate::game::commands::same_command(&receipt.command, raw))
                }))?;
            }
            candidate = replay.as_deref().cloned();
            let lake_replay = candidate.as_ref().is_some_and(crate::replay::Replay::is_lake);
            let area_replay = lake_replay || candidate.as_ref().is_some_and(crate::replay::Replay::is_town);
            if let Some((state, turn)) = candidate.as_mut().zip(turn.as_ref()) {
                if turn.decoded.iter().any(|c| matches!(c.command_type(), 91 | 199 | 259)) {
                    state.in_neighborhood = super::neighborhoods::avatar(&backend.load_neighborhoods()?, id).is_some();
                }
                state.reserved_stands = self.reserved_stands(id);
                replay_notes = if market_only {
                    state.apply_market_turn(&mut home, turn, body)
                } else {
                    state.apply(&mut home, turn, body)
                };
                duplicate = replay_notes.iter().any(|note| note.kind == crate::replay::NoteKind::Duplicate);
            }
            for row in completed {
                tracing::debug!(
                    account_id = id,
                    tutorial_row = row,
                    data_id = 3600000 + row,
                    "persisting completed tutorial bit; active tutorial step is not stored"
                );
                home.tutorial_words[(row >> 5) as usize] |= 1 << (row & 31);
            }
            if let Some(state) = candidate.as_mut()
                && (!market_only || area_replay) && !duplicate
                && (!state.board_posts.is_empty() || home.avatar_stats.get(&1900002).copied().unwrap_or(1) >= 18)
            {
                let previous = backend.load_neighborhoods()?;
                let mut next = previous.clone();
                if !state.board_posts.is_empty() {
                    board_change = Some(super::request_board::post(&mut next, id, std::mem::take(&mut state.board_posts))?);
                }
                if next.membership(id).is_some() {
                    derby_update = Some(self.derby_turn(
                        &**backend, &mut next, id, &mut home, std::mem::take(&mut state.derby_events),
                        std::mem::take(&mut state.derby_claims), now,
                    )?);
                }
                if next != previous {
                    social_change = Some((previous, next));
                }
            }
            home.validate()?;
            if lake_replay && !duplicate
                && let Some((state, turn)) = candidate.as_mut().zip(turn.as_ref())
            {
                match state.check_lake_checksum(&home, turn) {
                    Ok(Some(draws)) => {
                        server_checksum = Some(turn.b);
                        rng_recovery = json!({"status":"matched","draws":draws,"mode":4});
                    }
                    Ok(None) => {
                        lake_mismatch = true;
                        rng_recovery = json!({"status":"unsolved","mode":4});
                        tracing::warn!(account_id=id, turn_tick=turn.a, client_checksum=turn.b,
                            "no reachable state explains the fishing area checksum");
                    }
                    Err(error) => tracing::warn!(account_id=id, %error, "could not check the fishing area checksum"),
                }
            }
            if !market_only && !duplicate {
                if let Some((state, turn)) = candidate.as_mut().zip(turn.as_ref()) {
                    use crate::replay::ChecksumCheck;
                    let check = state.check_checksum(&home, turn.a, turn.b);
                    state.settle_drops(&mut home, matches!(check, Ok(Some(ChecksumCheck::Matched { .. }))))?;
                    match check {
                        Ok(Some(ChecksumCheck::Matched { checksum, state, draws, total_draws, synchronized, startup })) => {
                            server_checksum = Some(checksum);
                            rng_recovery = json!({"status":"matched","state":state,"draws":draws,"total_draws":total_draws,"synchronized":synchronized});
                            if let Some(board_draws) = startup {
                                rng_recovery["startup"] = json!({"board_draws":board_draws});
                                tracing::info!(account_id=id, turn_tick=turn.a, board_draws,
                                    "selected world RNG startup schedule");
                            }
                            tracing::debug!(account_id=id, turn_tick=turn.a, rng_state=state, draws, total_draws, synchronized,
                                "predicted world RNG checksum matches client");
                        }
                        Ok(Some(ChecksumCheck::Recovered { checksum, estimate, predicted, state, draws, total_draws })) => {
                            server_checksum = Some(estimate);
                            rng_recovery = json!({"status":"recovered","predicted_state":predicted,"state":state,
                                "checksum":checksum,"draws":draws,"total_draws":total_draws,"synchronized":false});
                            tracing::warn!(account_id=id, turn_tick=turn.a, client_checksum=turn.b, server_checksum=estimate,
                                predicted_rng_state=predicted, recovered_rng_state=state, draws, total_draws,
                                "turn checksum mismatch; recovered client RNG state for future turns; replay continues");
                        }
                        Ok(Some(ChecksumCheck::Unsolved { estimate, predicted, reason })) => {
                            server_checksum = Some(estimate);
                            rng_recovery = json!({"status":"unsolved","predicted_state":predicted,"reason":reason,"synchronized":false});
                            tracing::warn!(account_id=id, turn_tick=turn.a, client_checksum=turn.b, server_checksum=estimate,
                                predicted_rng_state=predicted, reason,
                                "turn checksum could not be resolved under the visitor-free model; prediction and replay continue");
                        }
                        Ok(None) => {}
                        Err(error) => tracing::warn!(account_id=id, turn_tick=turn.a, %error,
                            "could not calculate turn checksum; replay continues"),
                    }
                }
            }
            has_pending_gifts = home.replay_state[crate::replay::gifts::OUTBOX]
                .as_array().is_some_and(|pending| !pending.is_empty());
            if home != previous || social_change.is_some() {
                if scope == TurnScope::Farm {
                    help_changes = Some((previous, home.clone()));
                }
                saved_farm = Some(Farm::from_home(home)?);
            } else {
                tracing::debug!(account_id=id,turn_tick=?turn.as_ref().map(|t|t.a),"turn produced no saved-state change; home snapshot left untouched");
            }
        }
        if turn.is_none() {
            crate::telemetry::turn_failed(None, "undecodable", "the turn does not parse", body);
        }
        if !duplicate {
            for note in &replay_notes {
                crate::telemetry::turn_note(note, body);
            }
        }
        let note_kinds: Vec<_> = replay_notes.iter().map(|note| note.kind).collect();
        let replay_notes: Vec<_> = replay_notes.iter().map(ToString::to_string).collect();
        if !replay_notes.is_empty() && !duplicate {
            tracing::warn!(account_id=id,message_type=11292,turn_tick=?turn.as_ref().map(|t|t.a),
                checksum=?turn.as_ref().map(|t|t.b),command_count=?turn.as_ref().map(|t|t.n),
                decoded_commands=?turn.as_ref().map(|t|t.decoded.iter().map(|c|(c.command_type(),c.meaning())).collect::<Vec<_>>()),
                body=%crate::net::connection::hex(body),notes=?replay_notes,kinds=?note_kinds,
                "command replay has partial or rejected effects; known effects applied where possible; replay continues with later commands and turns");
        }
        tracing::debug!(account_id=id,turn_tick=?turn.as_ref().map(|t|t.a),replay_context=replay.is_some(),
            persist_tutorials,notes=?replay_notes,"recording client turn and replay outcome in account corpus");
        let row = json!({"time":chrono::Utc::now().to_rfc3339(),"a":turn.as_ref().map(|t|t.a),"b":turn.as_ref().map(|t|t.b),"server_checksum":server_checksum,"rng_recovery":&rng_recovery,"n":turn.as_ref().map(|t|t.n),"first_command_type":turn.as_ref().and_then(|t|t.first_command_type),"commands":turn.as_ref().map(|t|crate::net::connection::hex(&t.commands)),"decoded_commands":turn.as_ref().map(|t| &t.decoded),"raw_remainder":turn.as_ref().map(|t|crate::net::connection::hex(&t.raw_remainder)),"decoded_count":turn.as_ref().map(|t|t.decoded.len()),"body":crate::net::connection::hex(body),"parsed":turn.is_some(),"replay_notes":replay_notes,"replay_active":replay.is_some()});
        let social = social_change.as_ref().map(|(previous, next)| (previous, next));
        backend.commit_turn(id, saved_farm.as_ref(), &TurnRecord(row), social)?;
        if let Some((_, next)) = social_change {
            if let Some(group) = board_change {
                self.broadcast_board(&next, group);
            }
            if let Some(update) = derby_update {
                self.deliver_derby(&next, update, now);
            }
        }
        if has_pending_gifts && !market_only
            && let Err(error) = self.publish_gifts(&mut **backend, id)
        {
            tracing::warn!(id, %error, "could not move pending gifts to the recipient mailbox");
        }
        if let Some((before, after)) = help_changes {
            self.publish_help_changes(id, &before, &after);
        }
        if let Some((state, next)) = replay.as_mut().zip(candidate) {
            **state = next;
        }
        // `server_checksum` is the prediction made before any RNG recovery, so a
        // recovered turn still records a mismatch, including while helpers walk.
        let mismatch = lake_mismatch || server_checksum.zip(turn).is_some_and(|(server, turn)| server != turn.b);
        if mismatch {
            crate::telemetry::turn_failed(None, "checksum_mismatch", &rng_recovery, body);
        }
        Ok(mismatch)
    }

    pub fn turns(&self, id: u64) -> Result<Value> {
        let backend = self.lock()?;
        ensure!(backend.account(id)?.is_some(), "account {id} not found");
        Ok(Value::Array(backend.turns(id)?.into_iter().map(|row| row.0).collect()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::{open_file, test_store};
    use std::{
        collections::BTreeMap,
        fs::{self, OpenOptions},
        io::Write,
    };
    #[test]
    fn greg_refresh_and_mask_survive_store_reopen_until_next_utc_day() {
        use crate::replay::greg_shop::{LAST_VISIT_DAY, PURCHASED_BITS};
        let (store, dir) = test_store("greg-days");
        store.set_account_recovery(true);
        let mut credentials = crate::protocol::stream::Writer::new();
        credentials.long(39).string("retained-token");
        store.login(&credentials.into_bytes()).unwrap();
        let mut home = store.greg_visit_home(39, 123 * 86_400_000).unwrap();
        assert_eq!(store.home(39).unwrap(), home);
        home.avatar_stats.insert(PURCHASED_BITS, 5);
        store.replace_home(39, home.clone()).unwrap();
        drop(store);
        let store = open_file(dir.join("accounts.json"), HomeData::default()).unwrap();
        assert_eq!(store.greg_visit_home(39, 124 * 86_400_000 - 1).unwrap(), home);
        let refreshed = store.greg_visit_home(39, 124 * 86_400_000).unwrap();
        assert_eq!(refreshed.avatar_stats[&LAST_VISIT_DAY], 124);
        assert_eq!(refreshed.avatar_stats[&PURCHASED_BITS], 0);
        assert_eq!(store.home(39).unwrap(), refreshed);
        assert_eq!(refreshed.c, home.c);
        assert_eq!(refreshed.replay_state, home.replay_state);
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn development_reset_cooldown_survives_reconnect_and_store_reopen() {
        let (store, dir) = test_store("reset-cooldown");
        store.set_account_recovery(true);
        let mut w = crate::protocol::stream::Writer::new();
        w.long(39).string("retained-token");
        let credentials = w.into_bytes();
        store.login(&credentials).unwrap();
        store
            .development_action_at(39, crate::game::dev_friends::Action::Reset, 100_000)
            .unwrap();
        assert!(store.contains(39).unwrap());
        assert_eq!(store.home(39).unwrap(), HomeData::default());
        // A retry on the retained session is harmless.
        store
            .development_action_at(39, crate::game::dev_friends::Action::Reset, 100_001)
            .unwrap();
        store.login(&credentials).unwrap();
        let mut home = store.home(39).unwrap();
        home.avatar_stats.insert(1900000, 1234);
        store.replace_home(39, home.clone()).unwrap();
        drop(store);
        let store = open_file(dir.join("accounts.json"), HomeData::default()).unwrap();
        store
            .development_action_at(39, crate::game::dev_friends::Action::Reset, 129_999)
            .unwrap();
        assert_eq!(store.home(39).unwrap(), home);
        let done: BTreeMap<u64, u64> =
            serde_json::from_slice(&fs::read(dir.join(".hd-development-resets.json")).unwrap())
                .unwrap();
        assert_eq!(done[&39], 100_000); // Retries do not extend the cooldown.
        store
            .development_action_at(39, crate::game::dev_friends::Action::Reset, 130_000)
            .unwrap();
        assert!(store.contains(39).unwrap());
        assert_eq!(store.home(39).unwrap(), HomeData::default());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn login_prefix_adopts_identity_after_wipe_and_never_scans_suffix() {
        fn body(id: u64, token: &str) -> Vec<u8> {
            let mut w = crate::protocol::stream::Writer::new();
            w.long(id).string(token);
            w.into_bytes()
        }
        let (store, dir) = test_store("adopt-prefix");
        let first = store.login(&body(0, "")).unwrap();
        let mut unrelated = body(0, "");
        unrelated.extend(body(first.id, &first.pass_token));
        let second = store.login(&unrelated).unwrap();
        assert_ne!(first.id, second.id);
        let id = (3u64 << 32) | 38;
        let rejected = |store: &Store, body: &[u8]| {
            store.login(body).unwrap_err().is::<BadCredentials>()
        };
        // Unknown identities are refused unless recovery is enabled.
        assert!(rejected(&store, &body(id, "client-retained-token")));
        assert!(!store.contains(id).unwrap());
        store.set_account_recovery(true);
        let adopted = store.login(&body(id, "client-retained-token")).unwrap();
        assert_eq!(adopted.id, id);
        assert_eq!(adopted.pass_token, "client-retained-token");
        assert_eq!(
            store.login(&body(id, "client-retained-token")).unwrap(),
            adopted
        );
        let mut home = store.home(id).unwrap();
        home.avatar_stats.insert(1900000, 123);
        store.replace_home(id, home.clone()).unwrap();
        // A wrong token never takes over a stored account, even in recovery.
        for recovery in [true, false] {
            store.set_account_recovery(recovery);
            assert!(rejected(&store, &body(id, "replacement-token")));
            assert!(rejected(&store, &body(first.id, "client-retained-token")));
        }
        assert_eq!(
            store.login(&body(id, "client-retained-token")).unwrap(),
            adopted
        );
        assert_eq!(store.home(id).unwrap(), home);
        assert_eq!(store.login(&body(0, "")).unwrap().id, id + 1);
        let count = store.list().unwrap().as_array().unwrap().len();
        for malformed in [vec![], vec![0; 8], body(id, ""), body(0, "token")] {
            assert!(store.login(&malformed).is_err());
        }
        assert_eq!(store.list().unwrap().as_array().unwrap().len(), count);
        drop(store);
        let store = open_file(dir.join("accounts.json"), HomeData::default()).unwrap();
        assert_eq!(store.login(&body(id, "client-retained-token")).unwrap().id, id);
        assert_eq!(store.home(id).unwrap(), home);
        drop(store);
        fs::remove_dir_all(&dir).unwrap();
        // Simulate loss of every server-side account, keeping client identity.
        let store = open_file(
            dir.join("accounts.json"),
            crate::game::starter::new_home().unwrap(),
        )
        .unwrap();
        assert!(rejected(&store, &body(id, "client-retained-token")));
        store.set_account_recovery(true);
        assert_eq!(store.login(&body(id, "client-retained-token")).unwrap().id, id);
        assert!(store.home(id).unwrap().command_replay);
        assert_eq!(
            store.home(id).unwrap().c["Objects"]
                .as_array()
                .unwrap()
                .len(),
            518
        );
        assert_eq!(store.list().unwrap().as_array().unwrap().len(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn mobile_farm_copy_has_fresh_credentials_and_summary() {
        let (store, dir) = test_store("mobile-copy");
        store.set_hd_mobile(true);
        let source = store.login(&[0; 12]).unwrap();
        let mut home = store.home(source.id).unwrap();
        home.farm_name = Some("Orchard".into());
        home.avatar_stats.extend([(1900000, 123), (1900001, 45), (1900002, 8)]);
        store.replace_home(source.id, home.clone()).unwrap();
        let copy = store.mobile_duplicate(source.id).unwrap();
        assert_ne!(copy.id, source.id);
        assert_ne!(store.lock().unwrap().account(copy.id).unwrap().unwrap().pass_token, source.pass_token);
        assert_eq!((copy.name.as_deref(), copy.level, copy.coins, copy.diamonds), (Some("Orchard"), 8, 123, 45));
        assert_eq!(store.home(source.id).unwrap(), home);
        assert_eq!(store.mobile_summaries().unwrap().len(), 2);
        let fresh = store.mobile_create().unwrap();
        assert_ne!(fresh.id, copy.id);
        assert_eq!(store.home(fresh.id).unwrap(), HomeData::default());
        assert!(store.mobile_duplicate(999).is_err());
        drop(store);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn hd_mobile_selected_farm_is_used_and_created() {
        let (store, dir) = test_store("mobile-selected");
        store.set_hd_mobile(true);
        store.set_hd_mobile_farm(42).unwrap();
        let selected = store.login(&[0; 12]).unwrap();
        assert_eq!(selected.id, 42);
        assert_eq!(store.login(&[0; 12]).unwrap(), selected);
        store.set_hd_mobile_farm(1).unwrap();
        assert_eq!(store.login(&[0; 12]).unwrap().id, 1);
        assert!(store.set_hd_mobile_farm(0).is_err());
        assert!(store.set_hd_mobile_farm(u64::MAX).is_err());
        drop(store);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn hd_mobile_signs_every_client_in_to_one_account() {
        fn body(id: u64, token: &str) -> Vec<u8> {
            let mut w = crate::protocol::stream::Writer::new();
            w.long(id).string(token);
            w.into_bytes()
        }
        let (store, dir) = test_store("hd-mobile");
        store.set_hd_mobile(true);
        let shared = store.login(&[0; 12]).unwrap();
        assert_eq!(shared.id, HD_MOBILE_ACCOUNT_ID);
        for login in [
            body(0, ""),
            body(0, "token"),
            body(shared.id, "wrong-token"),
            body((3 << 32) | 38, "unknown-token"),
            body(38, ""),
        ] {
            assert_eq!(store.login(&login).unwrap(), shared);
        }
        assert_eq!(store.list().unwrap().as_array().unwrap().len(), 1);
        // Turning it off restores the checks and keeps the shared account.
        store.set_hd_mobile(false);
        assert!(store.login(&body(shared.id, "wrong-token")).unwrap_err().is::<BadCredentials>());
        assert_eq!(store.login(&body(shared.id, &shared.pass_token)).unwrap(), shared);
        assert_ne!(store.login(&[0; 12]).unwrap().id, shared.id);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn login_recovers_home_left_without_an_index_entry() {
        let (store, dir) = test_store("unindexed-home");
        let account = store.login(&[0; 12]).unwrap();
        let mut home = store.home(account.id).unwrap();
        home.farm_name = Some("Saved farm".into());
        store.replace_home(account.id, home.clone()).unwrap();
        drop(store);

        let index = dir.join("accounts.json");
        fs::remove_file(&index).unwrap();
        let store = open_file(index, HomeData::default()).unwrap();
        let new_account = store.login(&[0; 12]).unwrap();
        assert!(new_account.id > account.id);
        store.set_account_recovery(true);

        let mut login = crate::protocol::stream::Writer::new();
        login.long(account.id).string(&account.pass_token);
        assert_eq!(store.login(&login.into_bytes()).unwrap().id, account.id);
        assert_eq!(store.home(account.id).unwrap(), home);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn checksums_are_recovered_or_estimated_and_replay_continues() {
        let (store, dir) = test_store("turn-checksum");
        let account = store.login(&[0; 12]).unwrap();
        // A predicted checksum matches without recovery. A checksum that
        // fits no reachable state preserves prediction and continues replay.
        let home = store.home(account.id).unwrap();
        let expected = crate::replay::Replay::new(&home).unwrap();
        let expected = match expected.clone().check_checksum(&home, 304, 0).unwrap() {
            Some(crate::replay::ChecksumCheck::Unsolved { estimate, .. }) => estimate,
            other => panic!("expected no solution for checksum 0, got {other:?}"),
        };
        for visitors_disabled in [false, true] {
            let mut replay = crate::replay::Replay::with_visitor_policy(&home, visitors_disabled).unwrap();
            for checksum in [expected, expected ^ 1] {
                let mut w = crate::protocol::stream::Writer::new();
                w.vint(304).vint(checksum).vint(0);
                store.capture_turn_with_replay(account.id, &w.into_bytes(), Some(&mut replay)).unwrap();
            }
        }
        let rows = store.turns(account.id).unwrap();
        for pair in rows.as_array().unwrap().chunks(2) {
            assert_eq!(pair[0]["server_checksum"], expected);
            assert_eq!(pair[0]["rng_recovery"]["status"], "matched");
            assert_eq!(pair[0]["rng_recovery"]["synchronized"], true);
            assert_eq!(pair[1]["b"], expected ^ 1);
            assert_eq!(pair[1]["server_checksum"], expected);
            assert_eq!(pair[1]["rng_recovery"]["status"], "unsolved");
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn recovered_checksum_is_reported_as_a_mismatch() {
        let (store, dir) = test_store("recovered-checksum");
        let account = store.login(&[0; 12]).unwrap();
        // A captured client turn that the server explains only by recovery.
        let mut home = crate::game::starter::new_home().unwrap();
        for (name, value) in [("ExpLevel", 11), ("SiloRank", 2), ("WarehouseRank", 2)] {
            home.avatar_stats.insert(crate::replay::saved_data_names().1[&format!("money/{name}")], value);
        }
        for hired in [false, true] {
            if hired {
                home.c["Objects"].as_array_mut().unwrap().push(json!({
                    "ID":17800000, "Caretaker":{"State":2,"Mode":2,"Orders":[0,0,0,0,0],
                        "Timer":{"TicksLeft":10000}}, "Miller":{"State":0}
                }));
            }
            store.replace_home(account.id, home.clone()).unwrap();
            let mut replay = crate::replay::Replay::new(&home).unwrap();
            let mut w = crate::protocol::stream::Writer::new();
            w.vint(303).vint(1056735993).vint(0);
            assert!(store.capture_turn_with_replay(account.id, &w.into_bytes(), Some(&mut replay)).unwrap(), "hired={hired}");
            let rows = store.turns(account.id).unwrap();
            assert_eq!(rows.as_array().unwrap().last().unwrap()["rng_recovery"]["status"], "recovered");
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn typed_commands_persist_only_verified_effects_and_leave_old_homes_alone() {
        let (store, dir) = test_store("typed-turns");
        let account = store.login(&[0; 12]).unwrap();
        let path = dir.join(account.id.to_string()).join("home.json");
        let original = fs::read(&path).unwrap();
        let mut w = crate::protocol::stream::Writer::new();
        // Plant has two payload values; then unknown bytes mimicking cmd 34.
        for v in [1, 2, 3, 1, 400000, 400001, 5, 305, 34, 3600017, 6] {
            w.vint(v);
        }
        store.capture_turn(account.id, &w.into_bytes()).unwrap();
        assert_eq!(fs::read(&path).unwrap(), original);
        let rows = store.turns(account.id).unwrap();
        assert_eq!(rows[0]["decoded_count"], 1);
        assert_eq!(rows[0]["decoded_commands"][0]["kind"], "plant");
        assert!(!rows[0]["raw_remainder"].as_str().unwrap().is_empty());
        let mut w = crate::protocol::stream::Writer::new();
        for v in [
            1, 2, 3, 1, 400000, 400001, 5, 34, 3600032, 6, 35, 3600033, 7,
        ] {
            w.vint(v);
        }
        store.capture_turn(account.id, &w.into_bytes()).unwrap();
        let saved = store.home(account.id).unwrap();
        assert_eq!(saved.tutorial_words, [0, 1, 0, 0, 0, 0]);
        assert_eq!(saved.c, HomeData::default().c);
        drop(store);
        let reopened = open_file(
            dir.join("accounts.json"),
            crate::game::starter::new_home().unwrap(),
        )
        .unwrap();
        assert_eq!(reopened.home(account.id).unwrap(), saved);
        assert!(!reopened.home(account.id).unwrap().table_unlocks);
        let new_account = reopened.login(&[0; 12]).unwrap();
        assert!(reopened.home(new_account.id).unwrap().table_unlocks);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn first_turn_continues_the_offer_timer_that_was_sent() {
        let (store, dir) = test_store("offer-timer");
        let account = store.login(&[0; 12]).unwrap();
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.insert(1900070, 5000);
        home.timer_saved_at_ms = Some(crate::replay::now_ms() - 66 * 1000);
        store.replace_home(account.id, home).unwrap();
        let sent = store.own_home_for_delivery(account.id).unwrap();
        let left = sent.avatar_stats[&1900070];
        assert!((3900..=4000).contains(&left), "{left}");
        assert_eq!(store.home(account.id).unwrap().avatar_stats[&1900070], 5000);

        // One unit passes every other tick.
        let mut replay = crate::replay::Replay::new(&sent).unwrap();
        for (tick, passed) in [(20, 10), (40, 20)] {
            let body = crate::replay::tests::turn(tick, &[]);
            store.capture_turn_with_replay(account.id, &body, Some(&mut replay)).unwrap();
            assert_eq!(store.home(account.id).unwrap().avatar_stats[&1900070], left - passed);
        }
        drop(store);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn boat_order_is_stable_across_deliveries_and_expiry_pays_once() {
        let (store, dir) = test_store("boat-expiry");
        let account = store.login(&[0; 12]).unwrap();
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.insert(1900002,20);
        store.replace_home(account.id,home).unwrap();
        let mut first = store.home_for_delivery(account.id).unwrap();
        let i = first.c["Objects"].as_array().unwrap().iter().position(|o| o["ID"] == 5800000).unwrap();
        assert_eq!(store.home(account.id).unwrap().c["Objects"][i],first.c["Objects"][i]);
        let b = &mut first.c["Objects"][i];
        b["State"] = json!(4);
        b["StateTimer"] = b["StayTime"].clone();
        for c in b["boat_order"]["crate_array"].as_array_mut().unwrap() {
            c["completed"] = json!(true);
        }
        let voucher = b["VoucherRewardGlobalID"].as_u64().unwrap() as u32;
        store.replace_home(account.id,first).unwrap();
        for _ in 0..2 {
            let home = store.home_for_delivery(account.id).unwrap();
            assert_eq!(home.avatar_stats[&voucher],1);
            assert_eq!(home.c["Objects"][i]["create_order_next_tick"],true);
        }
        drop(store);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn persistence_tokens_and_homes() {
        let (store, dir) = test_store("persist");
        assert!(open_file(dir.join("accounts.json"), HomeData::default()).is_err());
        let one = store.login(&[0; 12]).unwrap();
        let two = store.login(&[0; 12]).unwrap();
        assert_ne!(one.id, two.id);
        let mut login = crate::protocol::stream::Writer::new();
        login.long(one.id).string(&one.pass_token);
        assert_eq!(store.login(&login.into_bytes()).unwrap().id, one.id);
        let mut home = HomeData::default();
        home.c["Objects"] = json!([{"ID":400001,"X":19,"Y":20}]);
        store.replace_home(one.id, home.clone()).unwrap();
        let first = [
            0xb0, 0x04, 0xc1, 0xe6, 0xbb, 0xa8, 0x00, 0x02, 0x22, 0x91, 0xba, 0xb7, 0x03, 0xb5,
            0x01, 0x23, 0x80, 0xba, 0xb7, 0x03, 0xb5, 0x01,
        ];
        store.capture_turn(one.id, &first).unwrap();
        let stored = store.home(one.id).unwrap();
        assert_ne!(stored.tutorial_words, [0; 6]);
        assert_ne!(stored.tutorial_words[0] & (1 << 17), 0);
        home.tutorial_words = stored.tutorial_words;
        for _ in 0..105 {
            store.capture_turn(one.id, &[0, 0, 0]).unwrap();
        }
        store.capture_turn(one.id, &[255]).unwrap();
        OpenOptions::new()
            .append(true)
            .open(dir.join(one.id.to_string()).join("turns.jsonl"))
            .unwrap()
            .write_all(b"{partial")
            .unwrap();
        store.capture_turn(one.id, &[0, 0, 0]).unwrap();
        assert_eq!(
            store
                .turns(one.id)
                .unwrap()
                .as_array()
                .unwrap()
                .last()
                .unwrap()["body"],
            "000000"
        );
        assert_eq!(store.turns(one.id).unwrap().as_array().unwrap().len(), 100);
        drop(store);
        let reopened = open_file(dir.join("accounts.json"), HomeData::default()).unwrap();
        let mut body = crate::protocol::stream::Writer::new();
        body.long(one.id).string(&one.pass_token);
        assert_eq!(reopened.login(&body.into_bytes()).unwrap().id, one.id);
        assert_eq!(reopened.home(one.id).unwrap(), home);
        let invalid = HomeData {
            a: json!(null),
            ..HomeData::default()
        };
        assert!(reopened.replace_home(one.id, invalid).is_err());
        assert_eq!(reopened.home(one.id).unwrap(), home);
        assert_eq!(reopened.home(two.id).unwrap(), HomeData::default());
        assert_eq!(reopened.list().unwrap().as_array().unwrap().len(), 2);
        fs::remove_dir_all(dir).unwrap();
    }
}
