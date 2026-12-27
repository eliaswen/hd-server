//! Table-backed Derby task selection, rewards and replay event mapping.
use super::*;
use crate::game::derby::{Event, Task};
use rng::LogicRandom;

pub(crate) fn league_row(league: u32) -> &'static Row {
    named_data_rows(&tables()["derby_leagues"]).nth(league as usize).expect("known Derby league")
}

pub(crate) fn task_allowance(league: u32) -> u32 {
    number(league_row(league), "MaxDerbyTasksPerPlayer").unwrap_or(0)
}

pub(crate) fn board_size(league: u32) -> usize {
    number(league_row(league), "MaxAvailableTasks").unwrap_or(0) as usize
}

fn item_id(name: &str, wanted: impl Fn(u32) -> bool) -> Option<u32> {
    saved_data_names().0.iter().find_map(|(&id, full)| {
        (wanted(id / 100_000) && full.rsplit_once('/').is_some_and(|(_, item)| item == name)).then_some(id)
    })
}

pub(crate) fn choose_task(league: u32, level: u32, minutes_left: u64, seed: i32) -> Result<Task> {
    let weights = format!("SpawnProbabilityWeightLeague{}", league + 1);
    let mut pool = Vec::new();
    let mut total = 0u32;
    for (index, row) in named_data_rows(&tables()["neighborhood_tasks"]).enumerate() {
        let kind = match row["TaskType"].as_str() {
            "HarvestCrop" => 0,
            "CollectAnimalProduct" => 1,
            "FishLureByWeight" => 2,
            "CarOrder" => 3,
            "BoatOrder" => 4,
            "ExcavateOre" => 6,
            "CollectGood" => 7,
            "FeedAnyAnimal" => 8,
            "GiveHelp" => 9,
            _ => continue,
        };
        let weight = number(row, &weights)?;
        if weight == 0 || row["Deprecated"].eq_ignore_ascii_case("true")
            || number(row, "MinXPLevelForSpawn")? > level
            || number(row, "MinRepLevelForSpawn")? != 0
            || u64::from(number(row, "MinEventTimeMinLeftForSpawn")?) > minutes_left
        {
            continue;
        }
        let parameter = &row["TaskParam1"];
        let item = match kind {
            0 => item_id(parameter, |kind| kind == 4),
            1 => item_id(parameter, |kind| kind == 15),
            7 => item_id(parameter, |kind| matches!(kind, 23..=30 | 60 | 65 | 66 | 69 | 75 | 82 | 84
                | 109 | 117..=119 | 121 | 129 | 145 | 150 | 152 | 153 | 166..=169 | 176 | 177 | 202)),
            _ => None,
        };
        if (matches!(kind, 0 | 1 | 7) && item.is_none())
            || item.is_some_and(|item| definition(item).and_then(|row| number(row, "UnlockLevel")).unwrap_or(u32::MAX) > level)
        {
            continue;
        }
        total += weight;
        pool.push((total, index, row, kind, item));
    }
    ensure!(total > 0, "no eligible regular Derby tasks");
    let mut rng = LogicRandom::new(seed);
    let roll = rng.draw(total as i32).unsigned_abs() % total;
    let (_, index, row, kind, item) = pool.into_iter().find(|&(weight, ..)| roll < weight).unwrap();
    let mut range = |min, max| -> Result<u32> {
        let min = number(row, min)?;
        let max = number(row, max)?.max(min);
        let width = max - min + 1;
        Ok(min + rng.draw(width as i32).unsigned_abs() % width)
    };
    Ok(Task {
        id: 16200000 + index as u32, kind, item,
        quantity: range("MinRequiredQuantity", "MaxRequiredQuantity")?,
        points: range("MinRewardNeighborhoodPoints", "MaxRewardNeighborhoodPoints")?,
        minutes: range("MinTaskDurationMin", "MaxTaskDurationMin")?,
        cooldown: number(row, "CooldownIntervalSeconds")?,
        admin_cooldown: number(row, "AdminCooldownIntervalSeconds")?,
        speedup: number(row, "InstantCompleteCooldown")?,
        progress: 0, taker: None, until: 0, status: 1, completed: false,
    })
}

impl Replay {
    pub(super) fn note_derby_command(&mut self, before: &HomeData, after: &HomeData, command: &TurnCommand) {
        let kind = match command.command_type() {
            2 => 0, 14 => 1, 28 => 3, 10 | 12 | 13 => 7, 9 => 8,
            _ => return,
        };
        let mut event = |item, count| self.derby_events.push(Event::Progress { kind, item, count });
        if matches!(kind, 3 | 8) {
            event(None, 1);
            return;
        }
        for (&id, &total) in &after.avatar_stats {
            let category = id / 100_000;
            if (kind == 0 && category == 4 || kind == 1 && category == 15
                || kind == 7 && category < 190 && definition(id).is_ok_and(|row| row.contains_key("ExpCollect")))
                && total > before.avatar_stats.get(&id).copied().unwrap_or_default()
            {
                event(Some(id), 1);
            }
        }
    }

    pub(super) fn note_derby_boat(&mut self, before: u32, after: u32) {
        if after > before {
            self.derby_events.push(Event::Progress { kind: 4, item: None, count: after - before });
        }
    }
}

pub(crate) fn boat_count(home: &HomeData) -> u32 {
    extended::stat("BoatOrderCompleteCount").ok().and_then(|id| home.avatar_stats.get(&id).copied()).unwrap_or_default()
}

pub(crate) use super::derby_rewards::{Claim, claim, points as threshold_points, start as start_rewards};

pub(super) fn decode_claim(kind: u32, fields: &[Value]) -> Result<Claim> {
    Ok(match kind {
        175 => Claim::Placement,
        239 => Claim::Discard,
        172 | 173 => {
            let indices = fields.first().and_then(Value::as_array).context("missing Derby reward choices")?;
            ensure!(fields.get(1).and_then(Value::as_array).is_some_and(Vec::is_empty),
                "bingo reward choices are unsupported");
            let choices = indices.iter().map(|value| {
                value.as_u64().or_else(|| value.get(0)?.as_u64()).and_then(|index| usize::try_from(index).ok()).context("invalid Derby reward choice")
            }).collect::<Result<Vec<_>>>()?;
            if kind == 172 { Claim::Reroll(choices) } else { Claim::Select(choices) }
        }
        _ => anyhow::bail!("unknown Derby reward command"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn horseshoe_choices_arrive_as_one_element_lists() {
        let choices = |value| match decode_claim(173, &[value, json!([])]).unwrap() {
            Claim::Select(choices) => choices,
            _ => panic!("wrong claim"),
        };
        assert_eq!(choices(json!([[1], [3]])), [1, 3]);
        assert_eq!(choices(json!([1, 3])), [1, 3]);
        assert!(decode_claim(173, &[json!([[]]), json!([])]).is_err());
    }
}
