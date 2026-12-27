//! Neighborhood transactions share the account-store mutex. Session delivery
//! is queued only after the backend commits the state.
mod board_requests;
mod hub;
mod member_requests;
mod membership;
mod requests;
#[cfg(test)]
mod tests;

pub(crate) use hub::Subscription;
pub(super) use {hub::Hub, membership::avatar};

use super::Store;
use crate::{
    game::neighborhood::*,
    protocol::neighborhood::{self as wire, AvatarNeighborhood},
};
use anyhow::Result;
use membership::{account_member, command_id, visible_history};
use std::sync::Arc;
use tokio::sync::mpsc;

impl Store {
    pub(crate) fn refresh_neighborhood_profile(&self, player: u64) -> Result<()> {
        let mut backend = self.lock()?;
        let previous = backend.load_neighborhoods()?;
        let mut state = previous.clone();
        let Some(group) = state.membership_id(player) else {
            return Ok(());
        };
        let profile = account_member(&**backend, player, MEMBER, 0)?;
        let n = state.groups.get_mut(&group).unwrap();
        let m = n.members.get_mut(&player).unwrap();
        if m.name != profile.name || m.level != profile.level {
            m.name = profile.name;
            m.level = profile.level;
            backend.save_neighborhoods(&previous, &state)?;
            let n = &state.groups[&group];
            let mut hub = self.neighborhood_hub.lock().unwrap();
            for &id in n.members.keys() {
                hub.send(id, wire::update(n, &state.player_social.derby));
            }
        }
        Ok(())
    }

    pub(crate) fn neighborhood_avatar(&self, id: u64) -> Result<Option<AvatarNeighborhood>> {
        Ok(avatar(&self.lock()?.load_neighborhoods()?, id))
    }

    pub(crate) fn subscribe_neighborhood(
        self: &Arc<Self>,
        player: u64,
        delivered: Option<&AvatarNeighborhood>,
    ) -> Result<Subscription> {
        // Refresh stored member names and level from the authoritative account.
        self.refresh_neighborhood_profile(player)?;
        let derby_help = self.pending_derby_help(player)?;
        let mut backend = self.lock()?;
        let state = backend.load_neighborhoods()?;
        let mut hub = self.neighborhood_hub.lock().unwrap();
        hub.next += 1;
        let token = hub.next;
        let (sender, receiver) = mpsc::channel(256);
        let current = avatar(&state, player);
        let same_group = delivered.map(|n| n.id) == current.as_ref().map(|n| n.id);
        let mut sequence = state.next_id;
        let mut next_command = || -> Result<u32> {
            sequence = sequence.checked_add(1).ok_or_else(|| anyhow::anyhow!("neighborhood IDs exhausted"))?;
            Ok(command_id(sequence))
        };
        if !same_group {
            if let Some(old) = delivered {
                sender.try_send(wire::leave_command(old.id, next_command()?))?;
            }
            if let Some(new) = &current {
                sender.try_send(wire::join_command(new, false, next_command()?))?;
                if new.role != MEMBER {
                    sender.try_send(wire::role_command(new, next_command()?))?;
                }
            }
        } else if let Some((old, new)) = delivered.zip(current.as_ref()) {
            if old.badge != new.badge {
                sender.try_send(wire::badge_command(new, next_command()?))?;
            }
            if old.role != new.role {
                sender.try_send(wire::role_command(new, next_command()?))?;
            }
        }
        if sequence != state.next_id {
            let mut updated = state.clone();
            updated.next_id = sequence;
            backend.save_neighborhoods(&state, &updated)?;
        }
        if let Some(n) = state.membership(player) {
            sender.try_send(wire::update(n, &state.player_social.derby))?;
            for history in visible_history(n, player) {
                sender.try_send(history)?;
            }
        }
        if let Some(entries) = state.inbox.get(&player) {
            if !entries.is_empty() {
                sender.try_send(wire::inbox(entries))?;
            }
        }
        for out in derby_help {
            sender.try_send(out)?;
        }
        hub.sessions
            .entry(player)
            .or_default()
            .insert(token, sender);
        if let Some(n) = state.membership(player) {
            hub.online_update(n);
        }
        Ok(Subscription {
            store: self.clone(),
            player,
            token,
            receiver,
        })
    }

    fn unsubscribe_neighborhood(&self, player: u64, token: u64) -> Result<()> {
        let backend = self.lock()?;
        let state = backend.load_neighborhoods()?;
        let mut hub = self.neighborhood_hub.lock().unwrap();
        if let Some(s) = hub.sessions.get_mut(&player) {
            s.remove(&token);
        }
        if let Some(n) = state.membership(player) {
            hub.online_update(n);
        }
        Ok(())
    }
}
