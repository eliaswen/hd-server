//! Saved relationships between accounts.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const MAX_FRIENDS: usize = 250;
pub(crate) const MAX_REQUESTS: usize = 50;
pub(crate) const MAX_FOLLOWING: usize = 10;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct State {
    pub players: BTreeMap<u64, Player>,
    pub banned_players: BTreeSet<u64>,
    pub boards: BTreeMap<u64, super::request_board::Board>,
    pub report_limits: BTreeMap<u64, (u64, u32)>,
    pub derby: super::derby::State,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Player {
    pub friends: BTreeSet<u64>,
    pub requests: BTreeMap<u64, u64>,
    pub blocks: BTreeMap<u64, u32>,
    pub hidden: BTreeSet<u64>,
    pub following: BTreeSet<u64>,
    pub likes: BTreeSet<u64>,
    pub refuse_requests: bool,
}

impl State {
    pub(crate) fn is_empty(&self) -> bool {
        self.players.is_empty() && self.banned_players.is_empty() && self.boards.is_empty()
            && self.report_limits.is_empty() && self.derby == Default::default()
    }

    pub(crate) fn player_mut(&mut self, id: u64) -> &mut Player {
        self.players.entry(id).or_default()
    }

    pub(crate) fn relationship(&self, player: u64, other: u64) -> (u32, u32) {
        if let Some(own) = self.players.get(&player) {
            if let Some(&time) = own.blocks.get(&other) {
                return (6, time);
            }
            if own.friends.contains(&other) {
                return (4, 0);
            }
            if own.requests.contains_key(&other) {
                return (2, 0);
            }
        }
        if self.players.get(&other).is_some_and(|peer| peer.requests.contains_key(&player)) {
            return (3, 0);
        }
        (0, 0)
    }

    pub(crate) fn send_failure(&self, player: u64, other: u64) -> Option<u32> {
        let empty = Player::default();
        let own = self.players.get(&player).unwrap_or(&empty);
        let peer = self.players.get(&other).unwrap_or(&empty);
        [
            (player == other, 4),
            (self.banned_players.contains(&player) || self.banned_players.contains(&other), 3),
            (own.blocks.contains_key(&other), 9),
            (peer.blocks.contains_key(&player), 12),
            (own.friends.contains(&other), 10),
            (own.requests.contains_key(&other), 11),
            (peer.requests.contains_key(&player), 5),
            (peer.refuse_requests, 13),
            (own.friends.len() >= MAX_FRIENDS, 7),
            (peer.friends.len() >= MAX_FRIENDS, 8),
            (own.requests.len() >= MAX_REQUESTS, 1),
            (self.players.values().filter(|p| p.requests.contains_key(&other)).count() >= MAX_REQUESTS, 2),
        ].into_iter().find_map(|(condition, code)| condition.then_some(code))
    }

    pub(crate) fn remove(&mut self, player: u64, other: u64) {
        for (actor, target) in [(player, other), (other, player)] {
            if let Some(own) = self.players.get_mut(&actor) {
                own.friends.remove(&target);
                own.requests.remove(&target);
                own.hidden.remove(&target);
            }
        }
    }

    pub(crate) fn followers(&self, player: u64) -> impl Iterator<Item = u64> + '_ {
        self.players.iter().filter_map(move |(&id, data)| data.following.contains(&player).then_some(id))
    }
}

const TAG_ALPHABET: &[u8] = b"0289PYLQGRJCUV";

pub(crate) fn tag(id: u64) -> Option<String> {
    let high = id >> 32;
    if high >= 256 {
        return None;
    }
    let mut value = u64::from(id as u32) * 256 + high;
    let mut digits = Vec::new();
    loop {
        digits.push(TAG_ALPHABET[(value % 14) as usize]);
        value /= 14;
        if value == 0 { break; }
    }
    let mut tag = String::from("#");
    tag.extend(digits.into_iter().rev().map(char::from));
    Some(tag)
}

#[cfg(test)]
fn parse_tag(text: &str) -> Option<u64> {
    let digits = text.strip_prefix('#')?;
    if !(1..=13).contains(&digits.len()) {
        return None;
    }
    let value = digits.bytes().try_fold(0u64, |value, digit| {
        let digit = match digit.to_ascii_uppercase() { b'O' => b'0', other => other };
        let index = TAG_ALPHABET.iter().position(|&known| known == digit)?;
        value.checked_mul(14)?.checked_add(index as u64)
    })?;
    let low = u32::try_from(value / 256).ok()?;
    Some((value % 256) << 32 | u64::from(low))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn player_tags_match_the_client_format_and_round_trip() {
        for (id, text) in [(1, "#2PP"), (16, "#2LUG"), (18, "#2RQ8")] {
            assert_eq!(tag(id).as_deref(), Some(text));
            assert_eq!(parse_tag(text), Some(id));
        }
        for id in [0, 0x7f_0123_4567, 0xff_ffff_ffff] {
            assert_eq!(parse_tag(&tag(id).unwrap()), Some(id));
        }
        assert_eq!(parse_tag("#o"), Some(0));
        assert_eq!(parse_tag("#2pp"), Some(1));
        assert_eq!(parse_tag("#VVVVVVVVVVVVV"), None);
    }
}
