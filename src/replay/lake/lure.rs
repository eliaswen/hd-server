use super::*;

#[derive(Clone, Debug)]
pub(super) struct Cast {
    bait: u32,
    bite: Option<u32>,
    catch: Option<Catch>,
    /// The line is out of the water, but the client's bite timer still runs.
    escaped: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Catch {
    fish: u32,
    score: u32,
    grams: u32,
    stars: u32,
}

fn bite_tick(tick: u32, delay_ms: u32) -> Option<u32> {
    let count = (delay_ms / 33).checked_sub(1)?;
    tick.checked_add(1 - tick % 2)?.checked_add(2 * count)
}

fn roll_catch(spot: &Row, bait: &Row, rng: &mut rng::LogicRandom) -> Result<Catch> {
    let fish_rows = tables().get("fishes").context("fish definitions missing")?;
    let colour = bait.get("Colour").context("bait colour missing")?;
    let main = number(bait, "MainColourMultiplier")?;
    let sub = number(bait, "SubColourMultiplier")?;
    let mut weights = Vec::new();
    let mut total = 0i32;
    for row in named_data_rows(fish_rows) {
        let special = row.get("Special").filter(|value| !value.is_empty());
        let event_fish = row.get("EventFish").is_some_and(|value| value.eq_ignore_ascii_case("true"));
        let mut weight = 0;
        if !event_fish && special.is_none_or(|value| spot.get("Special") == Some(value)) {
            let multiplier = u32::from(row.get("MainColour") == Some(colour)) * main
                + u32::from(row.get("SubColour") == Some(colour)) * sub;
            let shape = row.get("Shape").context("fish shape missing")?;
            weight = multiplier.checked_mul(number(row, "BaseProbability")?)
                .and_then(|value| value.checked_mul(number(spot, &format!("ShapeMultiplier{shape}")).ok()?))
                .context("invalid fish weight")?;
        }
        let weight = i32::try_from(weight)?;
        total = total.checked_add(weight).context("fish weight overflow")?;
        weights.push((row, weight));
    }
    let mut ticket = rng.draw(total).abs();
    let (index, (row, _)) = weights.iter().enumerate().rev().find(|(_, (_, weight))| {
        ticket -= weight;
        ticket < 0
    }).context("no eligible fish for bait and spot")?;
    let score = ((rng.draw(1000).abs() + rng.draw(1250).abs() + rng.draw(1250).abs()) / 3).max(1) as u32;
    let config = replay_config();
    let [two, three, four] = ["TwoStarFishWeight", "ThreeStarFishWeight", "FourStarFishWeight"]
        .map(|key| config.get(key).copied().unwrap_or_default());
    ensure!(two > 0 && two < three && three < four, "fish trophy thresholds missing or invalid");
    let min = number(row, "WeightMin")?;
    let max = number(row, "WeightMax")?;
    ensure!(max >= min, "fish weight range is invalid");
    let grams = u64::from(min) * 1000 + u64::from(max - min) * 1000 * u64::from(score) / u64::from(four - 1);
    let stars = 1 + u32::from(score >= two) + u32::from(score >= three) + u32::from(score >= four);
    Ok(Catch { fish: 9700000 + index as u32, score, grams: u32::try_from(grams)?, stars })
}

pub(super) fn saved_seed(value: &Value) -> Result<i32> {
    let seed = value.as_i64().context("missing lake RNG seed")?;
    Ok(i32::try_from(seed).or_else(|_| u32::try_from(seed).map(|seed| seed as i32))?)
}

impl Replay {
    pub(super) fn cast(&mut self, home: &HomeData, instance: i32, delay: i32, bait: i32) -> Result<()> {
        let i = self.lake_object(instance, 96)?;
        let spot = &mut self.objects[i].value;
        ensure!(matches!(spot["State"].as_u64(), Some(1 | 2)), "fishing spot cannot take a cast");
        let bait = u32::try_from(bait)?;
        ensure!(bait / 100000 == 98, "expected bait data");
        definition(bait)?;
        ensure!(home.avatar_stats.get(&bait).copied().unwrap_or(0) > 0, "bait out of stock");
        let bite = bite_tick(self.clock_tick, u32::try_from(delay)?);
        self.lake.as_mut().unwrap().casts.insert(instance as u32, Cast { bait, bite, catch: None, escaped: false });
        spot["State"] = json!(2);
        Ok(())
    }

    fn draw_bite(&mut self, instance: u32) -> Result<Catch> {
        let i = self.lake_object(instance as i32, 96)?;
        let cast = self.lake.as_mut().unwrap().casts.get_mut(&instance).context("spot has no active cast")?;
        if let Some(result) = cast.catch { return Ok(result); }
        let spot = &mut self.objects[i].value;
        let mut rng = rng::LogicRandom::new(saved_seed(&spot["RandomSeed"])?);
        let result = roll_catch(definition(object_id(spot)?)?, definition(cast.bait)?, &mut rng)?;
        spot["RandomSeed"] = json!(rng.state);
        cast.catch = Some(result);
        Ok(result)
    }

    pub(super) fn advance_bites(&mut self, tick: u32) -> Result<()> {
        let pending: Vec<_> = self.lake.as_ref().unwrap().casts.iter()
            .filter(|(_, cast)| cast.catch.is_none() && cast.bite.is_some_and(|bite| tick > bite))
            .map(|(&spot, _)| spot).collect();
        for spot in pending { self.draw_bite(spot)?; }
        self.lake.as_mut().unwrap().casts.retain(|_, cast| !cast.escaped || cast.catch.is_none());
        Ok(())
    }

