//! EndClientTurn checksum for an own farm, with forward RNG recovery using
//! the last confirmed state.
use super::{
    level_row, number,
    production::storage_capacity,
    rng::LogicRandom,
};
use crate::game::home::HomeData;
use anyhow::Result;

/// Last numbered row of exp_levels.
const MAX_LEVEL: u32 = 700;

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

/// The seven table values in the avatar term, read from the current stats on
/// every turn so level-ups and upgrades apply at once. Recorded turns confirm
/// the barn mapping across two upgrades; the other tables are inferred from
/// matching values.
fn capacities(home: &HomeData) -> Result<[u32; 7]> {
    // Look levels up by key: exp_levels also holds unnumbered reward rows.
    let level = home.avatar_stats.get(&1900002).copied().unwrap_or(1).clamp(1, MAX_LEVEL);
    let level = level_row(level)?;
    Ok([
        storage_capacity(home, "silos", "Silo", "SiloRank")?,
        storage_capacity(home, "warehouses", "Shed", "WarehouseRank")?,
        storage_capacity(home, "tackle_box", "TackleBox", "TackleBoxRank")?,
        storage_capacity(home, "lobster_pool", "LobsterPool", "LobsterPoolRank")?,
        storage_capacity(home, "duck_salon", "DuckSalon", "DuckSalonRank")?,
        number(level, "CaretakerStorageCapacity")?,
        number(level, "MillerStorageCapacity")?,
    ])
}

#[cfg(test)]
pub(super) fn estimate(home: &HomeData, clock: u32, tick: u32, rng_state: i32, visitors: &[Step]) -> Result<u32> {
    estimate_for(home, clock, tick, rng_state, visitors, &[], 0)
}

pub(crate) fn estimate_for(home: &HomeData, clock: u32, tick: u32, rng_state: i32, visitors: &[Step], land: &[LandTools], account: u64) -> Result<u32> {
    Ok(farm(clock, tick, rng_state, capacities(home)?, visitors, land, account, 1))
}

pub(super) fn estimate_visit(home: &HomeData, clock: u32, tick: u32, rng_state: i32, objects: &[Step], account: u64) -> Result<u32> {
    Ok(farm(clock, tick, rng_state, capacities(home)?, objects, &[], account, 2))
}

/// Accumulator before the RNG word is hashed.
fn before_rng(clock: u32, tick: u32, mode: u32) -> Accumulator {
    let mut acc = Accumulator::default();
    // CCheckEnabled is true in the shipped config.
    acc.add(0, 13);
    acc.int(clock); // Seed of the world RNG.
    acc.int(mode);
    acc.int(tick);
    acc.repeat();
    acc.int(7);
    acc.int(tick);
    acc.int(tick >> 1);
    acc
}

/// A land area and the tools of it that were bought with diamonds, one bit per
/// tool. The client keeps the entry, without bits, after unlocking the area.
pub(super) type LandTools = (u32, u32);

#[derive(Clone, Copy, Debug)]
pub(super) enum Step {
    Int(u32),
    Bool(bool),
    Word(u32),
    Repeat,
}

/// Everything hashed after the RNG word, in order. Each step is invertible,
/// so the same list calculates a checksum and recovers the RNG from one.
fn after_rng(capacity: [u32; 7], visitors: &[Step], land: &[LandTools], account: u64, mode: u32) -> Vec<Step> {
    use Step::*;
    let [silo, barn, tackle, lobster, duck, caretaker, miller] = capacity;
    let (high, low) = ((account >> 32) as u32, account as u32);
    let mut steps = vec![
        Int(0), Repeat,
        Word(high), Word(low), Word(high), Word(low),
        Int(0), Repeat,
        Int(silo), Int(barn), Repeat,
        Int(tackle), Int(lobster), Int(duck), Repeat,
        Int(caretaker), Int(miller), Repeat,
        Repeat, // Avatar checksum return value.
    ];
    steps.extend_from_slice(visitors);
    steps.push(Repeat);
    // The client also checks mode 4 here, but its fishing area has no list.
    if matches!(mode, 1 | 6) {
        steps.push(Int(land.len() as u32));
        steps.extend(land.iter().flat_map(|&(area, paid)| [Int(area), Int(paid)]));
        steps.push(Repeat);
    }
    steps.push(Int(0xb));
    steps
}

