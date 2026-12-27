//! Neighborhood request transactions: dispatch, commit and delivery.
use super::membership::*;
use crate::{
    game::neighborhood::*,
    net::session::Outgoing,
    protocol::neighborhood::{self as wire, Request},
    storage::{Backend, Store, model::Counter},
};
use anyhow::Result;

/// One request's working state. Nothing is stored or sent until it succeeds.
pub(super) struct Transaction<'a> {
    pub(super) backend: &'a dyn Backend,
    pub(super) state: Neighborhoods,
    pub(super) player: u64,
    pub(super) actor: Member,
    /// The player's neighborhood before the request.
    pub(super) membership: Option<u64>,
    pub(super) now: u64,
    /// Replies to the requesting session.
    pub(super) direct: Vec<Outgoing>,
    /// Messages for every session of a player.
    pub(super) deliveries: Deliveries,
    /// The creation fee, saved together with a new neighborhood.
    pub(super) creation: Option<Vec<(Counter, i64)>>,
}

impl Transaction<'_> {
    fn run(&mut self, request: Request) -> Result<()> {
        match request {
            Request::Create(settings) => self.create(settings),
            Request::Join(group) => self.join(group),
            Request::RequestJoin(group, text) => self.request_join(group, text),
            Request::Respond(target, accept) => self.respond(target, accept),
            Request::Invite(target) => self.invite(target),
            Request::Accept(entry_id) => self.answer_invitation(entry_id, true),
            Request::Decline(entry_id) => self.answer_invitation(entry_id, false),
            Request::Edit(settings) => self.edit(settings),
            Request::Role(role, target) => self.change_role(role, target),
            Request::Leave => self.leave(),
            Request::Kick(target) => self.kick(target),
            Request::Search(query, filters) => self.search(query, filters),
            Request::DefaultSearch(friends, language) => self.recommend(friends, language),
            Request::Chat(text) => self.post(text, false),
            Request::Notice(text) => self.post(text, true),
            Request::Delete(entry) => self.delete_notice(entry),
            Request::Seen(ids) => self.mark_seen(ids),
            Request::Report(target, entry, reason) => self.report(target, entry, reason),
            Request::Refresh(id) => {
                if let Some(n) = self.state.groups.get(&id) {
                    self.direct.push(wire::update(n, &self.state.player_social.derby));
                }
                Ok(())
            }
            Request::Board => self.request_board(),
            Request::Donate(_) => anyhow::bail!("donation requires an active donor session"),
            Request::TradingStats => {
                let group = self.membership.ok_or_else(|| anyhow::anyhow!("no neighborhood"))?;
                self.direct.push(crate::storage::request_board::trading_stats(self.backend, &self.state, group)?);
                Ok(())
            }
        }
    }
}

impl Store {
    pub(crate) fn neighborhood_request(
        &self,
        player: u64,
        request: Request,
    ) -> Result<Vec<Outgoing>> {
        let mut backend = self.lock()?;
        let previous = backend.load_neighborhoods()?;
        let state = previous.clone();
        let now = crate::replay::now_ms();
        let actor = account_member(&**backend, player, MEMBER, now)?;
        let membership = state.membership_id(player);
        let mut transaction = Transaction {
            backend: &**backend,
            state,
            player,
            actor,
            membership,
            now,
            direct: Vec::new(),
            deliveries: Vec::new(),
            creation: None,
        };
        transaction.run(request)?;
        let Transaction { mut state, direct, mut deliveries, creation, .. } = transaction;
        state.player_social.boards.retain(|group, _| state.groups.contains_key(group));
        state.player_social.derby.groups.retain(|group, _| state.groups.contains_key(group));
        let mut avatar_updates = Vec::new();
        for n in state.groups.values() {
            if let Some(old) = previous.groups.get(&n.id).filter(|old| {
                old.settings.badge != n.settings.badge || old.members != n.members
            }) {
                let badge_changed = old.settings.badge != n.settings.badge;
                for (&id, member) in &n.members {
                    if let Some(prior) = old.members.get(&id) {
                        let role_changed = prior.role != member.role;
                        if badge_changed || role_changed {
                            avatar_updates.push((id, avatar(&state, id).unwrap(), badge_changed, role_changed));
                        }
                    }
                }
            }
        }
        for (id, avatar, badge_changed, role_changed) in avatar_updates {
            if badge_changed {
                deliveries.push((id, wire::badge_command(&avatar, command_id(state.allocate()?))));
            }
            if role_changed {
                deliveries.push((id, wire::role_command(&avatar, command_id(state.allocate()?))));
            }
        }
        if let Some(changes) = creation {
            backend.save_neighborhood_creation(&previous, &state, player, &changes)?;
        } else if state != previous {
            backend.save_neighborhoods(&previous, &state)?;
        }
        let mut hub = self.neighborhood_hub.lock().unwrap();
        for (target, message) in deliveries {
            hub.send(target, message);
        }
        // Membership changes also update each affected group's online count.
        for n in state.groups.values() {
            if previous
                .groups
                .get(&n.id)
                .is_none_or(|old| old.members != n.members)
            {
                hub.online_update(n);
            }
        }
        Ok(direct)
    }
}
