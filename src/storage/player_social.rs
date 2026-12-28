//! Account social requests are serialized with farm and neighborhood changes.
use super::{Backend, Store};
use crate::{
    game::player_social::{MAX_FOLLOWING, MAX_FRIENDS, Player, State},
    net::session::Outgoing,
    protocol::{messages::{FriendEntry, FriendList}, player_social::{self as wire, Request}},
};
use anyhow::{Result, ensure};
use std::collections::BTreeSet;

#[cfg(test)]
pub(super) mod tests;

const FOLLOWERS_PER_PAGE: usize = 50;

fn entry(backend: &dyn Backend, id: u64, state: u32, blocked: u32) -> Result<FriendEntry> {
    let (name, level) = backend.player_identity(id)?;
    Ok(FriendEntry {
        id,
        name: name.unwrap_or_else(|| crate::game::player_social::tag(id)
            .map_or_else(|| format!("Farm {id}"), |tag| format!("Farm {tag}"))),
        facebook_id: None,
        gamecenter_id: None,
        values: [level, 0, state, blocked],
    })
}

struct Transaction<'a> {
    backend: &'a dyn Backend,
    state: &'a mut State,
    player: u64,
    replies: Vec<Outgoing>,
    pushes: Vec<(u64, Outgoing)>,
}

