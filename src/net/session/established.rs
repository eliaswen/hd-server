//! Encrypted client messages after login: dispatch and the short handlers.
use super::*;
use super::delivery::AreaRefusal;
use crate::protocol::messages::{ChangeLayoutNames, EditPetName, LayoutNameList, LayoutNames, OpenLayoutSlots, pet_name_result};

/// The refusal shown at the next login after asking for an unsupported area.
macro_rules! unsupported_area {
    ($area:literal) => {
        concat!("This server does not support ", $area, ". Please close the game completely and open it again to return to your farm.")
    };
}

/// The mode a client message announces, following the client's ModeManager.
fn announced_mode(kind: u16) -> Option<u8> {
    match kind {
        10366 => Some(1),
        18485 => Some(2),
        13198 => Some(3),
        17534 => Some(4),
        16986 => Some(5),
        19214 => Some(6),
        14581 => Some(7),
        11833 => Some(8),
        _ => None,
    }
}

impl Session<'_> {
    pub(super) fn established(&mut self, frame: &Frame, step: &mut Step) -> Result<()> {
        let State::Established { rx, seen, .. } = &mut self.state else {
            bail!("encrypted message before login");
        };
        let count = seen.entry(frame.msg_type).or_default();
        *count += 1;
        let count = *count;
        let body = rx
            .open(&frame.payload)
            .with_context(|| format!("decrypting {}", catalogue::label(frame.msg_type)))?;
        step.records.push(record_in(frame, body.clone(), true));
        if frame.msg_type == 11292 && self.client_turn(&body, count, step)? {
            return Ok(());
        }
        if self.player_social_message(frame.msg_type, &body, step)?
            || self.neighborhood_message(frame.msg_type, &body, step)?
        {
            return Ok(());
        }
        if frame.msg_type == GregPurchaseRequest::TYPE && self.greg_purchase(&body, step)? {
            return Ok(());
        }
        // ModeManager mappings, not guessed visit requests. 19838
        // is a separate friend-list request and must preserve replay.
        if frame.msg_type == 19838 {
            FriendListRequest::from_bytes(&body)?;
        }
        if frame.msg_type == EditPetName::TYPE && !self.has_reply_rule(EditPetName::TYPE) {
            return self.rename_pet(&body, step);
        }
        if matches!(frame.msg_type, ChangeLayoutNames::TYPE | OpenLayoutSlots::TYPE) && !self.has_reply_rule(frame.msg_type) {
            return self.layout_names(frame.msg_type, &body, step);
        }
        if frame.msg_type == ChangeHomeName::TYPE {
            self.rename_farm(&body, step)?;
        }
        if frame.msg_type == 12281 && self.boat_help(&body, step)? {
            return Ok(());
        }
        if frame.msg_type == NewspaperRequest::TYPE && self.newspaper(&body, step)? {
            return Ok(());
        }
        let mut area_refusal = None;
        if frame.msg_type == 17534 && !self.has_reply_rule(17534) {
            ensure!(body.is_empty(), "own-fishing request must be empty");
            area_refusal = self.own_lake_entered(step)?;
            if area_refusal.is_none() { return Ok(()); }
        }
        let mut return_home = frame.msg_type == 10366 && self.own_world_replaced;
        if frame.msg_type == 18485 {
            match self.visit_player(&body, step)? {
                VisitOutcome::Answered => return Ok(()),
                VisitOutcome::ReturnHome => return_home = true,
                VisitOutcome::ModeOnly => {}
            }
        }
        let kind = if return_home { 10366 } else { frame.msg_type };
        if let Some(mode) = announced_mode(kind) {
            let mut town = None;
            if matches!(mode, 6 | 7) && !self.has_reply_rule(kind) {
                let request = match (mode, body.as_slice()) {
                    (6, []) => self.town_snapshot(None),
                    (7, bytes) if bytes.len() == 8 => self.town_snapshot(Some(u64::from_be_bytes(bytes.try_into()?))),
                    _ => anyhow::bail!("invalid town request {kind}: {} bytes", body.len()),
                };
                match request {
                    Ok(snapshot) => town = snapshot,
                    Err(error) => area_refusal = Some(AreaRefusal {
                        text: "The server could not load the town. Please close the game completely and open it again to return to your farm.",
                        kind: "error", detail: format!("{error:#}"),
                    }),
                }
            }
            let unsupported = match mode {
                5 => Some(unsupported_area!("visiting another player's fishing area")),
                6 | 7 if town.is_none() => Some("This town is unavailable. Please close the game completely and open it again to return to your farm."),
                8 => Some(unsupported_area!("visiting Greg's Town")),
                _ => None,
            };
            let refusal = area_refusal.or_else(|| {
                unsupported.filter(|_| !self.has_reply_rule(kind)).map(|text| AreaRefusal::unsupported(text, text))
            });
            if let Some(AreaRefusal { text, kind, detail }) = refusal {
                // Kind 10 needs the login loading screen: sent here, it crashes the
                // client. Disconnect, and explain at the next login instead. The
                // client keeps asking for the area until it is restarted, and
                // crashes when it gets its farm instead.
                tracing::info!(mode, %detail, "refusing area");
                telemetry::message_failed(kind, detail);
                if let (Some(store), Some(account)) = (&self.config.accounts, &self.account) {
                    store.set_kick_notice(account.id, text, Some(LOGIN_TEXT_NOTICE));
                }
                step.close = true;
                step.clear_deferred = true;
                return Ok(());
            }
            self.greg_replay = None;
            self.lake_checksum = None;
            self.lake_replay = None;
            self.town_replay = None;
            self.player_visit = None;
            self.pending_purchases.clear();
            self.pending_help.clear();
            Self::enter_mode(
                &mut self.mode,
                &mut self.replay,
                &mut self.away_replay,
                mode,
            );
            if let Some((snapshot, replay)) = town {
                self.town_replay = replay;
                self.away_replay = None;
                self.own_world_replaced = true;
                step.clear_deferred = true;
                return self.reply(step, &snapshot);
            }
        }
        // These end up in the arms for unknown messages, but were handled above.
        let handled = kind == ChangeHomeName::TYPE || announced_mode(kind).is_some();
        match kind {
            PostLoginReady::TYPE => {
                if frame.msg_type == PostLoginReady::TYPE {
                    PostLoginReady::from_bytes(&body)?;
                }
                self.own_farm_entered(return_home, step)?;
            }
            ids::INBOUND_ENVELOPE => {
                if let State::Established { acked, .. } = &mut self.state {
                    *acked += 1;
                }
                let rejected = <[u8; 4]>::try_from(body.as_slice())
                    .map(u32::from_be_bytes)
                    .ok();
                telemetry::message_failed("undecryptable", format_args!(
                    "client could not decrypt {}", rejected.map_or_else(|| "a message".into(), |t| catalogue::label(t as u16))
                ));
                tracing::error!(
                    rejected = ?rejected.map(|t| catalogue::label(t as u16)),
                    "client failed to decrypt a server message (10099); it will reset the connection"
                );
            }
            other if self.has_reply_rule(other) => {
                if count == 1 || count.is_power_of_two() {
                    tracing::info!(label = %catalogue::label(other), count, len = body.len(), "client request");
                }
                self.configured_replies(other, step)?;
            }
            14690 | 17887 => log_friend_report(frame.msg_type, &body),
            16368 => {
                // The ID pair's account-versus-loaded-home scope remains
                // unresolved. Preserve its bytes without inventing fields.
                if count == 1 || count.is_multiple_of(10) {
                    tracing::info!(label = %catalogue::label(16368), count,
                        len = body.len(), body = %crate::net::connection::hex(&body),
                        "client avatar/home identity report");
                }
            }
            // Registers a push token. The server sends no notifications, and the
            // client expects no reply.
            19080 => tracing::debug!("push token registration ignored"),
            11292 => tracing::debug!(
                "client turn handling finished; capture/replay needs no default reply"
            ),
            other if count > 1 => {
                if !handled { telemetry::message_failed("unhandled", "no handler"); }
                if count.is_power_of_two() {
                    tracing::info!(label = %catalogue::label(other), count, "repeated client message");
                }
            }
            other => {
                if !handled { telemetry::message_failed("unhandled", "no handler"); }
                tracing::info!(
                    label = %catalogue::label(other),
                    decoder = ?catalogue::classes(other)
                        .map(|c| format!("{:#x}@{:#x}", c.decoder, c.vtable))
                        .collect::<Vec<_>>(),
                    len = body.len(),
                    "unhandled client message"
                );
            }
        }
        Ok(())
    }

    /// Settles a purchase by Greg from the own roadside shop. Returns whether
    /// the message needs no further handling.
    fn greg_purchase(&mut self, body: &[u8], step: &mut Step) -> Result<bool> {
        if !self.config.account_home
            || !matches!(self.mode, Some(1 | 4 | 6))
            || [&self.replay, &self.away_replay, &self.lake_replay, &self.town_replay].iter().all(|replay| replay.is_none())
        {
            return Ok(false);
        }
        let Some((store, account_id)) = self.signed_in() else {
            return Ok(false);
        };
        match GregPurchaseRequest::from_bytes(body).and_then(|request| {
            store.greg_purchase(account_id, &request).map(|sold| (request, sold))
        }) {
            // Explicit experiment replies can select 23809 instead of 26837.
            Ok((_, true)) if self.has_reply_rule(GregPurchaseRequest::TYPE) => return Ok(false),
            Ok((request, true)) => self.reply(step, &Outgoing::new(&RoadsideStandSold {
                stand: request.stand,
                buyer: crate::replay::market::GREG_ID,
                seller: account_id,
            }))?,
            Ok((_, false)) => {
                tracing::debug!(account_id, "duplicate Greg purchase ignored");
            }
            Err(error) => {
                tracing::warn!(account_id, %error, "Greg purchase rejected");
                telemetry::message_failed("rejected", format_args!("{error:#}"));
            }
        }
        Ok(true)
    }

    fn rename_pet(&mut self, body: &[u8], step: &mut Step) -> Result<()> {
        let Some((store, _)) = self.signed_in() else { return Ok(()) };
        let request = EditPetName::from_bytes(body).ok();
        let instance = request.as_ref().map_or(0, |request| request.instance);
        let name = request.and_then(|request| ChangeHomeName(request.name).validate());
        let id = store.allocate_server_command_id();
        let success = self.config.account_home && matches!(self.mode, None | Some(1))
            && name.as_ref().is_some_and(|name| self.replay.as_mut()
                .is_some_and(|replay| replay.issue_pet_name(instance, id, name.clone())));
        self.reply(step, &pet_name_result(instance, name.as_deref().unwrap_or("Pet"), success, id))
    }

    /// Saves the names of the player's layouts, or sends them.
    fn layout_names(&mut self, kind: u16, body: &[u8], step: &mut Step) -> Result<()> {
        let Some((store, account_id)) = self.signed_in() else { return Ok(()) };
        let known = |mode: u32| {
            ensure!(matches!(mode, 1 | 6), "no layouts in mode {mode}: only the farm (1) and Town (6) have them");
            Ok(())
        };
        let result = if kind == OpenLayoutSlots::TYPE {
            OpenLayoutSlots::from_bytes(body).and_then(|OpenLayoutSlots(mode)| {
                known(mode)?;
                Ok(Some(LayoutNames { names: store.layout_names(account_id, mode)?, mode }))
            })
        } else {
            ChangeLayoutNames::from_bytes(body).and_then(|ChangeLayoutNames(names)| {
                known(names.mode)?;
                ensure!(names.valid(), "invalid layout name");
                store.rename_layouts(account_id, names.mode, &names.names)?;
                Ok(None)
            })
        };
        match result {
            Ok(Some(names)) => self.reply(step, &Outgoing::new(&LayoutNameList(names)))?,
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(account_id, %error, "layout names rejected");
                telemetry::message_failed("rejected", format_args!("{error:#}"));
            }
        }
        Ok(())
    }

    fn rename_farm(&mut self, body: &[u8], step: &mut Step) -> Result<()> {
        let result = match ChangeHomeName::from_bytes(body) {
            Ok(request) => match (request.validate(), self.signed_in()) {
                (Some(name), Some((store, account_id))) => {
                    tracing::info!(account_id, %name, "farm renamed");
                    store.rename_home(account_id, name)?;
                    store.refresh_neighborhood_profile(account_id)?;
                    ChangeHomeNameResponse::Ok
                }
                (None, _) => {
                    tracing::warn!(name = %request.0, "rejecting invalid farm name");
                    ChangeHomeNameResponse::Failed
                }
                (Some(_), None) => ChangeHomeNameResponse::Failed,
            },
            Err(error) => {
                tracing::warn!(%error, "rejecting malformed farm name request");
                telemetry::message_failed("malformed", format_args!("{error:#}"));
                ChangeHomeNameResponse::Failed
            }
        };
        self.reply_uncounted(step, &Outgoing::new(&result))
    }

    /// Returns whether the message was answered.
    fn boat_help(&mut self, body: &[u8], step: &mut Step) -> Result<bool> {
        if self.has_reply_rule(12281) {
            return Ok(false);
        }
        let Some(owner) = self.player_visit.as_ref().map(|visit| visit.0) else {
            return Ok(false);
        };
        let Some((store, account_id)) = self.signed_in() else {
            return Ok(false);
        };
        let request = crate::storage::help::BoatRequest::decode(body)?;
        let (pending, response) = store.request_boat_help(account_id, owner, request)?;
        let command = pending.as_ref().map(|pending| pending.command.clone());
        self.pending_help.extend(pending);
        for out in command.into_iter().chain(response) {
            self.reply(step, &out)?;
        }
        Ok(true)
    }

    /// Returns whether the message was handled.
    fn newspaper(&mut self, body: &[u8], step: &mut Step) -> Result<bool> {
        if !self.config.account_home || self.has_reply_rule(NewspaperRequest::TYPE) {
            return Ok(false);
        }
        let Some((store, account_id)) = self.signed_in() else {
            return Ok(false);
        };
        match NewspaperRequest::from_bytes(body) {
            Ok(request) => {
                let paper = store.newspaper(account_id, request.capacity as usize)?;
                self.reply(step, &Outgoing::new(&paper))?;
            }
            Err(error) => {
                tracing::debug!(%error, "invalid newspaper request");
                telemetry::message_failed("malformed", format_args!("{error:#}"));
            }
        }
        Ok(true)
    }
}

fn log_friend_report(kind: u16, body: &[u8]) {
    match FriendIdReport::decode(kind, body) {
        Ok(FriendIdReport::WithLanguage { ids, language }) => {
            tracing::debug!(
                friend_count = ids.len(),
                ?language,
                "decoded friend ID request"
            );
        }
        Ok(FriendIdReport::WithFlag {
            ids,
            flag,
            trailing_id,
        }) => {
            tracing::debug!(
                friend_count = ids.len(),
                flag,
                trailing_id,
                "decoded friend ID report"
            );
        }
        Err(error) => {
            tracing::debug!(%error, "friend ID report differs from captured layout");
            telemetry::message_failed("malformed", format_args!("{error:#}"));
        }
    }
}