#[cfg(test)]
fn own_farm(clock: u32, tick: u32, rng_state: i32, capacity: [u32; 7], visitors: &[Step]) -> u32 {
    farm(clock, tick, rng_state, capacity, visitors, &[], 0, 1)
}

fn farm(clock: u32, tick: u32, rng_state: i32, capacity: [u32; 7], visitors: &[Step], land: &[LandTools], account: u64, mode: u32) -> u32 {
    let mut acc = before_rng(clock, tick, mode);
    acc.add(rng_state as u32, 9);
    for step in after_rng(capacity, visitors, land, account, mode) {
        match step {
            Step::Int(value) => acc.int(value),
            Step::Bool(value) => acc.add(0, bool_offset(value)),
            Step::Word(value) => acc.add(value, 9),
            Step::Repeat => acc.repeat(),
        }
    }
    acc.0
}

fn bool_offset(value: bool) -> u32 { if value { 13 } else { 7 } }

/// Accumulators that `Accumulator::repeat` turns into `after`. It computes
/// 3a + (top bit of a) + 0x21, so there are at most two.
fn before_repeat(after: u32) -> impl Iterator<Item = u32> {
    const INVERSE_OF_3: u32 = 0xaaaa_aaab;
    (0..2).filter_map(move |top| {
        let value = after.wrapping_sub(0x21 + top).wrapping_mul(INVERSE_OF_3);
        (value >> 31 == top).then_some(value)
    })
}

/// RNG words for which an area with these visitors has this checksum.
fn rng_candidates(clock: u32, tick: u32, checksum: u32, capacity: [u32; 7], visitors: &[Step], land: &[LandTools], account: u64, mode: u32) -> Vec<i32> {
    let undo = |after: u32, value: u32, offset: u32| {
        after.wrapping_sub(value).wrapping_sub(offset).rotate_right(1)
    };
    let mut states = vec![checksum];
    for step in after_rng(capacity, visitors, land, account, mode).into_iter().rev() {
        states = match step {
            Step::Bool(value) => states.into_iter().map(|s| undo(s, 0, bool_offset(value))).collect(),
            Step::Int(value) => states.into_iter().map(|s| undo(s, value, 0x21)).collect(),
            Step::Word(value) => states.into_iter().map(|s| undo(s, value, 9)).collect(),
            Step::Repeat => states.into_iter().flat_map(before_repeat).collect(),
        };
    }
    let prefix = before_rng(clock, tick, mode).0.rotate_left(1);
    states.into_iter().map(|s| s.wrapping_sub(prefix).wrapping_sub(9) as i32).collect()
}

/// Recorded visitor-free turns use up to 131 draws per tick. The bounds leave
/// room for busier farms while keeping an accidental match unlikely (under
/// 0.1% even for the longest search) and the search short.
const DRAWS_PER_TICK: u32 = 300;
const EXTRA_DRAWS: u32 = 10_000;
const MAX_DRAWS: u32 = 3_000_000;

