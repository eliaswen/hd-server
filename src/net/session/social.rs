//! Neighborhood requests, live updates and the avatar's membership.
use super::*;
use crate::protocol::neighborhood::{self, Request};

impl Session<'_> {
    pub(super) fn register_social(&mut self) -> Result<()> {
        if let Some((store, account)) = self.config.accounts.as_ref().zip(self.account.as_ref()) {
            self.social = Some(store.subscribe_neighborhood(
                account.id,
                self.delivered_neighborhood.as_ref(),
            )?);
            if self.mode == Some(1)
                && let Some(social) = &self.social
            {
                social.watch_farm(Some(account.id));
            }
            self.neighborhood_kicks.clear();
        }
        Ok(())
    }

    pub(crate) fn seal_social(&mut self, out: &Outgoing) -> Result<(Record, Frame)> {
        if let Some((owner, home, replay)) = &mut self.player_visit {
            update_visit_stand(home, out);
            use crate::protocol::messages::FruitTreeRevived;
            if out.msg_type == FruitTreeRevived::TYPE {
                let revival = FruitTreeRevived::from_bytes(&out.body)?;
                if revival.owner == *owner {
                    replay.revive_visited_tree(revival.help_id, revival.helper)?;
                }
            }
        }
        let out = self.versioned_notice(out);
        match &mut self.state {
            State::Established { tx, sent, .. } => {
                *sent += 1;
                Ok(seal(tx, &out))
            }
            _ => bail!("neighborhood update before login"),
        }
    }
    /// Follows membership changes a turn echoes, then delivers queued updates.
    pub(super) fn sync_social(&mut self, frame: &Frame, step: &mut Step) -> Result<()> {
        if frame.msg_type == 11292 && self.social.is_some() && self.mode == Some(1)
            && let Some(turn) = step.records.first().and_then(|r| EndClientTurn::parse(&r.body))
        {
            for command in turn.decoded {
                if let TurnCommand::Schema { command_type: 134..=137, raw, .. } = command {
                    neighborhood::apply_avatar_echo(&mut self.delivered_neighborhood, &raw)?;
                }
            }
        }
        if step.account_home_delivered {
            self.register_social()?;
        }
        if let Some(social) = &self.social {
            let farm = match self.mode {
                Some(1) => self.account.as_ref().map(|account| account.id),
                Some(2) => self.player_visit.as_ref().map(|visit| visit.0),
                _ => None,
            };
            social.watch_farm(farm);
        }
        while let Some(out) = self.social.as_mut().and_then(|s| s.receiver.try_recv().ok()) {
            let (record, reply) = self.seal_social(&out)?;
            step.records.push(record);
            step.replies.push(reply);
        }
        Ok(())
    }

    pub(super) fn player_social_message(&mut self, kind: u16, body: &[u8], step: &mut Step) -> Result<bool> {
        use crate::protocol::player_social::Request;

        if !self.config.account_home || self.social.is_none() {
            return Ok(false);
        }
        // Keep configured sandbox replies. The default empty following reply
        // is the fallback for sessions with no stored account.
        if self.has_reply_rule(kind) && (kind != 19838
            || self.config.replies.iter().filter(|(trigger, _)| *trigger == kind).any(|(_, replies)| {
                replies.as_slice() != [Outgoing::new(&crate::protocol::messages::EmptyFriendList)]
            }))
        {
            // The development friends replace the following list only.
            if kind == 19838 && self.config.dev_friends && let Some((store, account)) = self.signed_in() {
                let replies = store.player_social_request(account, Request::Following, &mut self.follower_cursor)?;
                for out in replies.iter().filter(|out| out.msg_type != 26656) {
                    self.reply(step, out)?;
                }
            }
            return Ok(false);
        }
        let Some((store, account)) = self.signed_in() else {
            return Ok(false);
        };
        if kind == 12575 {
            let mut reader = crate::protocol::stream::Reader::new(body);
            if reader.bool().and_then(|_| reader.finish()).is_ok() {
                self.reply(step, &store.letters(account)?)?;
            }
            return Ok(true);
        }
        match crate::protocol::derby::Request::decode(kind, body) {
            Ok(Some(request)) => {
                let request = request.with_identity(self.client_account_id(account), account);
                match store.derby_request(account, request) {
                    Ok(replies) => {
                        for out in replies { self.reply(step, &out)?; }
                    }
                    Err(error) => {
                        tracing::debug!(kind, account, %error, "Derby request rejected");
                        telemetry::message_failed("rejected", format_args!("{error:#}"));
                    }
                }
                return Ok(true);
            }
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(kind, %error, "malformed Derby request");
                telemetry::message_failed("malformed", format_args!("{error:#}"));
                return Ok(true);
            }
        }
        let request = match Request::decode(kind, body) {
            Ok(Some(request)) => request,
            Ok(None) => return Ok(false),
            Err(error) => {
                tracing::warn!(kind, %error, "malformed player social request");
                telemetry::message_failed("malformed", format_args!("{error:#}"));
                return Ok(true);
            }
        };
        let client_id = self.client_account_id(account);
        let request = match request {
            Request::SetAccepts(id, accepts) if id == client_id => Request::SetAccepts(account, accepts),
            Request::LikeStatus(farm, actor) if actor == client_id => Request::LikeStatus(farm, account),
            other => other,
        };
        match store.player_social_request(account, request, &mut self.follower_cursor) {
            Ok(replies) => {
                for mut out in replies {
                    if out.msg_type == 20316 {
                        out.body[8..16].copy_from_slice(&client_id.to_be_bytes());
                    }
                    self.reply(step, &out)?;
                }
            }
            Err(error) => {
                tracing::warn!(kind, account, %error, "player social request failed");
                telemetry::message_failed("rejected", format_args!("{error:#}"));
            }
        }
        Ok(true)
    }

    /// Handles neighborhood requests, including kicks queued in a turn.
    /// Returns whether the message needs no further handling.
    pub(super) fn neighborhood_message(&mut self, kind: u16, body: &[u8], step: &mut Step) -> Result<bool> {
        if !self.config.account_home || self.social.is_none() {
            return Ok(false);
        }
        let Some((store, account_id)) = self.signed_in() else {
            return Ok(false);
        };
        if kind == 11292 && self.mode == Some(1) {
            self.kick_members(store, account_id, body);
            return Ok(false);
        }
        if self.has_reply_rule(kind) {
            return Ok(false);
        }
        match Request::decode(kind, body) {
            Ok(Some(Request::Donate(mut request))) => {
                if self.mode.is_some() && request.donor == self.client_account_id(account_id) {
                    request.donor = account_id;
                    self.try_donation(store, account_id, request, true, step)?;
                }
            }
            Ok(Some(request)) => match store.neighborhood_request(account_id, request) {
                Ok(replies) => {
                    for out in replies {
                        self.reply(step, &out)?;
                    }
                }
                Err(error) => {
                    tracing::warn!(account_id, %error, "neighborhood request rejected");
                    telemetry::message_failed("rejected", format_args!("{error:#}"));
                    if kind == 11362 {
                        self.reply(step, &neighborhood::value(21876, 1))?;
                    }
                }
            },
            Ok(None) => return Ok(false),
            Err(error) => {
                tracing::warn!(%error, "malformed neighborhood request");
                telemetry::message_failed("malformed", format_args!("{error:#}"));
            }
        }
        Ok(true)
    }

    pub(super) fn try_donation(
        &mut self,
        store: &Store,
        account: u64,
        request: neighborhood::DonationRequest,
        allow_defer: bool,
        step: &mut Step,
    ) -> Result<()> {
        use crate::storage::request_board::DonationStart;

        match store.start_donation(account, request) {
            Ok(DonationStart::Ready(pending)) => {
                self.reply(step, &pending.command)?;
                self.pending_donation = Some(pending);
            }
            Ok(DonationStart::WaitingForStock) if allow_defer => self.deferred_donation = Some(request),
            Ok(DonationStart::WaitingForStock) => {}
            Ok(DonationStart::AlreadyReserved) => {}
            Err(error) => {
                tracing::debug!(account, %error, "donation rejected");
                telemetry::message_failed("rejected", format_args!("{error:#}"));
            }
        }
        Ok(())
    }

    /// Command 138 kicks a member. A repeated turn is applied only once.
    fn kick_members(&mut self, store: &Store, account_id: u64, body: &[u8]) {
        let Some(turn) = EndClientTurn::parse(body)
            .filter(|turn| turn.decoded.iter().any(|c| c.command_type() == 138))
        else {
            return;
        };
        let hash = crypto::nonce(&[body]);
        if self.neighborhood_kicks.contains(&hash) {
            return;
        }
        self.neighborhood_kicks.push_back(hash);
        if self.neighborhood_kicks.len() > 256 {
            self.neighborhood_kicks.pop_front();
        }
        for command in turn.decoded {
            if let TurnCommand::Schema { command_type: 138, fields, .. } = command
                && let Some(pair) = fields.first().and_then(serde_json::Value::as_array)
                && let (Some(high), Some(low)) = (
                    pair.first().and_then(serde_json::Value::as_u64),
                    pair.get(1).and_then(serde_json::Value::as_u64),
                )
            {
                let target = (high << 32) | low;
                if let Err(error) = store.neighborhood_request(account_id, Request::Kick(target)) {
                    tracing::warn!(%error, "neighborhood kick rejected");
                    telemetry::turn_failed(Some(138), "rejected", format_args!("{error:#}"), body);
                }
            }
        }
    }
}
