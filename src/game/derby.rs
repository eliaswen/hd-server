//! Saved state for the regular weekly neighborhood Derby.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const WEEK: u64 = 7 * 86_400;
const RACE_LENGTH: u64 = 6 * 86_400;
// Tuesday 08:00 UTC measured from the Thursday Unix epoch.
const START_OFFSET: u64 = 5 * 86_400 + 8 * 3600;

pub(crate) fn cycle(now: u64) -> (u64, u64) {
    let start = now.saturating_sub(START_OFFSET) / WEEK * WEEK + START_OFFSET;
    (start, start + RACE_LENGTH)
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct State {
    pub groups: BTreeMap<u64, Group>,
    pub opted_out: BTreeSet<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Group {
    pub league: u32,
    pub rating: u32,
    pub active: Option<Race>,
    pub previous: Option<Race>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Race {
    pub id: u64,
    pub ends: u64,
    pub league: u32,
    pub rank: u32,
    pub trashed: u32,
    pub tasks: Vec<Task>,
    pub players: BTreeMap<u64, Participant>,
    /// Members can open the board even without taking a task.
    #[serde(default)]
    pub intro_seen: BTreeSet<u64>,
}

impl Race {
    pub(crate) fn points(&self) -> u32 {
        self.players.values().map(|member| member.points).sum()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Participant {
    pub points: u32,
    pub done: u32,
    pub used: u32,
    pub bought: bool,
    pub task: Option<usize>,
    pub seen: BTreeSet<u32>,
    pub rewards: Rewards,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Task {
    pub id: u32,
    pub kind: u32,
    pub item: Option<u32>,
    pub quantity: u32,
    pub progress: u32,
    pub points: u32,
    pub minutes: u32,
    pub cooldown: u32,
    pub admin_cooldown: u32,
    pub speedup: u32,
    pub taker: Option<u64>,
    pub until: u64,
    pub status: u32,
    pub completed: bool,
}

impl Task {
    /// The progress that completes the task. Fishing tasks ask for pounds, and
    /// catches count in thousandths.
    pub fn goal(&self) -> u32 {
        if self.kind == 2 { self.quantity.saturating_mul(1000) } else { self.quantity }
    }

    /// When the task expires if it is taken now. Tasks without a duration in
    /// the game data stay open until the race ends.
    pub fn deadline(&self, ends: u64, now: u64) -> u64 {
        if self.minutes == 0 { ends } else { (now + u64::from(self.minutes) * 60).min(ends) }
    }

    /// The time limit shown to players, in minutes.
    pub fn limit_minutes(&self, ends: u64, now: u64) -> u32 {
        if self.minutes == 0 {
            u32::try_from(ends.saturating_sub(now).div_ceil(60)).unwrap_or(u32::MAX)
        } else {
            self.minutes
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Rewards {
    pub seed: i32,
    pub thresholds: Vec<[(u32, u32); 3]>,
    pub placement: [[(u32, u32); 3]; 3],
    pub placement_claimed: bool,
    pub thresholds_claimed: bool,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Event {
    Progress { kind: u32, item: Option<u32>, count: u32 },
    Acknowledge { slot: usize, id: u32, mode: u32 },
    StartIntroSeen,
    ClearExpired,
    OptIn(bool),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tasks_without_a_duration_last_until_the_race_ends() {
        let mut task = Task {
            id: 16200000, kind: 9, item: None, quantity: 1, progress: 0, points: 100,
            minutes: 0, cooldown: 30, admin_cooldown: 30, speedup: 5,
            taker: None, until: 0, status: 1, completed: false,
        };
        assert_eq!((task.deadline(10_000, 4_000), task.limit_minutes(10_000, 4_000)), (10_000, 100));
        task.minutes = 5;
        assert_eq!((task.deadline(10_000, 4_000), task.limit_minutes(10_000, 4_000)), (4_300, 5));
        // A timed task still ends with the race.
        assert_eq!(task.deadline(4_100, 4_000), 4_100);
    }
}
