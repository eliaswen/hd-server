//! Sending the account's own farm (26017) and starting its replay.
use super::*;
use crate::game::home::HomeData;

/// Shown at the next login: see the refusal in `established`.
macro_rules! reopen {
    ($reason:literal) => {
        concat!($reason, " Please close the game completely and open it again to return to your farm.")
    };
}
pub(super) const FISHING_UNSUPPORTED_TEXT: &str = reopen!("This server does not support your fishing area.");
pub(super) const FISHING_DISABLED_TEXT: &str = reopen!("Fishing is disabled on this server.");
/// [`FISHING_DISABLED_TEXT`] in hd-mobile mode, where the player can fix it.
pub(super) const HD_MOBILE_FISHING_TEXT: &str = reopen!("Fishing needs game files that are missing. Please update hd-mobile, then generate the resources again in the app.");
pub(super) const LAKE_ERROR_TEXT: &str = reopen!("The server could not load your fishing area.");

/// Why the player cannot enter an area: `text` is for the player, `kind` and
/// `detail` are for telemetry.
pub(super) struct AreaRefusal {
    pub(super) text: &'static str,
    pub(super) kind: &'static str,
    pub(super) detail: String,
}

impl AreaRefusal {
    pub(super) fn unsupported(text: &'static str, detail: &str) -> Self {
        Self { text, kind: "unsupported", detail: detail.into() }
    }

    pub(super) fn lake_error(error: &anyhow::Error, hd_mobile: bool) -> Self {
        let (text, kind) = if !error.is::<crate::replay::lake::MissingLayout>() {
            (LAKE_ERROR_TEXT, "error")
        } else if hd_mobile {
            (HD_MOBILE_FISHING_TEXT, "missing_resource")
        } else {
            (FISHING_DISABLED_TEXT, "missing_resource")
        };
        Self { text, kind, detail: format!("{error:#}") }
    }
}