    pub(super) fn finish_cast(&mut self, home: &mut HomeData, caught: bool, instance: i32, fish_instance: i32, bait: i32) -> Result<()> {
        let i = self.lake_object(instance, 96)?;
        ensure!(matches!(self.objects[i].value["State"].as_u64(), Some(1 | 2)), "spot has no active fishing");
        let bait = u32::try_from(bait)?;
        if bait != 0 {
            ensure!(bait / 100000 == 98 && home.avatar_stats.get(&bait).copied().unwrap_or(0) > 0, "bait out of stock or invalid");
        }
        if !caught {
            self.objects[i].value["State"] = json!(1);
            // The client rolls the fish when the bite timer runs out, even if the
            // line is gone by then. Only the next cast resets the timer.
            let casts = &mut self.lake.as_mut().unwrap().casts;
            match casts.get_mut(&(instance as u32)) {
                Some(cast) if cast.catch.is_none() => cast.escaped = true,
                _ => { casts.remove(&(instance as u32)); }
            }
            return Ok(());
        }
        ensure!(fish_instance / 100000 == 97, "invalid caught fish instance");
        let cast = self.lake.as_ref().unwrap().casts.get(&(instance as u32)).context("spot has no active cast")?;
        ensure!(!cast.escaped, "spot has no active cast");
        ensure!(cast.bait == bait, "result bait differs from cast");
        if cast.catch.is_none() {
            tracing::debug!(instance, tick = self.clock_tick, "client reported a catch before the predicted bite");
        }
        let result = self.draw_bite(instance as u32)?;
        let spot = &mut self.objects[i].value;
        spot["State"] = json!(3);
        spot["CooldownTimer"] = timers::new(minutes(definition(object_id(spot)?)?, "CooldownMinutes")?);
        self.lake.as_mut().unwrap().casts.remove(&(instance as u32));
        remove(&mut home.avatar_stats, bait, 1)?;
        let best = home.avatar_stats.entry(result.fish).or_default();
        *best = (*best).max(result.score);
        add(&mut home.avatar_stats, 1900078, 1)?;
        add(&mut home.avatar_stats, 1900079, result.grams)?;
        let row = definition(result.fish)?;
        award_home_xp(home, number(row, "CatchRewardXP")?)?;
        add(&mut home.avatar_stats, 10100000, 1)?;
        self.fishing_day(home)?;
        let hut = self.lake_object(9900000, 99)?;
        let key = format!("{}Trophies", row["Name"]);
        let value = &mut self.objects[hut].value[key];
        *value = json!(value.as_u64().unwrap_or(0) | 1 << (result.stars - 1));
        self.derby_events.push(crate::game::derby::Event::Progress { kind: 2, item: None, count: result.grams });
        tracing::debug!(species = result.fish, result.score, result.grams, result.stars, "replayed lure catch");
        Ok(())
    }

    pub(super) fn claim_fish_reward(&mut self, home: &mut HomeData, fish: u32) -> Result<()> {
        ensure!(fish / 100000 == 97, "invalid fish book data");
        let row = definition(fish)?;
        let hut = self.lake_object(9900000, 99)?;
        let value = &mut self.objects[hut].value;
        let name = &row["Name"];
        let key = format!("{name}Trophies");
        let mut flags = value[&key].as_u64().unwrap_or(0);
        let unclaimed = (flags & 15) & !(flags >> 8);
        ensure!(unclaimed != 0, "no fish book rewards available");
        let rows = tables().get("fishes").context("fish definitions missing")?;
        for (star, reward) in std::iter::once(row).chain(continuation_rows(rows, row)?).take(4).enumerate() {
            if unclaimed & (1 << star) != 0 {
                add(&mut home.avatar_stats, crate::game::home::DIAMONDS, number(reward, "CatchRewardDiamonds")?)?;
                flags |= 1 << (star + 8);
            }
        }
        ensure!(unclaimed & !(flags >> 8) == 0, "fish trophy reward rows missing");
        value[&key] = json!(flags);
        value[name] = json!(1);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bite_is_counted_on_odd_ticks_and_runs_before_the_next_tick() {
        assert_eq!(bite_tick(10, 330), Some(29));
        assert_eq!(bite_tick(11, 330), Some(29));
        assert_eq!(bite_tick(10, 32), None);
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires an external client-oracle vector file in FISHING_VECTORS"]
fn lure_matches_client_vectors() {
    let path = std::env::var_os("FISHING_VECTORS").expect("set FISHING_VECTORS");
    let vectors: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let cases = vectors["lure"].as_array().unwrap();
    assert_eq!(cases.len(), 40);
    for case in cases {
        let value = |key| u32::try_from(case[key].as_u64().unwrap()).unwrap();
        let mut rng = rng::LogicRandom::new(value("seedBefore") as i32);
        let got = roll_catch(definition(9600000 + value("spotRow")).unwrap(),
            definition(9800000 + value("baitRow")).unwrap(), &mut rng).unwrap();
        assert_eq!(got, Catch { fish: value("fishId"), score: value("score"),
            grams: value("grams"), stars: value("stars") }, "{case}");
        assert_eq!(rng.state as u32, value("seedAfter"), "{case}");
    }
}
