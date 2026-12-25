//! Changes to avatar stats: goods, coins, diamonds and XP.
use super::*;

pub(super) fn remove(stats: &mut BTreeMap<u32, u32>, id: u32, amount: u32) -> Result<()> {
    let held = stats.get(&id).copied().unwrap_or(0);
    ensure!(
        held >= amount,
        "insufficient inventory for data ID {id}: need {amount}, have {held}"
    );
    stats.insert(id, held - amount);
    Ok(())
}

pub(super) fn spend_diamonds(stats: &mut BTreeMap<u32, u32>, amount: u32) -> Result<()> {
    use crate::game::home::{merge_free_diamonds, DIAMONDS};
    merge_free_diamonds(stats);
    let held = stats.get(&DIAMONDS).copied().unwrap_or(0);
    ensure!(held >= amount, "insufficient diamonds");
    stats.insert(DIAMONDS, held - amount);
    Ok(())
}

pub(super) fn instant_cost(home: &HomeData, data: u32, timer: &Value) -> Result<u32> {
    let config = replay_config();
    if home.avatar_stats.get(&1900002).copied().unwrap_or(1)
        < config["FREE_DIAMOND_SPEED_UP_BEFORE_LEVEL"]
    {
        return Ok(0);
    }
    let row = definition(data)?;
    let total = u64::from(duration(row)?.max(1));
    let ticks = timers::remaining(timer);
    // The client truncates whole seconds, but preserves one while time remains.
    let remaining = (ticks.checked_mul(66).context("timer duration overflow")? / 1000)
        .max(u64::from(ticks > 0));
    let cost = (u64::from(number(row, "InstantComplete")?) * remaining)
        .div_ceil(total)
        .max(1);
    u32::try_from(cost).context("diamond cost overflow")
}

pub(super) fn add(stats: &mut BTreeMap<u32, u32>, id: u32, amount: u32) -> Result<()> {
    // Existing reward paths use the plain balance. Roadside collection credits
    // its documented FreeCash stat directly.
    let id = crate::game::home::balance_id(id);
    let next = stats
        .get(&id)
        .copied()
        .unwrap_or(0)
        .checked_add(amount)
        .context("stat overflow")?;
    ensure!(next <= i32::MAX as u32, "stat overflow");
    stats.insert(id, next);
    Ok(())
}

pub(super) fn grant(stats: &mut BTreeMap<u32, u32>, id: u32, amount: u32) -> Result<()> {
    add(stats, id, amount)?;
    Ok(())
}

pub(crate) fn spend(stats: &mut BTreeMap<u32, u32>, amount: u32) -> Result<()> {
    use crate::game::home::{CASH, FREE_CASH, cash_debit};
    let cash = stats.get(&CASH).copied().unwrap_or(0);
    let free = stats.get(&FREE_CASH).copied().unwrap_or(0);
    let (from_cash, from_roadside) = cash_debit(cash, free, amount)?;
    stats.insert(CASH, cash - from_cash);
    if from_roadside > 0 {
        stats.insert(FREE_CASH, free - from_roadside);
    }
    Ok(())
}

/// Base XP rollover and level rewards. Threshold bonuses remain unmodeled
/// but must not prevent the documented base XP or its ordinary rewards.
pub(super) fn award_home_xp(home: &mut HomeData, amount: u32) -> Result<()> {
    let extra = boosters::bonus(amount, boosters::percentage(home, "MoreXP", None)?);
    award_xp(&mut home.avatar_stats, amount.checked_add(extra).context("boosted XP overflow")?)
}

pub fn award_xp(stats: &mut BTreeMap<u32, u32>, amount: u32) -> Result<()> {
    let mut next = stats.clone();
    let mut level = next.get(&1900002).copied().unwrap_or(1);
    let mut xp = next
        .get(&1900003)
        .copied()
        .unwrap_or(0)
        .checked_add(amount)
        .context("XP overflow")?;
    if amount == 0 {
        return Ok(());
    }
    loop {
        let row = level_row(level)?;
        if number(row, "LevelThresholds")? != 0 {
            tracing::debug!(
                level,
                "applying base XP; threshold reward bonuses remain unmodeled"
            );
        }
        let requirement = number(row, "ExpToNextLevel")?;
        ensure!(requirement > 0, "invalid XP requirement");
        if xp < requirement {
            break;
        }
        ensure!(level < 700, "maximum level reached");
        xp -= requirement;
        level += 1;
        let rows = &tables()["exp_levels"];
        let start = rows
            .iter()
            .position(|r| r["Level"].parse::<u32>().ok() == Some(level))
            .context("missing next level")?;
        for (i, reward) in rows[start..].iter().enumerate() {
            if i > 0 && !reward["Level"].is_empty() {
                break;
            }
            if !reward["GoodReward"].is_empty() {
                let (id, _) = crate::game::starter::resolve(&reward["GoodReward"])?;
                if [17, 185].contains(&(id / 100000)) {
                    tracing::warn!(
                        level,
                        id,
                        "special level reward storage unknown; base XP and level rollover continue"
                    );
                    continue;
                }
                grant(&mut next, id, number(reward, "GoodAmount")?)?;
            }
        }
    }
    // FBScore is the verified score channel; the FarmScore JSON parent is unknown.
    add(&mut next, achievements::FB_SCORE, amount)?;
    next.insert(1900002, level);
    next.insert(1900003, xp);
    crate::game::progression::validate_stats(&next)?;
    *stats = next;
    Ok(())
}

pub(super) fn stat_changes(before: &BTreeMap<u32, u32>, after: &BTreeMap<u32, u32>) -> Vec<(u32, u32, u32)> {
    before
        .keys()
        .chain(after.keys())
        .copied()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter_map(|id| {
            let old = before.get(&id).copied().unwrap_or(0);
            let new = after.get(&id).copied().unwrap_or(0);
            (old != new).then_some((id, old, new))
        })
        .collect()
}
