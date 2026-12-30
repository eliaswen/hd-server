//! What a town visitor asks for. The client draws it from a generator saved in
//! the passenger spawner, so the server gets the same requests by drawing in
//! the same order (0x565482, services 0x2dc1ee).
use super::*;
use crate::game::starter::resolve;
use extended::continuation_rows;

pub(super) struct Request {
    pub(super) services: Value,
    pub(super) bonus: (u32, u32),
    /// Sanctuary animal the visitor wants to see, and the reward row for it.
    pub(super) animal: Option<(u32, u32)>,
}

fn table(name: &str) -> Result<&'static [Row]> {
    Ok(tables().get(name).with_context(|| format!("{name} definitions missing"))?)
}

pub(super) fn reputation_row(level: u32) -> Result<&'static Row> {
    table("reputation_levels")?.iter()
        .find(|row| row["Level"].parse::<u32>().ok() == Some(level))
        .context("reputation level missing from table")
}

/// A named row and the unnamed rows continuing it.
pub(super) fn block(table: &'static [Row], base: &'static Row) -> Result<impl Iterator<Item = &'static Row>> {
    Ok(std::iter::once(base).chain(continuation_rows(table, base)?))
}

/// Draws an index with the given weights.
fn weighted(rng: &mut rng::LogicRandom, weights: impl Iterator<Item = u32> + Clone) -> Result<usize> {
    let total: u32 = weights.clone().sum();
    let mut ticket = rng.draw(i32::try_from(total)?) as u32;
    for (index, weight) in weights.enumerate() {
        if ticket < weight { return Ok(index); }
        ticket -= weight;
    }
    anyhow::bail!("nothing to draw from")
}

/// Draws from `min..=max` of two columns.
fn between(rng: &mut rng::LogicRandom, row: &Row, min: &str, max: &str) -> Result<u32> {
    let (min, max) = (number(row, min)?, number(row, max)?);
    Ok(min + rng.draw(i32::try_from(max.saturating_sub(min) + 1)?) as u32)
}

fn unlocked(id: u32, level: u32) -> Result<bool> {
    Ok(number(definition(id)?, "UnlockLevel")? <= level)
}

/// Goods and amounts worth at least a drawn value.
fn goods(rng: &mut rng::LogicRandom, reputation: &Row, mut goods: Vec<u32>) -> Result<(Vec<u32>, Vec<u32>)> {
    let target = between(rng, reputation, "PassengerServiceMinValue", "PassengerServiceMaxValue")?;
    let count = between(rng, reputation, "MinGoodsInPassengerService", "MaxGoodsInPassengerService")?;
    let worth = |id| Ok::<_, anyhow::Error>(number(definition(id)?, "OrderValue")?);
    let mut picked = Vec::new();
    let mut value = 0;
    for _ in 0..count {
        let good = goods.remove(rng.draw(i32::try_from(goods.len())?) as usize);
        picked.push(good);
        if goods.is_empty() { break; }
        value += worth(good)?;
        if value >= target { break; }
    }
    let mut amounts = vec![0; picked.len()];
    let mut value = 0;
    for index in (0..picked.len()).cycle() {
        if value >= target { break; }
        value += worth(picked[index])?.max(1);
        amounts[index] += 1;
    }
    Ok((picked, amounts))
}

/// A service building the player's level unlocks, and its unlocked goods.
struct Building {
    id: u32,
    row: &'static Row,
    goods: Vec<u32>,
}

/// In table order.
fn unlocked_buildings(level: u32) -> Result<Vec<Building>> {
    let rows = table("service_buildings")?;
    let mut buildings = Vec::new();
    for (index, row) in named_data_rows(rows).enumerate() {
        if number(row, "UnlockLevel")? > level { continue; }
        let mut goods = Vec::new();
        for row in block(rows, row)? {
            if let Some(name) = row.get("Goods").filter(|name| !name.is_empty()) {
                let good = resolve(name)?.0;
                if unlocked(good, level)? { goods.push(good); }
            }
        }
        if !goods.is_empty() { buildings.push(Building { id: 13400000 + index as u32, row, goods }); }
    }
    Ok(buildings)
}

fn levels(stats: &BTreeMap<u32, u32>) -> Result<(u32, &'static Row)> {
    let level = stats.get(&1900002).copied().unwrap_or(1);
    Ok((level, reputation_row(stats.get(&REPUTATION_LEVEL).copied().unwrap_or(1))?))
}

fn draw_bonus(rng: &mut rng::LogicRandom) -> Result<(u32, u32)> {
    let sets = table("passenger_bonus_sets")?;
    let base = named_data_rows(sets).next().context("no town reward set")?;
    let mut rewards = Vec::new();
    for row in block(sets, base)? {
        rewards.push((&row["Rewards"], number(row, "RewardAmounts")?, number(row, "Probabilities")?));
    }
    rewards.sort_by_key(|(name, ..)| *name);
    let (name, amount, _) = rewards[weighted(rng, rewards.iter().map(|(_, _, weight)| *weight))?];
    Ok((resolve(name)?.0, amount))
}

