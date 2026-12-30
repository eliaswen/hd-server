//! Client turns (11292): capture, replay and commands on a visited farm.
use super::*;

const REQUEST_JOIN_VALLEY: u32 = 298;
const UNSUPPORTED_VALLEY_TEXT: &str = "This server does not support the Valley.";

pub(super) const CHECKSUM_MISMATCH_TEXT: &str = "You were disconnected because your farm was out of sync with the server. You can log in again now. If this happens repeatedly, please open an issue on GitHub.";
pub(super) const IN_GAME_MISMATCH_TEXT: &str = "Your farm is out of sync with the server. Please close the game completely and open it again. If this happens repeatedly, please open an issue on GitHub.";

impl Session<'_> {
    /// Captures and replays a turn. Returns whether the session should end.
    pub(super) fn client_turn(&mut self, body: &[u8], count: u32, step: &mut Step) -> Result<bool> {
        let turn = EndClientTurn::parse(body);
        self.log_turn(turn.as_ref(), body, count);
        let Some((store, account_id)) = self.signed_in() else {
            return Ok(false);
        };
        if self.config.account_home
            && let Some(pending) = &self.pending_donation
            && turn.as_ref().is_some_and(|turn| turn.decoded.iter().any(|command| {
                matches!(command, TurnCommand::Schema { command_type: 197, raw, .. } if crate::game::commands::same_command(&pending.command.body, raw))
            }))
        {
            let pending = self.pending_donation.take().unwrap();
            if let Err(error) = store.settle_donation(&pending) {
                tracing::warn!(account_id, %error, "donation settlement rejected");
                telemetry::turn_failed(Some(197), "rejected", format_args!("{error:#}"), body);
            }
        }
        if self.config.account_home && let Some(turn) = &turn {
            for command in &turn.decoded {
                if let TurnCommand::Schema { command_type: 179, raw, .. } = command {
                    store.settle_derby_help(account_id, raw)?;
                }
            }
        }
        let mismatch = if !self.config.account_home {
            store.capture_turn_log_only(account_id, body)?
        } else {
            match self.mode {
                Some(3) => store.capture_greg_turn(account_id, body, self.greg_replay.as_mut())?,
                Some(2) => {
                    if let Some(turn) = &turn
                        && let Some(mut visit) = self.player_visit.take()
                    {
                        let result = self.visit_turn(store, account_id, &mut visit, turn, body, step);
                        self.player_visit = Some(visit);
                        result?;
                    }
                    store.capture_turn_log_only(account_id, body)?
                }
                Some(6) if self.town_replay.is_some() => {
                    store.capture_market_turn(account_id, body, self.town_replay.as_mut())?
                }
                // Object serials of another town never apply to the own farm
                // or town.
                Some(6..=8) => store.capture_turn_log_only(account_id, body)?,
                Some(4) if self.lake_replay.is_some() => {
                    store.capture_market_turn(account_id, body, self.lake_replay.as_mut())?
                }
                Some(4) => {
                    if let Some(replay) = &mut self.away_replay { replay.away_mode = 4; }
                    store.capture_market_turn(account_id, body, self.away_replay.as_mut())?
                        || turn.as_ref().is_some_and(|turn| self.lake_mismatch(account_id, turn, body))
                }
                _ => store.capture_turn_with_replay(account_id, body, self.replay.as_mut())?,
            }
        };
        if turn.as_ref().is_some_and(|turn| {
            turn.decoded.iter().any(|command| command.command_type() == REQUEST_JOIN_VALLEY)
        }) {
            // The join request runs from a farm popup. Kind 10 requires a
            // loading screen, so show the refusal on the next login.
            tracing::info!(account_id, "refusing unsupported Valley join");
            store.set_kick_notice(account_id, UNSUPPORTED_VALLEY_TEXT, Some(LOGIN_TEXT_NOTICE));
            step.close = true;
            return Ok(true);
        }
        if self.mode.is_some()
            && let Some(request) = self.deferred_donation.take()
        {
            self.try_donation(store, account_id, request, false, step)?;
        }
        if mismatch && self.config.eject_on_checksum_mismatch && matches!(self.mode, Some(1 | 4)) {
            if self.in_game_notices {
                // Later turns of a diverged farm mismatch too: say it once.
                if !self.desync_notified {
                    tracing::warn!(account_id, "turn checksum mismatch; notifying client");
                    let notice = StatusNotice::new(EXTENDED_TEXT_NOTICE, IN_GAME_MISMATCH_TEXT);
                    self.reply(step, &Outgoing::new(&notice))?;
                    self.desync_notified = true;
                }
                return Ok(false);
            }
            tracing::warn!(account_id, "turn checksum mismatch; ejecting client");
            // Without the keep-login-on-kick patch, no notice can show this text
            // during a game without risking the saved login or a crash, so the
            // next login shows it.
            store.set_kick_notice(account_id, CHECKSUM_MISMATCH_TEXT, None);
            step.close = true;
            return Ok(true);
        }
        Ok(false)
    }

    /// Whether a turn in the fishing area has a checksum that no reachable
    /// client state explains.
    fn lake_mismatch(&mut self, account_id: u64, turn: &EndClientTurn, body: &[u8]) -> bool {
        let Some(lake) = &mut self.lake_checksum else { return false };
        match lake.check(turn.a, turn.b) {
            Ok(Some(draws)) => {
                tracing::debug!(account_id, turn_tick = turn.a, draws, "fishing area checksum fits");
                false
            }
            Ok(None) => {
                tracing::warn!(account_id, turn_tick = turn.a, client_checksum = turn.b,
                    "no reachable state explains the fishing area checksum");
                telemetry::turn_failed(None, "checksum_mismatch", "fishing area without replay", body);
                true
            }
            Err(error) => {
                tracing::warn!(account_id, turn_tick = turn.a, %error, "could not check the fishing area checksum");
                false
            }
        }
    }

    fn log_turn(&self, turn: Option<&EndClientTurn>, body: &[u8], count: u32) {
        tracing::debug!(account_id=?self.account.as_ref().map(|a|a.id),count,
            tick=?turn.map(|t|t.a),checksum=?turn.map(|t|t.b),
            command_count=?turn.map(|t|t.n),
            decoded_count=?turn.map(|t|t.decoded.len()),
            raw_remainder_bytes=?turn.map(|t|t.raw_remainder.len()),
            replay_active=self.replay.is_some() || self.lake_replay.is_some() || self.town_replay.is_some(),"decoded client turn; commands are captured before replay and no turn acknowledgment is sent");
        if let Some(turn) = turn {
            for (command_index, command) in turn.decoded.iter().enumerate() {
                tracing::debug!(tick=turn.a,command_index,command_type=command.command_type(),meaning=command.meaning(),
                    details=%serde_json::to_value(command).expect("serializable command"),"decoded turn command");
            }
        }
        // Log sampled INFO before replay can emit a warning. Every
        // turn still appears at DEBUG and in the plaintext transcript.
        if (count == 1 || count.is_multiple_of(10)) && !self.has_reply_rule(11292) {
            tracing::info!(label=%catalogue::label(11292),count,len=body.len(),body=%crate::net::connection::hex(body),turn=?turn,"client end turn");
        }
    }

    /// Runs a turn's commands on the visited player's farm.
    fn visit_turn(
        &mut self,
        store: &Store,
        account_id: u64,
        visit: &mut PlayerVisit,
        turn: &EndClientTurn,
        body: &[u8],
        step: &mut Step,
    ) -> Result<()> {
        for command in &turn.decoded {
            visit.2.advance_visit(command.tick().unwrap_or(turn.a));
            for out in self.visit_command(store, account_id, visit, command, body)? {
                update_visit_stand(&mut visit.1, &out);
                self.reply(step, &out)?;
            }
        }
        let (seller, home, replay) = visit;
        replay.advance_visit(turn.a);
        match replay.visit_checksum(home, turn.a, turn.b) {
            Ok(checksum) => tracing::debug!(owner = seller, tick = turn.a, ?checksum,
                client_checksum = turn.b, "player visit turn checksum"),
            Err(error) => tracing::debug!(%error, "could not calculate player visit checksum"),
        }
        Ok(())
    }

    /// Trades and order help on a visited farm; returns the messages to send.
    fn visit_command(
        &mut self,
        store: &Store,
        account_id: u64,
        (seller, home, replay): &mut PlayerVisit,
        command: &TurnCommand,
        body: &[u8],
    ) -> Result<Vec<Outgoing>> {
        let mut replies = Vec::new();
        match command {
            TurnCommand::Schema { command_type: 88, fields, .. } => {
                if let Some(id) = fields.first().and_then(serde_json::Value::as_u64)
                    .and_then(|id| u32::try_from(id).ok())
                {
                    replay.tap_visited_pet(id);
                }
            }
            TurnCommand::Schema { command_type: 63, fields, .. } => {
                if let Some(instance) = fields.first().and_then(serde_json::Value::as_i64)
                    && let Some(hid) = replay.revival_target(i32::try_from(instance)?)?
                    && store.revive_tree(*seller, account_id, hid)?
                {
                    replay.revive_visited_tree(hid, self.client_account_id(account_id))?;
                    home.avatar_stats = store.home(account_id)?.avatar_stats;
                }
            }
            TurnCommand::Schema { command_type: 242, fields, .. } => {
                if let (Some(item), Some(index)) = (
                    fields.first().and_then(serde_json::Value::as_u64),
                    fields.get(1).and_then(serde_json::Value::as_u64),
                ) {
                    let (purchase, response) = store.request_purchase(
                        account_id, *seller, index as usize, item as u32,
                        home.roadside_stands.get(index as usize),
                    )?;
                    if let Some(purchase) = purchase {
                        replies.push(purchase.command.clone());
                        self.pending_purchases.push(purchase);
                    }
                    replies.extend(response);
                }
            }
            TurnCommand::Schema { command_type: 243, raw, .. } => {
                if let Some(index) = self.pending_purchases.iter()
                    .position(|purchase| crate::game::commands::same_command(&purchase.command.body, raw))
                {
                    let purchase = self.pending_purchases.remove(index);
                    replies.extend(store.complete_purchase(&purchase)?);
                }
            }
            TurnCommand::Schema { command_type: 260, fields, .. } => {
                if let (Some(slot), Some(hid)) = (
                    fields.first().and_then(serde_json::Value::as_u64),
                    fields.get(1).and_then(serde_json::Value::as_i64),
                ) {
                    let (pending, response) = store.request_truck_help(account_id, *seller, slot as usize, hid as i32)?;
                    if let Some(pending) = pending {
                        replies.push(pending.command.clone());
                        self.pending_help.push(pending);
                    }
                    replies.extend(response);
                }
            }
            TurnCommand::Schema { command_type: 262 | 304, raw, .. } => {
                if let Some(index) = self.pending_help.iter()
                    .position(|pending| crate::game::commands::same_command(&pending.command.body, raw))
                {
                    let pending = self.pending_help.remove(index);
                    store.complete_help(&pending)?;
                    home.avatar_stats = store.home(account_id)?.avatar_stats;
                }
            }
            _ => telemetry::turn_failed(Some(command.command_type()), "unsupported_on_visit", command.meaning(), body),
        }
        Ok(replies)
    }
}