impl Session<'_> {
    /// Adds the account's identity to an own-home message and remembers which
    /// neighborhood the client is told about.
    pub(super) fn own_home_message(
        &mut self,
        store: &Store,
        account_id: u64,
        mut message: OwnHomeData,
    ) -> Result<OwnHomeData> {
        message.account_id = self.client_account_id(account_id);
        message.second_id = message.account_id;
        message.neighborhood = store.neighborhood_avatar(account_id)?;
        message.letters = store.deliver_letters(account_id)?;
        store.derby_home(account_id, &mut message)?;
        self.delivered_neighborhood = message.neighborhood.clone();
        Ok(message)
    }

    pub(super) fn own_replay(&self, home: &HomeData, account_id: u64) -> Result<Replay> {
        Ok(Replay::with_visitor_policy(home, self.config.generated_visitors_disabled())?.for_account(self.client_account_id(account_id)))
    }

    /// The replay for a delivered home, or `None` when it is not enabled or
    /// the message overrides the saved stats or farm.
    fn delivered_replay(
        &self,
        home: &HomeData,
        message: &OwnHomeData,
        account_id: u64,
    ) -> Result<Option<Replay>> {
        if (home.command_replay || self.config.replay_commands)
            && message.avatar_stats == home.avatar_stats
            && self.config.progress.apply(home.message())?.blobs == home.blobs()
        {
            self.own_replay(home, account_id).map(Some)
        } else {
            Ok(None)
        }
    }

    /// Seals a deferred message now (see [`Step::deferred`]).
    pub fn seal_deferred(&mut self, out: &Outgoing) -> Result<(Record, Frame)> {
        let own_home = self.config.account_home && out.msg_type == OwnHomeData::TYPE;
        let current_home = if own_home && let Some((store, account_id)) = self.signed_in() {
            let home = store.own_home_for_delivery(account_id)?;
            let message = self.config.progress.apply(home.message())?;
            let message = self.own_home_message(store, account_id, message)?;
            self.replay = self.delivered_replay(&home, &message, account_id)?;
            self.away_replay = None; // This packet replaces the loaded own world.
            self.greg_replay = None;
            log_home_delivery(account_id, &home, &message, self.replay.is_some(), true);
            Some(Outgoing::new(&message))
        } else {
            None
        };
        let out = self.versioned_notice(current_home.as_ref().unwrap_or(out));
        let sealed = match &mut self.state {
            State::Established { tx, .. } => seal(tx, &out),
            _ => bail!("deferred send before login"),
        };
        if own_home {
            self.register_social()?;
        }
        Ok(sealed)
    }

    /// Sends the player's fishing area, or returns why it cannot.
    pub(super) fn own_lake_entered(&mut self, step: &mut Step) -> Result<Option<AreaRefusal>> {
        let unsupported = |detail| Ok(Some(AreaRefusal::unsupported(FISHING_UNSUPPORTED_TEXT, detail)));
        if !self.config.account_home { return unsupported("account farms are off"); }
        let Some((store, id)) = self.signed_in() else { return unsupported("no account is signed in"); };
        let home = match store.lake_for_delivery(id) {
            Ok(Some(home)) => home,
            Ok(None) => return unsupported("the fishing boat is not claimed"),
            Err(error) => {
                tracing::warn!(id, error = format_args!("{error:#}"), "could not prepare fishing area");
                return Ok(Some(AreaRefusal::lake_error(&error, self.config.hd_mobile)));
            }
        };
        let message = self.own_home_message(store, id, home.message())?;
        let message = crate::replay::lake::message(&home, message);
        let replay = Replay::new_lake(&home, &message)?.for_account(self.client_account_id(id));
        self.reply(step, &Outgoing { msg_type: FISHING_DATA, body: message.to_bytes(), corrupt: false })?;
        Self::enter_mode(&mut self.mode, &mut self.replay, &mut self.away_replay, 4);
        self.lake_replay = Some(replay);
        self.town_replay = None;
        self.away_replay = None;
        self.greg_replay = None;
        self.player_visit = None;
        self.pending_purchases.clear();
        self.pending_help.clear();
        self.own_world_replaced = true;
        step.clear_deferred = true;
        Ok(None)
    }

    /// Mode 1 (10366): send or queue the configured own-farm snapshot.
    pub(super) fn own_farm_entered(&mut self, return_home: bool, step: &mut Step) -> Result<()> {
        let config = self.config;
        if return_home {
            self.own_world_replaced = false;
            step.clear_deferred = true;
        }
        let already_handled = matches!(self.state, State::Established { ready_handled: true, .. });
        tracing::debug!(
            delay_ms = config.after_ready_delay.as_millis(),
            account_home = config.account_home,
            already_handled,
            resend = config.after_ready_every,
            "own-farm mode entered; selecting configured snapshot delivery policy"
        );
        // Retain the existing configurable resend policy. The
        // mode switch does not require this reply;
        // official-server resend behavior remains unknown.
        if !return_home && already_handled && !config.after_ready_every {
            return Ok(());
        }
        self.replay = None;
        self.away_replay = None;
        if let State::Established { ready_handled, .. } = &mut self.state {
            *ready_handled = true;
        }
        tracing::info!(
            count = config.after_ready.len(),
            "own-farm mode entered; sending configured home snapshot"
        );
        let send_now = return_home || config.after_ready_delay.is_zero();
        let account_home = if config.account_home && let Some((store, account_id)) = self.signed_in() {
            let home = store.own_home_for_delivery(account_id)?;
            let message = config.progress.apply(home.message())?;
            let message = self.own_home_message(store, account_id, message)?;
            if send_now {
                self.replay = self.delivered_replay(&home, &message, account_id)?;
            }
            log_home_delivery(account_id, &home, &message, self.replay.is_some(), false);
            Some(vec![Outgoing::new(&message)])
        } else {
            None
        };
        step.account_home_delivered = account_home.is_some() && send_now;
        for out in account_home.as_ref().unwrap_or(&config.after_ready) {
            if send_now {
                self.reply(step, out)?;
            } else {
                tracing::debug!(label=%catalogue::label(out.msg_type),delay_ms=config.after_ready_delay.as_millis(),"queued server message; current account home will be reread when sealed");
                step.deferred.push(out.clone());
                self.count_sent();
            }
        }
        Ok(())
    }
}

pub(super) fn log_home_delivery(
    id: u64,
    home: &crate::game::home::HomeData,
    message: &OwnHomeData,
    replay_active: bool,
    deferred: bool,
) {
    tracing::debug!(account_id=id,deferred,replay_active,stored_replay=home.command_replay,
        objects=message.blobs[2].get("Objects").and_then(serde_json::Value::as_array).map_or(0,Vec::len),
        level=message.avatar_stats.get(&1900002).copied().unwrap_or(1),xp=message.avatar_stats.get(&1900003).copied().unwrap_or(0),
        cash=?message.avatar_stats.get(&1900000),diamonds=?message.avatar_stats.get(&1900001),
        stats_overridden=message.avatar_stats!=home.avatar_stats,farm_overridden=message.blobs!=home.blobs(),
        "prepared own-home snapshot; replay is enabled only for an opted-in home matching saved stats and farm");
}
