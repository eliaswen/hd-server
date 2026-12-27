//! Saved requests and donation totals, indexed by neighborhood and member.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Board {
    pub entries: BTreeMap<u64, Entry>,
    pub statistics: BTreeMap<u64, Statistics>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Entry {
    pub id: u32,
    pub requester: u64,
    pub item: u32,
    pub donated: u32,
    pub requested: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Statistics {
    lifetime: [u32; 2],
    daily: BTreeMap<u64, [u32; 2]>,
}

impl Statistics {
    pub(crate) fn add(&mut self, day: u64, donated: bool, amount: u32) {
        let index = usize::from(donated);
        self.lifetime[index] = self.lifetime[index].saturating_add(amount).min(i32::MAX as u32);
        let counts = self.daily.entry(day).or_default();
        counts[index] = counts[index].saturating_add(amount);
        self.daily.retain(|&date, _| date.saturating_add(30) > day);
    }

    pub(crate) fn counts(&self, day: u64) -> [[u32; 2]; 3] {
        let mut totals: [[u32; 2]; 3] = [[0; 2], [0; 2], self.lifetime];
        for (index, days) in [7, 30].into_iter().enumerate() {
            for (_, counts) in self.daily.range(day.saturating_sub(days - 1)..=day) {
                for (sum, &count) in totals[index].iter_mut().zip(counts) {
                    *sum = sum.saturating_add(count).min(i32::MAX as u32);
                }
            }
        }
        totals
    }
}
