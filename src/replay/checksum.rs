//! EndClientTurn checksum for an own farm. Runtime world state and some
//! avatar capacity mappings are still incomplete, so comparisons are diagnostic.
use super::{extended::stat, number, tables};
use crate::game::home::HomeData;
use anyhow::{Context, Result};

#[derive(Default)]
struct Accumulator(u32);

impl Accumulator {
    fn add(&mut self, value: u32, offset: u32) {
        self.0 = self.0.rotate_left(1).wrapping_add(value).wrapping_add(offset);
    }

    fn int(&mut self, value: u32) {
        self.add(value, 0x21);
    }

    fn repeat(&mut self) {
        self.int(self.0);
    }
}

/// The capacity columns and their rank selectors are inferred from the storage
/// tables. The last two building mappings still need client-side confirmation.
fn capacities(home: &HomeData) -> Result<[u32; 7]> {
    let capacity = |table: &str, rank_stat: &str, default_rank: u32| -> Result<u32> {
        let rows = tables().get(table).context("checksum capacity table missing")?;
        let rank = home.avatar_stats.get(&stat(rank_stat)?).copied().unwrap_or(default_rank);
        let index = (rank.max(1) as usize - 1).min(rows.len().saturating_sub(1));
        number(rows.get(index).context("empty checksum capacity table")?, "Capacity")
    };
    let levels = tables().get("exp_levels").context("checksum level table missing")?;
    let level = home.avatar_stats.get(&1900002).copied().unwrap_or(1).max(1);
    let row = levels.get((level as usize - 1).min(levels.len().saturating_sub(1)))
        .context("empty checksum level table")?;
    Ok([
        capacity("silos", "SiloRank", 1)?,
        capacity("warehouses", "WarehouseRank", 1)?,
        capacity("tackle_box", "TackleBoxRank", 1)?,
        // Missing ranks use the capacity of an unupgraded repaired building,
        // matching the observed avatar term even when the features are locked.
        capacity("lobster_pool", "LobsterPoolRank", 2)?,
        capacity("duck_salon", "DuckSalonRank", 2)?,
        number(row, "CaretakerStorageCapacity")?,
        number(row, "MillerStorageCapacity")?,
    ])
}

pub(super) fn estimate(home: &HomeData, tick: u32, rng_state: i32) -> Result<u32> {
    Ok(own_farm(tick, rng_state, capacities(home)?))
}

fn own_farm(tick: u32, rng_state: i32, capacity: [u32; 7]) -> u32 {
    let mut acc = Accumulator::default();
    // CCheckEnabled is true in the shipped config. The own-farm seed is zero.
    acc.add(0, 13);
    acc.int(0);
    acc.int(1); // Own-farm mode.
    acc.int(tick);
    acc.repeat();
    acc.int(7);
    acc.int(tick);
    acc.int(tick >> 1);
    acc.add(rng_state as u32, 9);

    // The own-home encoder sends zero identity/version fields.
    acc.int(0);
    acc.repeat();
    for _ in 0..4 {
        acc.add(0, 9);
    }
    acc.int(0);
    acc.repeat();
    acc.int(capacity[0]);
    acc.int(capacity[1]);
    acc.repeat();
    acc.int(capacity[2]);
    acc.int(capacity[3]);
    acc.int(capacity[4]);
    acc.repeat();
    acc.int(capacity[5]);
    acc.int(capacity[6]);
    acc.repeat();
    acc.repeat(); // Avatar checksum return value.

    // TODO: Hash visitors and subsequent world classes when the visitor list
    // is nonempty. The empty-list traversal contributes no object fields.
    acc.repeat();
    acc.int(0); // Empty mode-dependent list.
    acc.repeat();
    acc.int(0xb);
    acc.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_captured_visitor_free_checksum() {
        let capacity = [75, 75, 20, 1, 1, 30, 30];
        let mut rng = super::super::rng::LogicRandom(-1);
        for _ in 0..297838 {
            rng.draw(1);
        }
        assert_eq!(own_farm(11122, rng.0, capacity), 812612217);
        for _ in 0..3388 {
            rng.draw(1);
        }
        assert_eq!(own_farm(11425, rng.0, capacity), 354339980);
    }
}
