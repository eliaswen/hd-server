//! Connected sessions and message delivery to them.
use super::Store;
use crate::{game::neighborhood::Neighborhood, net::session::Outgoing, protocol::neighborhood as wire};
use std::{collections::BTreeMap, sync::Arc};
use tokio::sync::mpsc;

#[derive(Default)]
pub(in crate::storage) struct Hub {
    pub(super) next: u64,
    pub(super) sessions: BTreeMap<u64, BTreeMap<u64, mpsc::Sender<Outgoing>>>,
    farms: BTreeMap<(u64, u64), u64>,
}

impl Hub {
    pub(in crate::storage) fn send(&mut self, player: u64, message: Outgoing) {
        if let Some(sessions) = self.sessions.get_mut(&player) {
            // A stalled connection is disconnected when its channel closes.
            sessions.retain(|_, sender| sender.try_send(message.clone()).is_ok());
        }
    }
    pub(in crate::storage) fn farm_owner_is_home(&self, farm: u64) -> bool {
        self.farms.iter().any(|(&(player, token), &current)| {
            player == farm && current == farm && self.sessions.get(&player).is_some_and(|s| s.contains_key(&token))
        })
    }

    pub(in crate::storage) fn send_farm_owner(&mut self, farm: u64, message: Outgoing) {
        for (&(player, token), &current) in &self.farms {
            if current == farm && player == farm
                && let Some(sessions) = self.sessions.get_mut(&player)
                && let Some(sender) = sessions.get(&token)
                && sender.try_send(message.clone()).is_err()
            {
                sessions.remove(&token);
            }
        }
    }

    pub(in crate::storage) fn send_to_farm(&mut self, farm: u64, skip_owner: bool, except: u64, message: Outgoing) {
        for (&(player, token), &current) in &self.farms {
            if current == farm && player != except && (!skip_owner || player != farm)
                && let Some(sessions) = self.sessions.get_mut(&player)
                && let Some(sender) = sessions.get(&token)
                && sender.try_send(message.clone()).is_err()
            {
                sessions.remove(&token);
            }
        }
    }

    pub(in crate::storage) fn online(&self, player: u64) -> bool {
        self.sessions.get(&player).is_some_and(|s| !s.is_empty())
    }
    pub(super) fn online_update(&mut self, group: &Neighborhood) {
        let count = group.members.keys().filter(|&&id| self.online(id)).count() as u32;
        for &id in group.members.keys() {
            self.send(id, wire::value(26973, count));
        }
    }
}

pub(crate) struct Subscription {
    pub(super) store: Arc<Store>,
    pub(super) player: u64,
    pub(super) token: u64,
    pub receiver: mpsc::Receiver<Outgoing>,
}

impl Subscription {
    pub(crate) fn watch_farm(&self, farm: Option<u64>) {
        let mut hub = self.store.neighborhood_hub.lock().unwrap();
        let key = (self.player, self.token);
        if let Some(farm) = farm {
            hub.farms.insert(key, farm);
        } else {
            hub.farms.remove(&key);
        }
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.watch_farm(None);
        if let Err(error) = self.store.unsubscribe_neighborhood(self.player, self.token) {
            tracing::warn!(%error, "neighborhood disconnect notification failed");
        }
    }
}
