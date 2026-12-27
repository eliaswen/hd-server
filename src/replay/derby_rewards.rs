//! Saved, table-backed reward choices for regular Derby results.
use super::*;
use crate::game::derby::{Participant, Rewards};
use rng::LogicRandom;

#[derive(Clone, Debug)]
pub(crate) enum Claim {
    Placement,
    Select(Vec<usize>),
    Reroll(Vec<usize>),
    Discard,
}

fn threshold_row(league: u32, members: usize) -> Result<&'static Row> {
    ensure!((1..=30).contains(&members), "invalid Derby member count");
    tables()["derby_thresholds"].get(league as usize * 30 + members - 1).context("Derby threshold row missing")
}

pub(crate) fn points(league: u32, members: usize) -> Result<Vec<u32>> {
    let count = number(super::derby::league_row(league), "ThresholdCount")?;
    let row = threshold_row(league, members)?;
    (1..=count).map(|tier| number(row, &format!("Threshold{tier}"))).collect()
}

fn reward_id(name: &str) -> Option<u32> {
    saved_data_names().0.iter().find_map(|(&id, full)| {
        (full.rsplit_once('/').is_some_and(|(_, item)| item == name)
            && (matches!(id / 100_000, 4 | 15 | 16 | 22..=30 | 38 | 60 | 61 | 64..=66 | 69
            | 75 | 82 | 84 | 101 | 109 | 117..=119 | 121 | 129 | 145 | 150 | 152 | 153
            | 166..=169 | 176 | 177 | 190 | 202))).then_some(id)
    })
}

fn pool(league: u32, home: &HomeData, key: &str) -> Result<BTreeMap<u32, (u32, u32)>> {
    let rows = &tables()["derby_leagues"];
    let name = &super::derby::league_row(league)["Name"];
    let start = rows.iter().position(|row| row["Name"] == *name).context("Derby league missing")?;
    let level = home.avatar_stats.get(&1900002).copied().unwrap_or(1);
    let set = std::iter::once(&rows[start]).chain(rows[start + 1..].iter().take_while(|row| row["Name"].is_empty()))
        .filter_map(|row| Some((number(row, &format!("{key}Levels")).ok()?, row.get(key)?)))
        .filter(|(required, name)| *required <= level && !name.is_empty())
        .max_by_key(|(required, _)| *required).map(|(_, set)| set)
        .context("no Derby rewards for this level")?;
    let rows = &tables()["derby_rewards"];
    let start = rows.iter().position(|row| row["Name"] == *set).context("Derby reward set missing")?;
    let mut choices = BTreeMap::new();
    for row in std::iter::once(&rows[start]).chain(rows[start + 1..].iter().take_while(|row| row["Name"].is_empty())) {
        let Some(id) = reward_id(&row["Rewards"]) else { continue };
        if definition(id).and_then(|row| number(row, "UnlockLevel")).unwrap_or(0) > level {
            continue;
        }
        let amount = number(row, "RewardAmounts")?;
        let weight = number(row, "Probabilities")? * 100;
        if amount > 0 && weight > 0 {
            choices.entry(id).and_modify(|pair: &mut (u32, u32)| pair.1 = weight).or_insert((amount, weight));
        }
    }
    Ok(choices)
}

fn draw(choices: &mut BTreeMap<u32, (u32, u32)>, rng: &mut LogicRandom) -> (u32, u32) {
    let total: u32 = choices.values().map(|&(_, weight)| weight).sum();
    if total == 0 { return (0, 0); }
    let mut result = rng.draw(total as i32).unsigned_abs() % total;
    let id = choices.iter().find_map(|(&id, &(_, weight))| {
        if result < weight { Some(id) } else { result -= weight; None }
    }).unwrap();
    (id, choices.remove(&id).unwrap().0)
}

pub(crate) fn start(home: &HomeData, league: u32, race: u64, player: u64) -> Result<Rewards> {
    let mut rng = LogicRandom::new((race ^ player.rotate_left(13)) as i32);
    let mut rewards = Rewards::default();
    for (index, row) in rewards.placement.iter_mut().enumerate() {
        let mut choices = pool(league, home, &format!("DerbyReward{}", index + 1))?;
        *row = std::array::from_fn(|_| draw(&mut choices, &mut rng));
    }
    let count = number(super::derby::league_row(league), "ThresholdCount")?;
    for tier in 1..=count {
        let mut choices = pool(league, home, &format!("ThresholdReward{tier}"))?;
        rewards.thresholds.push(std::array::from_fn(|_| draw(&mut choices, &mut rng)));
    }
    rewards.seed = rng.state;
    Ok(rewards)
}

pub(crate) fn claim(home: &mut HomeData, league: u32, rank: u32, members: usize, score: u32, member: &mut Participant, claim: Claim) -> Result<()> {
    let row = threshold_row(league, members)?;
    let eligible = member.points >= number(row, "MinRequiredPoints")?;
    let reached = points(league, members)?.into_iter().take_while(|&points| points > 0 && points <= score).count();
    let mut candidate = home.clone();
    let mut rewards = member.rewards.clone();
    let grant = |home: &mut HomeData, (item, qty)| -> Result<()> {
        if item > 0 && qty > 0 {
            add(&mut home.avatar_stats, item, qty)?;
        }
        Ok(())
    };
    match claim {
        Claim::Placement => {
            ensure!(rank > 0 && !rewards.placement_claimed, "placement reward already claimed");
            if rank <= 3 && reached > 0 && eligible && !rewards.thresholds_claimed {
                for reward in rewards.placement[(rank - 1) as usize] {
                    grant(&mut candidate, reward)?;
                }
            }
            rewards.placement_claimed = true;
        }
        Claim::Select(indices) => {
            ensure!(eligible && !rewards.thresholds_claimed && !indices.is_empty(), "threshold rewards unavailable");
            ensure!(rank > 3 || rewards.placement_claimed, "placement must be settled first");
            let mut used = BTreeSet::new();
            for index in indices {
                let tier = index / 3;
                ensure!(tier < reached && used.insert(tier), "invalid or repeated Derby reward tier");
                grant(&mut candidate, rewards.thresholds[tier][index % 3])?;
            }
            rewards.thresholds_claimed = true;
        }
        Claim::Reroll(indices) => {
            ensure!(eligible && !rewards.thresholds_claimed && !indices.is_empty(), "threshold rewards unavailable");
            let selected: BTreeSet<_> = indices.iter().copied().collect();
            ensure!(indices.len() == selected.len() && selected.iter().all(|index| index / 3 < reached), "invalid Derby reroll");
            spend_diamonds(&mut candidate.avatar_stats, 5)?;
            let mut rng = LogicRandom::new(rewards.seed);
            for (tier, slots) in rewards.thresholds.iter_mut().enumerate().take(reached) {
                if selected.range(tier * 3..tier * 3 + 3).next().is_none() { continue; }
                let mut choices = pool(league, &candidate, &format!("ThresholdReward{}", tier + 1))?;
                for (slot, (item, _)) in slots.iter().enumerate() {
                    if !selected.contains(&(tier * 3 + slot)) {
                        choices.remove(item);
                    }
                }
                for (slot, reward) in slots.iter_mut().enumerate() {
                    if selected.contains(&(tier * 3 + slot)) {
                        *reward = draw(&mut choices, &mut rng);
                    }
                }
            }
            rewards.seed = rng.state;
        }
        Claim::Discard => {
            ensure!(!eligible && !rewards.thresholds_claimed, "cannot discard eligible or settled rewards");
            rewards.thresholds_claimed = true;
        }
    }
    member.rewards = rewards;
    *home = candidate;
    Ok(())
}
