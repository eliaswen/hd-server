//! Persistent neighborhood state. Membership is owned by the neighborhood,
//! and the avatar block is derived from it when a farm is delivered.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const MEMBER: u32 = 1;
pub(crate) const LEADER: u32 = 2;
pub(crate) const ELDER: u32 = 3;
pub(crate) const COLEADER: u32 = 4;
pub(crate) const MAX_MEMBERS: usize = 30;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Settings {
    pub name: String,
    pub motto: String,
    pub description: String,
    /// Background, pattern and symbol, each packed as `colour << 24 | data ID`.
    pub badge: [u32; 3],
    pub kind: u32,
    pub min_level: u32,
    pub flag: bool,
    pub language: String,
    #[serde(default)]
    pub tags: u64,
}
impl Settings {
    pub fn valid(&self) -> bool {
        (3..=25).contains(&self.name.trim().chars().count())
            && self.name.chars().count() <= 25
            && self.motto.chars().count() <= 80
            && self.description.chars().count() <= 160
            && self.kind <= 2
            && self.min_level <= 700
            && self.language.len() <= 16
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Member {
    pub name: String,
    pub role: u32,
    pub level: u32,
    pub joined_at: u64,
}
impl Member {
    pub fn manage(&self) -> bool {
        matches!(self.role, LEADER | COLEADER)
    }
    pub fn invite(&self) -> bool {
        self.role != MEMBER
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum StreamKind {
    Chat(String),
    Request(String),
    Event {
        kind: u32,
        other_id: u64,
        other_name: String,
    },
    Notice(String),
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Entry {
    pub id: u64,
    pub author: u64,
    pub name: String,
    pub role: u32,
    #[serde(default)]
    pub level: u32,
    #[serde(default)]
    pub created_at: u64,
    pub kind: StreamKind,
    #[serde(default)]
    pub seen: BTreeSet<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Neighborhood {
    pub id: u64,
    pub settings: Settings,
    pub members: BTreeMap<u64, Member>,
    pub stream: Vec<Entry>,
    pub requests: BTreeMap<u64, u64>, // requester -> stream entry ID
}
impl Neighborhood {
    pub fn visible(&self, player: u64, entry: &Entry) -> bool {
        !matches!(entry.kind, StreamKind::Request(_))
            || (self.members.get(&player).is_some_and(Member::invite)
                && self.requests.get(&entry.author) == Some(&entry.id))
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum InboxKind {
    Invitation,
    Kick,
    Settings,
    Accepted,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Inbox {
    pub id: u64,
    pub neighborhood: u64,
    pub name: String,
    pub badge: [u32; 3],
    pub actor: u64,
    pub actor_name: String,
    pub kind: InboxKind,
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Neighborhoods {
    pub next_id: u64,
    pub groups: BTreeMap<u64, Neighborhood>,
    pub inbox: BTreeMap<u64, Vec<Inbox>>,
    pub next_join_at: BTreeMap<u64, u64>,
    pub join_delay_level: BTreeMap<u64, u32>,
    pub reports: Vec<Report>,
    #[serde(skip_serializing_if = "crate::game::player_social::State::is_empty")]
    pub player_social: crate::game::player_social::State,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Report {
    pub reporter: u64,
    pub target: u64,
    pub entry: u64,
    pub reason: u32,
}
impl Neighborhoods {
    pub fn validate(&self) -> Result<()> {
        let mut members = BTreeSet::new();
        for (&id, group) in &self.groups {
            ensure!(
                id != 0 && id <= self.next_id && id == group.id,
                "invalid neighborhood ID"
            );
            ensure!(
                group.settings.valid(),
                "invalid stored neighborhood settings"
            );
            ensure!(
                !group.members.is_empty() && group.members.len() <= MAX_MEMBERS,
                "invalid neighborhood size"
            );
            ensure!(
                group.members.values().filter(|m| m.role == LEADER).count() == 1,
                "invalid neighborhood leader count"
            );
            for (&player, m) in &group.members {
                ensure!(
                    player != 0 && members.insert(player) && (1..=4).contains(&m.role),
                    "invalid or duplicate neighborhood member"
                );
            }
        }
        Ok(())
    }
    pub fn allocate(&mut self) -> Result<u64> {
        self.next_id = self
            .next_id
            .checked_add(1)
            .context("neighborhood IDs exhausted")?;
        Ok(self.next_id)
    }
    pub fn membership(&self, player: u64) -> Option<&Neighborhood> {
        self.groups
            .values()
            .find(|n| n.members.contains_key(&player))
    }
    pub fn membership_id(&self, player: u64) -> Option<u64> {
        self.membership(player).map(|g| g.id)
    }
}