/// Draws what the client draws for a visitor who leaves: one service from any
/// building, and a bonus (0x5339aa). Nobody sees them, but the next visitors'
/// requests follow in the same generator.
pub(super) fn draw_departure(rng: &mut rng::LogicRandom, stats: &BTreeMap<u32, u32>) -> Result<()> {
    let (level, reputation) = levels(stats)?;
    let mut buildings = unlocked_buildings(level)?;
    ensure!(!buildings.is_empty(), "no service building unlocked");
    let building = buildings.remove(rng.draw(i32::try_from(buildings.len())?) as usize);
    goods(rng, reputation, building.goods)?;
    draw_bonus(rng)?;
    Ok(())
}

/// Draws a new visitor's requests. `built` holds the data IDs of the service
/// buildings in the town, which are asked for more often than the others.
pub(super) fn generate(rng: &mut rng::LogicRandom, stats: &BTreeMap<u32, u32>, built: &BTreeSet<u32>) -> Result<Request> {
    let (level, reputation) = levels(stats)?;
    let count = between(rng, reputation, "PassengerServiceMinCount", "PassengerServiceMaxCount")?;
    let mut buildings = Vec::new();
    for building in unlocked_buildings(level)? {
        let weight = number(building.row, if built.contains(&building.id) {
            "VisitorRequestProbabilityBuildingConstructed"
        } else {
            "VisitorRequestProbabilityBuildingUnlocked"
        })?;
        buildings.push((weight, building));
    }
    // The client's weight table is a map keyed by name.
    buildings.sort_by_key(|(_, building)| &building.row["Name"]);

    let mut services = Vec::new();
    for _ in 0..count {
        if buildings.is_empty() { break; }
        let index = weighted(rng, buildings.iter().map(|(weight, _)| *weight))?;
        let (_, building) = buildings.remove(index);
        let (goods, amounts) = goods(rng, reputation, building.goods)?;
        services.push(json!({"ServiceBuildingData": building.id, "Completed": false, "Canceled": false,
            "RequiredGoods": goods, "RequiredGoodAmounts": amounts}));
    }

    let bonus = draw_bonus(rng)?;

    // No sanctuary animals are owned in a replayed town, so the draw that
    // chooses between owned and missing animals does not matter.
    let chance = number(reputation, "PassengerAnimalViewChance")? as i32;
    let animal = if matches!(count, 2 | 3) && rng.draw(100) < chance {
        rng.draw(100);
        let animals = named_data_rows(table("sanctuary_animals")?).count();
        let animal = 18700000 + rng.draw(i32::try_from(animals)?) as u32;
        let mut rewards = Vec::new();
        for (index, row) in table("passenger_animal_bonus")?.iter().enumerate() {
            if unlocked(resolve(&row["GoodReward"])?.0, level)? {
                rewards.push((19200000 + index as u32, number(row, "WeightAnimals1")?));
            }
        }
        Some((animal, rewards[weighted(rng, rewards.iter().map(|(_, weight)| *weight))?].0))
    } else {
        None
    };
    Ok(Request { services: json!(services), bonus, animal })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stats(reputation: u32) -> BTreeMap<u32, u32> {
        BTreeMap::from([(1900002, 34), (REPUTATION_LEVEL, reputation)])
    }

    /// Requests that match the client's own code, run in an emulator.
    #[test]
    fn requests_match_the_client() {
        let cases: [(u32, &[u32], i32, Value, (u32, u32), Option<(u32, u32)>, i32); 3] = [
            (1, &[0], 7919, json!([[13400000, [1500003, 6100001], [2, 2]]]), (3800001, 1), None, -1823340108),
            (5, &[0, 2, 5], 71271, json!([[13400005, [6000004], [2]], [13400004, [6000000, 1500001], [2, 2]]]),
                (3800004, 1), Some((18700002, 19200003)), 362905820),
            (12, &[0, 1, 2, 3, 4, 5, 6], 7919, json!([[13400003, [400009, 3000001], [1, 1]],
                [13400002, [2600003], [1]], [13400006, [2800002], [2]]]), (3800004, 1), None, 1417760575),
        ];
        for (reputation, built, seed, services, bonus, animal, end) in cases {
            let mut rng = rng::LogicRandom::new(seed);
            let built = built.iter().map(|row| 13400000 + row).collect();
            let request = generate(&mut rng, &stats(reputation), &built).unwrap();
            let drawn: Vec<_> = request.services.as_array().unwrap().iter()
                .map(|s| json!([s["ServiceBuildingData"], s["RequiredGoods"], s["RequiredGoodAmounts"]])).collect();
            assert_eq!((json!(drawn), request.bonus, request.animal, rng.state), (services, bonus, animal, end));
        }
    }

    #[test]
    fn departures_move_the_generator_like_the_client() {
        for (reputation, seed, end) in [(2, -58176648, -1010358089), (2, 1825939841, 2063047602), (12, 1225687275, -1010358089)] {
            let mut rng = rng::LogicRandom::new(seed);
            draw_departure(&mut rng, &stats(reputation)).unwrap();
            assert_eq!(rng.state, end);
        }
    }
}