impl Transaction<'_> {
    fn run(&mut self, request: Request, cursor: &mut Option<u64>) -> Result<()> {
        let own_id = self.player;
        // The client asks for the following list when the friends bar opens, and
        // for the Friend Book only when that opens. Without the book, the bar
        // shows no in-game friends.
        if matches!(request, Request::Following)
            && self.state.players.keys().any(|&id| self.state.relationship(own_id, id).0 != 0)
        {
            self.run(Request::Book, cursor)?;
        }
        let empty = Player::default();
        let own = self.state.players.get(&own_id).unwrap_or(&empty);
        let reply = match request {
            Request::Book => {
                let rows = self.state.players.keys()
                    .filter_map(|&id| {
                        let (state, time) = self.state.relationship(own_id, id);
                        (state != 0).then(|| entry(self.backend, id, state, time))
                    })
                    .collect::<Result<Vec<_>>>()?;
                self.replies.push(wire::accepts(!own.refuse_requests));
                self.replies.push(wire::book(&rows));
                for &id in &own.hidden {
                    self.replies.push(wire::update(&entry(self.backend, id, 7, 0)?));
                }
                return Ok(());
            }
            Request::Search(id) => {
                let found = self.backend.account(id)?
                    .map(|_| {
                        let (state, time) = self.state.relationship(own_id, id);
                        entry(self.backend, id, state, time)
                    }).transpose()?;
                wire::search(found.as_ref())
            }
            Request::Send(id) => return self.send(id),
            Request::Accept(id) => return self.accept(id),
            Request::Remove(id) => {
                if matches!(self.state.relationship(own_id, id).0, 2..=4) {
                    self.state.remove(own_id, id);
                    self.update(id, 8, 0)?;
                    self.peer_update(id, 8)?;
                }
                return Ok(());
            }
            Request::Block(id) => {
                if id == own_id || self.backend.account(id)?.is_none() {
                    return Ok(());
                }
                let timestamp = self.state.player_mut(own_id).blocks.get(&id).copied()
                    .unwrap_or_else(|| (crate::replay::now_ms() / 1000).min(i32::MAX as u64) as u32);
                self.state.remove(own_id, id);
                self.state.player_mut(own_id).following.remove(&id);
                self.state.player_mut(id).following.remove(&own_id);
                self.state.player_mut(own_id).blocks.insert(id, timestamp);
                self.update(id, 6, timestamp)?;
                if !self.state.players[&id].blocks.contains_key(&own_id) {
                    self.peer_update(id, 8)?;
                }
                return Ok(());
            }
            Request::Unblock(id) => {
                if self.state.player_mut(own_id).blocks.remove(&id).is_some() {
                    self.update(id, 9, 0)?;
                }
                return Ok(());
            }
            Request::Hide(id, hidden) => {
                if own.friends.contains(&id) || own.following.contains(&id) {
                    let hidden_ids = &mut self.state.player_mut(own_id).hidden;
                    if hidden {
                        hidden_ids.insert(id);
                    } else {
                        hidden_ids.remove(&id);
                    }
                    self.update(id, if hidden { 7 } else { 10 }, 0)?;
                }
                return Ok(());
            }
            Request::SetAccepts(id, accepts) => {
                ensure!(id == own_id, "friend settings belong to a different account");
                self.state.player_mut(own_id).refuse_requests = !accepts;
                return Ok(());
            }
            Request::Following => {
                let entries = own.following.iter().filter(|id| !own.hidden.contains(id))
                    .map(|&id| entry(self.backend, id, 0, 0))
                    .collect::<Result<_>>()?;
                Outgoing::new(&FriendList(entries))
            }
            Request::Followers => {
                let ids: Vec<_> = self.state.followers(own_id)
                    .filter(|&id| cursor.is_none_or(|last| id > last))
                    .take(FOLLOWERS_PER_PAGE + 1)
                    .collect();
                let more = ids.len() > FOLLOWERS_PER_PAGE;
                let rows = ids.iter().take(FOLLOWERS_PER_PAGE)
                    .map(|&id| entry(self.backend, id, 0, 0))
                    .collect::<Result<Vec<_>>>()?;
                *cursor = more.then(|| ids[FOLLOWERS_PER_PAGE - 1]);
                wire::followers(more, &rows)
            }
            Request::Follow(id) => {
                if id == own_id || self.backend.account(id)?.is_none() {
                    return Ok(());
                }
                let peer_blocks = self.state.players.get(&id).is_some_and(|peer| peer.blocks.contains_key(&own_id));
                let code = if peer_blocks {
                    3
                } else if own.blocks.contains_key(&id)
                    || (!own.following.contains(&id) && own.following.len() >= MAX_FOLLOWING)
                {
                    2
                } else {
                    self.state.player_mut(own_id).following.insert(id);
                    1
                };
                wire::follow_result(code, 1, &entry(self.backend, id, 0, 0)?)
            }
            Request::Unfollow(id) | Request::RemoveFollower(id) => {
                if self.backend.account(id)?.is_none() {
                    return Ok(());
                }
                let remove_follower = matches!(request, Request::RemoveFollower(_));
                let (from, to, op) = if remove_follower { (id, own_id, 4) } else { (own_id, id, 2) };
                self.state.player_mut(from).following.remove(&to);
                wire::follow_result(1, op, &entry(self.backend, id, 0, 0)?)
            }
            Request::FollowerCount(farm) => {
                wire::result(20247, farm, self.state.followers(farm).count() as u32)
            }
            Request::LikeStatus(farm, actor) => {
                ensure!(actor == own_id, "like status belongs to a different account");
                wire::like_status(farm, actor, own.likes.contains(&farm))
            }
            Request::Like(farm) => {
                if farm != own_id && self.backend.account(farm)?.is_some() {
                    self.state.player_mut(own_id).likes.insert(farm);
                }
                return Ok(());
            }
            Request::LikeCount(farm) => {
                let count = self.state.players.values().filter(|p| p.likes.contains(&farm)).count();
                wire::result(29545, farm, count as u32)
            }
            Request::Names(ids) => {
                let mut entries = Vec::new();
                for id in ids.into_iter().collect::<BTreeSet<_>>() {
                    if self.backend.account(id)?.is_some() {
                        entries.push(entry(self.backend, id, 0, 0)?);
                    }
                }
                wire::names(&entries)
            }
            Request::BoatLeaderboard { friends } => {
                let ids = if friends {
                    own.friends.iter().copied().chain([own_id]).collect()
                } else {
                    self.backend.accounts()?.into_iter().map(|account| account.id).collect()
                };
                let rows = self.boat_rows(ids)?;
                wire::boat_leaderboard(friends, &rows)
            }
        };
        self.replies.push(reply);
        Ok(())
    }

    fn send(&mut self, id: u64) -> Result<()> {
        let failure = if self.backend.account(id)?.is_none() {
            Some(5)
        } else {
            self.state.send_failure(self.player, id)
        };
        if let Some(code) = failure {
            self.replies.push(wire::result(25045, id, code));
        } else {
            self.state.player_mut(self.player).requests.insert(id, crate::replay::now_ms());
            self.update(id, 2, 0)?;
            self.peer_update(id, 3)?;
        }
        Ok(())
    }

    fn accept(&mut self, id: u64) -> Result<()> {
        let requester = self.state.players.get(&id);
        let own = self.state.players.get(&self.player);
        let failure = if self.state.banned_players.contains(&self.player) || self.state.banned_players.contains(&id) {
            Some(1)
        } else if own.is_some_and(|own| own.friends.len() >= MAX_FRIENDS) {
            Some(2)
        } else if !requester.is_some_and(|peer| {
            peer.requests.contains_key(&self.player) && peer.friends.len() < MAX_FRIENDS
        }) {
            Some(0)
        } else {
            None
        };
        if let Some(code) = failure {
            self.replies.push(wire::result(29258, id, code));
        } else {
            self.state.remove(self.player, id);
            self.state.player_mut(self.player).friends.insert(id);
            self.state.player_mut(id).friends.insert(self.player);
            self.update(id, 4, 0)?;
            self.peer_update(id, 4)?;
        }
        Ok(())
    }

    fn update(&mut self, id: u64, state: u32, time: u32) -> Result<()> {
        self.replies.push(wire::update(&entry(self.backend, id, state, time)?));
        Ok(())
    }

    fn peer_update(&mut self, recipient: u64, state: u32) -> Result<()> {
        self.pushes.push((recipient, wire::update(&entry(self.backend, self.player, state, 0)?)));
        Ok(())
    }

    fn boat_rows(&self, ids: Vec<u64>) -> Result<Vec<(FriendEntry, u32)>> {
        let mut rows = Vec::new();
        for id in ids {
            let farm = self.backend.load_farm(id)?;
            let points = farm.player.stats.get(&1900073).copied().unwrap_or_default()
                .saturating_add(farm.player.stats.get(&1900074).copied().unwrap_or_default())
                .min(i32::MAX as u32);
            rows.push((entry(self.backend, id, 0, 0)?, points));
        }
        rows.sort_by_key(|(entry, points)| (std::cmp::Reverse(*points), entry.id));
        Ok(rows)
    }
}

impl Store {
    pub(crate) fn player_social_request(
        &self,
        player: u64,
        request: Request,
        cursor: &mut Option<u64>,
    ) -> Result<Vec<Outgoing>> {
        let mut backend = self.lock()?;
        let previous = backend.load_neighborhoods()?;
        let mut next = previous.clone();
        let mut tx = Transaction {
            backend: &**backend,
            state: &mut next.player_social,
            player,
            replies: Vec::new(),
            pushes: Vec::new(),
        };
        tx.run(request, cursor)?;
        let Transaction { replies, pushes, .. } = tx;
        if next.player_social != previous.player_social {
            backend.save_neighborhoods(&previous, &next)?;
        }
        if !pushes.is_empty() {
            let mut hub = self.neighborhood_hub.lock().unwrap();
            for (recipient, out) in pushes {
                hub.send(recipient, out);
            }
        }
        Ok(replies)
    }
}
