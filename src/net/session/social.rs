//! Neighborhood requests, live updates and the avatar's membership.
use super::*;
use crate::protocol::neighborhood::{self, Request};

impl Session<'_> {
    pub(super) fn register_social(&mut self) -> Result<()> {
        if let Some((store, account)) = self.config.accounts.as_ref().zip(self.account.as_ref()) {
            self.social = Some(store.subscribe_neighborhood(
                account.id,
                self.delivered_neighborhood.as_ref().map(|n| n.id),
            )?);
            if matches!(self.mode, Some(1 | 4 | 6))
                && let Some(social) = &self.social
            {
                social.watch_farm(Some(account.id));
            }
            self.neighborhood_kicks.clear();
        }
        Ok(())
    }

    pub(crate) async fn next_social(&mut self) -> Option<Outgoing> {
        match self.social.as_mut() {
            Some(social) => social.receiver.recv().await,
            None => std::future::pending().await,
        }
    }

    pub(crate) fn seal_social(&mut self, out: &Outgoing) -> Result<(Record, Frame)> {
        if let Some((_, home, _)) = &mut self.player_visit {
            update_visit_stand(home, out);
        }
        match &mut self.state {
            State::Established { tx, sent, .. } => {
                *sent += 1;
                Ok(seal(tx, out))
            }
            _ => bail!("neighborhood update before login"),
        }
    }
    /// Follows membership changes a turn echoes, then delivers queued updates.
    pub(super) fn sync_social(&mut self, frame: &Frame, step: &mut Step) -> Result<()> {
        if frame.msg_type == 11292 && self.social.is_some() {
            if step.records.first().and_then(|r| EndClientTurn::parse(&r.body))
                .is_some_and(|turn| turn.decoded.iter().any(|c| matches!(c.command_type(), 134 | 135)))
            {
                self.membership_echoed = true;
            }
            if self.mode == Some(1) && self.config.account_home
                && let Some((store, account_id)) = self.signed_in()
            {
                let current = store.neighborhood_avatar(account_id)?;
                let same_id = current.as_ref().map(|n| n.id) == self.delivered_neighborhood.as_ref().map(|n| n.id);
                if current != self.delivered_neighborhood && (same_id || self.membership_echoed) {
                    // A join command updates the client ID only. Deliver the updated
                    // avatar once the client echoes it, using the authoritative home.
                    let (record, reply) = self.seal_deferred(&Outgoing::new(&OwnHomeData::default()))?;
                    step.records.push(record);
                    step.replies.push(reply);
                    self.count_sent();
                }
            }
        }
        if step.account_home_delivered {
            self.register_social()?;
        }
        if let Some(social) = &self.social {
            let farm = match self.mode {
                Some(1 | 4 | 6) => self.account.as_ref().map(|account| account.id),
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
            Ok(Some(request)) => match store.neighborhood_request(account_id, request) {
                Ok(replies) => {
                    for out in replies {
                        self.reply(step, &out)?;
                    }
                }
                Err(error) => {
                    tracing::warn!(account_id, %error, "neighborhood request rejected");
                    if kind == 11362 {
                        self.reply(step, &neighborhood::value(21876, 1))?;
                    }
                }
            },
            Ok(None) => return Ok(false),
            Err(error) => tracing::warn!(%error, "malformed neighborhood request"),
        }
        Ok(true)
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
                }
            }
        }
    }
}