/// Recover the client's RNG after a turn: undo the checksum, then
/// walk the generator forward from the last known state. `None` means that the
/// tick, capacities, RNG stream or predicted visitors do not fit.
pub(super) fn recover_for(
    home: &HomeData,
    clock: u32,
    tick: u32,
    checksum: u32,
    from: LogicRandom,
    elapsed: u32,
    visitors: &[Step],
    land: &[LandTools],
    account: u64,
    mode: u32,
) -> Result<Option<(LogicRandom, u32)>> {
    let candidates = rng_candidates(clock, tick, checksum, capacities(home)?, visitors, land, account, mode);
    if candidates.is_empty() {
        return Ok(None);
    }
    let limit = elapsed.saturating_mul(DRAWS_PER_TICK).saturating_add(EXTRA_DRAWS).min(MAX_DRAWS);
    let mut rng = from;
    for draws in 0..=limit {
        if candidates.contains(&rng.state) {
            return Ok(Some((rng, draws)));
        }
        rng.step();
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn land_tools_change_only_the_own_farm_checksum() {
        let capacity = [50, 50, 0, 0, 0, 0, 0];
        let hash = |land: &[LandTools], mode| farm(100, 305, 7, capacity, &[], land, 9, mode);
        let lists: [&[LandTools]; 4] = [&[], &[(8000007, 0)], &[(8000007, 5)], &[(8000007, 0), (8000008, 7)]];
        for (i, land) in lists.iter().enumerate() {
            assert!(rng_candidates(100, 305, hash(land, 1), capacity, &[], land, 9, 1).contains(&7));
            assert!(lists[..i].iter().all(|other| hash(other, 1) != hash(land, 1)));
            assert_eq!(hash(land, 4), hash(&[], 4));
        }
    }

    #[test]
    fn matches_captured_visitor_free_checksum() {
        let capacity = [75, 75, 20, 1, 1, 30, 30];
        let mut rng = LogicRandom::new(-1);
        for _ in 0..297838 {
            rng.draw(1);
        }
        assert_eq!(own_farm(0, 11122, rng.state, capacity, &[]), 812612217);
        for _ in 0..3388 {
            rng.draw(1);
        }
        assert_eq!(own_farm(0, 11425, rng.state, capacity, &[]), 354339980);
    }

    #[test]
    fn matches_the_clients_fishing_area_checksum() {
        // Calculated by the client's own function for mode 4.
        let capacity = [50, 50, 20, 1, 1, 30, 30];
        for (clock, tick, word, client) in [
            (1_798_329_600, 1, 0x1234_5678_u32, 1_341_581_576),
            (1_798_329_600, 302, 0x9abc_def1, 3_811_156_434),
            (0, 9091, 7, 559_074_930),
        ] {
            assert_eq!(farm(clock, tick, word as i32, capacity, &[], &[], 0, 4), client);
            assert!(rng_candidates(clock, tick, client, capacity, &[], &[], 0, 4).contains(&(word as i32)));
            assert_ne!(farm(clock, tick, word as i32, capacity, &[], &[], 0, 1), client);
        }
    }

    #[test]
    fn fishing_area_accepts_reachable_states_only() {
        use crate::{protocol::messages::OwnHomeData, replay::LakeChecksum};
        let home = home(&[("ExpLevel", 27)]);
        let (clock, account) = (1_798_329_600, (3 << 32) | 9);
        let message = OwnHomeData { clock, account_id: account, ..home.message() };
        let at = |tick, rng: LogicRandom, mode| {
            farm(clock, tick, rng.state, capacities(&home).unwrap(), &[], &[], account, mode)
        };
        let mut lake = LakeChecksum::new(&message);
        let mut rng = LogicRandom::new(clock as i32);
        for tick in [303, 606, 909] {
            (0..500).for_each(|_| rng.step());
            assert_eq!(lake.check(tick, at(tick, rng, 4)).unwrap(), Some(500));
        }
        // A turn without draws keeps the confirmed state.
        assert_eq!(lake.check(912, at(912, rng, 4)).unwrap(), Some(0));
        // Wrong mode, an older tick and an unrelated generator do not fit,
        // and leave the confirmed state in place.
        let other = LogicRandom::new(12345);
        for (tick, client) in [(1212, at(1212, rng, 1)), (606, at(606, rng, 4)), (1212, at(1212, other, 4))] {
            assert_eq!(lake.check(tick, client).unwrap(), None);
        }
        rng.step();
        assert_eq!(lake.check(1212, at(1212, rng, 4)).unwrap(), Some(1));
    }

    fn home(stats: &[(&str, u32)]) -> HomeData {
        use crate::replay::extended::stat;
        let mut home = crate::game::starter::new_home().unwrap();
        for name in ["SiloRank", "WarehouseRank", "TackleBoxRank", "LobsterPoolRank", "DuckSalonRank"] {
            home.avatar_stats.remove(&stat(name).unwrap());
        }
        for (name, value) in stats {
            home.avatar_stats.insert(stat(name).unwrap(), *value);
        }
        home
    }

    #[test]
    fn captured_barn_upgrade_changes_the_checksum() {
        // Turns on both sides of a live barn upgrade from rank 2 to 3.
        let mut rng = LogicRandom::new(-1);
        for _ in 0..11145 {
            rng.draw(1);
        }
        let before = home(&[("ExpLevel", 11), ("SiloRank", 2), ("WarehouseRank", 2)]);
        assert_eq!(estimate(&before, 0, 303, rng.state, &[]).unwrap(), 1056735993);
        for _ in 11145..49526 {
            rng.draw(1);
        }
        let after = home(&[("ExpLevel", 11), ("SiloRank", 2), ("WarehouseRank", 3)]);
        assert_eq!(estimate(&after, 0, 1212, rng.state, &[]).unwrap(), 2312511687);
    }

    #[test]
    fn capacities_follow_ranks_within_the_named_item() {
        assert_eq!(capacities(&home(&[("ExpLevel", 1)])).unwrap(), [50, 50, 20, 1, 1, 30, 30]);
        let ranks = [("TackleBoxRank", 2), ("LobsterPoolRank", 2), ("DuckSalonRank", 3)];
        assert_eq!(capacities(&home(&ranks)).unwrap()[2..5], [25, 2, 3]);
        // Ranks and levels past the table use its last row.
        let last = capacities(&home(&[("LobsterPoolRank", 99), ("ExpLevel", 9999)])).unwrap();
        assert_eq!(last[3], 6);
        assert!(last[5] >= 30 && last[6] >= 30);
    }

    #[test]
    fn startup_schedule_is_selected_by_prediction() {
        use crate::replay::{ChecksumCheck, Replay};
        let home = home(&[("ExpLevel", 11)]);
        for choice in 0..Replay::new(&home).unwrap().worlds.len() {
            let mut replay = Replay::new(&home).unwrap();
            let mut world = replay.worlds[choice].clone();
            // Schedules whose draw counts coincide at a turn end share its RNG
            // word. They all stay until a later turn tells them apart.
            for tick in (304..=304 * 20).step_by(304) {
                world.advance_to(tick);
                replay.advance_to(tick);
                let client = estimate(&home, 0, tick, world.rng.state, &[]).unwrap();
                assert!(matches!(replay.check_checksum(&home, tick, client).unwrap(),
                    Some(ChecksumCheck::Matched { synchronized: true, .. })));
                assert!(replay.worlds.iter().any(|w| w.board_draws == world.board_draws));
                if replay.worlds.len() == 1 {
                    break;
                }
                assert!(replay.worlds.iter().all(|w| w.rng.draws == world.rng.draws));
            }
            assert_eq!(replay.worlds.len(), 1);
            assert_eq!(replay.worlds[0].board_draws, world.board_draws);
        }
    }

    #[test]
    fn startup_covers_observed_board_draws() {
        use crate::replay::Replay;
        let replay = Replay::new(&home(&[("ExpLevel", 4)])).unwrap();
        for draws in [11, 12] {
            assert!(replay.worlds.iter().any(|world| world.board_draws == draws), "{draws} draws");
        }
        assert_eq!(replay.worlds[0].board_draws, 11);
    }

    #[test]
    fn wheel_is_added_from_its_unlock_level() {
        use crate::replay::Replay;
        for (level, unlocked) in [(1, false), (7, false), (8, true), (11, true)] {
            let mut replay = Replay::new(&home(&[("ExpLevel", level)])).unwrap();
            replay.advance_to(1);
            assert!(replay.worlds.iter().all(|world| world.wheel.is_some() == unlocked), "level {level}");
        }
    }

    #[test]
    fn farm_clock_seeds_the_rng_and_the_checksum() {
        use crate::replay::{ChecksumCheck, Replay};
        let mut home = home(&[("ExpLevel", 11)]);
        home.clock = 1_797_962_400;
        let mut replay = Replay::new(&home).unwrap();
        let mut start = LogicRandom::new(home.clock as i32);
        start.draw(100);
        let mut world = replay.worlds[0].clone();
        assert_eq!(world.rng.state, home.clock as i32);
        world.advance_to(300);
        let client = estimate(&home, home.clock, 300, world.rng.state, &[]).unwrap();
        assert_ne!(client, estimate(&home, 0, 300, world.rng.state, &[]).unwrap());
        replay.advance_to(300);
        assert!(matches!(replay.check_checksum(&home, 300, client).unwrap(),
            Some(ChecksumCheck::Matched { synchronized: true, .. })));
        // A client that drew only once is found from the same seed.
        let mut replay = Replay::new(&home).unwrap();
        let client = estimate(&home, home.clock, 300, start.state, &[]).unwrap();
        assert!(matches!(replay.check_checksum(&home, 300, client).unwrap(),
            Some(ChecksumCheck::Recovered { total_draws: 1, .. })));
    }

    #[test]
    fn recovery_uses_last_confirmed_word_and_only_rebases_future_ticks() {
        use crate::replay::{ChecksumCheck, Replay};
        let home = home(&[("ExpLevel", 11)]);
        let mut replay = Replay::new(&home).unwrap();
        replay.advance_to(304);
        let anchor = replay.worlds[0].rng;
        let client = estimate(&home, 0, 304, anchor.state, &[]).unwrap();
        replay.check_checksum(&home, 304, client).unwrap();

        // Simulate a client that made fewer draws than our prediction.
        replay.advance_to(607);
        let predicted = replay.worlds[0].rng;
        let mut actual = anchor;
        actual.step();
        assert_ne!(predicted.state, actual.state);
        let client = estimate(&home, 0, 607, actual.state, &[]).unwrap();
        let mut expected = replay.worlds[0].clone();
        expected.rng = actual;
        assert!(matches!(replay.check_checksum(&home, 607, client).unwrap(),
            Some(ChecksumCheck::Recovered { state, predicted: p, draws: 1, .. })
                if state == actual.state && p == predicted.state));
        assert_eq!(replay.worlds[0].rng.state, actual.state);
        assert_eq!(replay.clock_tick, 607);
        assert!(!replay.rng_synchronized);
        expected.advance_to(910);
        replay.advance_to(910);
        assert_eq!(replay.worlds[0].rng.state, expected.rng.state);
        let client = estimate(&home, 0, 910, expected.rng.state, &[]).unwrap();
        assert!(matches!(replay.check_checksum(&home, 910, client).unwrap(),
            Some(ChecksumCheck::Matched { synchronized: false, .. })));

        // A late checksum may not rewind the anchor or the live stream.
        assert!(matches!(replay.check_checksum(&home, 607, 0).unwrap(),
            Some(ChecksumCheck::Unsolved { .. })));
        assert_eq!(replay.worlds[0].rng.state, expected.rng.state);
        assert_eq!(replay.rng_tick, 910);
        assert!(Replay::new(&home).unwrap().rng_synchronized);
    }

    #[test]
    fn recovery_follows_captured_turns_and_survives_a_bad_one() {
        use crate::replay::{ChecksumCheck, Replay};
        let rank_2 = home(&[("ExpLevel", 11), ("SiloRank", 2), ("WarehouseRank", 2)]);
        let rank_3 = home(&[("ExpLevel", 11), ("SiloRank", 2), ("WarehouseRank", 3)]);
        let mut replay = Replay::with_visitor_policy(&rank_2, true).unwrap();
        let first = replay.check_checksum(&rank_2, 303, 1056735993).unwrap();
        assert!(matches!(first, Some(ChecksumCheck::Recovered { checksum: 1056735993, draws: 11145, total_draws: 11145, .. })));
        // A wrong barn capacity cannot be explained by any reachable state,
        // and leaves the last good state in place for the next attempt.
        let wrong = replay.check_checksum(&rank_2, 1212, 2312511687).unwrap();
        assert!(matches!(wrong, Some(ChecksumCheck::Unsolved { .. })));
        let right = replay.check_checksum(&rank_3, 1212, 2312511687).unwrap();
        assert!(matches!(right, Some(ChecksumCheck::Recovered { draws: 38381, total_draws: 49526, .. })));
        // Recovery does not depend on the visitor setting.
        let mut replay = Replay::new(&rank_2).unwrap();
        let first = replay.check_checksum(&rank_2, 303, 1056735993).unwrap();
        assert!(matches!(first, Some(ChecksumCheck::Recovered { draws: 11145, .. })));
    }
}
