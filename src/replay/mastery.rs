//! Building mastery: finished productions count towards stars, and stars pay
//! more for truck orders or shorten production.
//!
//! A building keeps its minutes in its own `ProductionTime` key. Stars come
//! from the sum over all buildings of the same type (0x526170, 0x5aab82).
use super::*;

const HOUR: u64 = 60;

#[derive(Clone, Copy)]
pub(super) enum Bonus { Coin, Exp, SpeedUp }

impl Bonus {
    fn name(self) -> &'static str {
        match self { Self::Coin => "Coin", Self::Exp => "Exp", Self::SpeedUp => "SpeedUp" }
    }
}

struct Star {
    minutes: u64,
    bonus: &'static str,
    percent: i64,
    price: u64,
}

/// The building's stars in order, or none if it has no mastery.
fn stars(building: u32) -> Result<Vec<Star>> {
    if !matches!(building / 100000, 6 | 100 | 106) { return Ok(Vec::new()); }
    let base = definition(building)?;
    if !base.get("BuildingMasteryEnabled").is_some_and(|v| v.eq_ignore_ascii_case("true")) {
        return Ok(Vec::new());
    }
    let rows = &tables()[&type_tables()[&(building / 100000)]];
    std::iter::once(base).chain(extended::continuation_rows(rows, base)?)
        .take_while(|row| row.get("BuildingMasteryHours").is_some_and(|v| !v.is_empty()))
        .map(|row| Ok(Star {
            minutes: u64::from(number(row, "BuildingMasteryHours")?) * HOUR,
            bonus: &row["BuildingMasteryBonusType"],
            percent: row["BuildingMasteryBonusPercent"].parse().context("invalid mastery bonus")?,
            price: u64::from(number(row, "BuildingMasteryStarDiamondPrice")?),
        }))
        .collect()
}

fn earned(stars: &[Star], minutes: u64) -> usize {
    stars.iter().take_while(|star| star.minutes <= minutes).count()
}

fn data_id(value: &Value) -> u32 {
    value["ID"].as_u64().and_then(|id| u32::try_from(id).ok()).unwrap_or(0)
}

fn own_minutes(value: &Value) -> u64 {
    value["ProductionTime"].as_u64().unwrap_or(0)
}

/// Bonus percentage of the last star of this kind (0xce514).
fn percent(building: u32, minutes: u64, bonus: Bonus) -> Result<i64> {
    let stars = stars(building)?;
    Ok(stars[..earned(&stars, minutes)].iter().rev()
        .find(|star| star.bonus == bonus.name()).map_or(0, |star| star.percent))
}

/// Production time with the speed bonus, in whole minutes from one minute up
/// (0x1e305a).
fn shortened(seconds: u32, percent: i64) -> u32 {
    let reduced = (i64::from(seconds) * (100 + percent) / 100).max(0) as u32;
    if seconds < 60 { reduced } else { (reduced / 60 * 60).max(60) }
}

/// The player's side of the rules, read before the farm objects change.
#[derive(Clone, Default)]
pub(super) struct Rules {
    unlocked: bool,
    boosters: Vec<Value>,
}

impl Rules {
    pub(super) fn of(home: &HomeData) -> Self {
        Self {
            unlocked: feature_enabled("BuildingMasteries", home).unwrap_or(false),
            boosters: boosters::active_entries(home).to_vec(),
        }
    }

    /// `objects` are all objects of the area.
    pub(super) fn progress<'a>(self, objects: impl IntoIterator<Item = &'a Value>) -> Progress {
        let mut minutes = BTreeMap::new();
        if self.unlocked {
            for object in objects {
                let id = data_id(object);
                if matches!(id / 100000, 6 | 100 | 106) {
                    *minutes.entry(id).or_default() += own_minutes(object);
                }
            }
        }
        Progress { rules: self, minutes, flag_stars: false }
    }
}

/// Mastery of every building type while production advances. The default
/// credits nothing.
#[derive(Default)]
pub(super) struct Progress {
    rules: Rules,
    minutes: BTreeMap<u32, u64>,
    flag_stars: bool,
}

impl Progress {
    /// Marks buildings that gain a star, for time the client does not
    /// simulate itself. It then announces the star and drops the mark.
    pub(super) fn offline(mut self) -> Self {
        self.flag_stars = true;
        self
    }

    /// Production time of a new entry before boosters.
    pub(super) fn duration(&self, building: u32, seconds: u32) -> Result<u32> {
        if !self.rules.unlocked || stars(building)?.is_empty() { return Ok(seconds); }
        let minutes = self.minutes.get(&building).copied().unwrap_or(0);
        Ok(shortened(seconds, percent(building, minutes, Bonus::SpeedUp)?))
    }

    /// Credits a production that left the queue and restarts the timer of the
    /// new head with the current bonuses (0x4a917c).
    pub(super) fn finish(&mut self, building: &mut Value, done: &Value, head: Option<&mut Value>) {
        if let Err(error) = self.try_finish(building, done, head) {
            tracing::warn!(%error, "building mastery could not be updated");
        }
    }

    fn try_finish(&mut self, building: &mut Value, done: &Value, head: Option<&mut Value>) -> Result<()> {
        let id = data_id(building);
        if !self.rules.unlocked { return Ok(()); }
        let stars = stars(id)?;
        if stars.is_empty() { return Ok(()); }
        let added = done["Timer"]["StartSeconds"].as_u64().unwrap_or(0) / 60;
        let total = self.minutes.entry(id).or_default();
        let before = earned(&stars, *total);
        *total += added;
        let gained = earned(&stars, *total) > before;
        if added > 0 { building["ProductionTime"] = json!(own_minutes(building) + added); }
        if gained && self.flag_stars { building["MasteryUpgraded"] = json!(true); }

        let Some(head) = head else { return Ok(()) };
        let product = definition(data_id(head))?;
        let seconds = self.duration(id, duration(product)?)?;
        let reduced = boosters::restart_timer(building, &self.rules.boosters, &definition(id)?["Name"], seconds)?;
        head["Timer"] = timers::new(reduced);
        head["ProductionTime"] = json!(seconds);
        head["ReducedProductionTime"] = json!(reduced);
        Ok(())
    }
}

/// Diamonds for the next star (0x2c4504): the share of its hours still
/// missing, at least 1.
fn star_cost(stars: &[Star], minutes: u64) -> Option<u64> {
    let level = earned(stars, minutes);
    let next = stars.get(level)?;
    let start = level.checked_sub(1).map_or(0, |i| stars[i].minutes);
    let hours = (next.minutes - start) / HOUR;
    let left = hours - (minutes - start) / HOUR;
    Some((next.price * left / hours).max(1))
}

impl Replay {
    pub(super) fn mastery(&self, home: &HomeData) -> Progress {
        Rules::of(home).progress(self.objects.iter().map(|o| &o.value))
    }

    fn mastery_minutes(&self, building: u32) -> u64 {
        self.objects.iter().filter(|o| data_id(&o.value) == building).map(|o| own_minutes(&o.value)).sum()
    }

    /// Command 96: buy the building's next star.
    pub(super) fn buy_mastery_star(&mut self, home: &mut HomeData, instance: i32) -> Result<()> {
        let i = self.position(instance)?;
        let id = data_id(&self.objects[i].value);
        ensure!(feature_enabled("BuildingMasteries", home)?, "building mastery is locked");
        let stars = stars(id)?;
        ensure!(!stars.is_empty(), "building has no mastery");
        let minutes = self.mastery_minutes(id);
        let cost = star_cost(&stars, minutes).context("building is already fully mastered")?;
        spend_diamonds(&mut home.avatar_stats, u32::try_from(cost)?)?;
        // The bought minutes go to this building (0x5e73a8).
        let missing = stars[earned(&stars, minutes)].minutes - minutes;
        let value = &mut self.objects[i].value;
        value["ProductionTime"] = json!(own_minutes(value) + missing);
        Ok(())
    }

    /// Extra coins and XP of a truck order (0x1fff5c, 0x4f3afc). `price` is
    /// the goods' order value and `share` the order's split, both for `bonus`.
    fn order_bonus(&self, goods: &[(u32, u32)], bonus: Bonus, price: &str, share: i64) -> Result<u32> {
        let mut sum = 0;
        for &(good, amount) in goods {
            let row = definition(good)?;
            let Some(maker) = row.get("ProcessingBuilding").filter(|name| !name.is_empty()) else { continue };
            let Some(row_index) = named_data_rows(&tables()["processing_buildings"])
                .position(|building| &building["Name"] == maker) else { continue };
            let building = 600000 + row_index as u32;
            let percent = percent(building, self.mastery_minutes(building), bonus)?;
            if percent > 0 {
                sum += (i64::from(amount) * i64::from(number(row, price)?) * percent / 100).max(1);
            }
        }
        if sum > 0 { sum = (sum * share / 100).max(1); }
        Ok(u32::try_from(sum)?)
    }

    pub(super) fn order_bonuses(&self, order: &Value, goods: &[(u32, u32)]) -> Result<(u32, u32)> {
        let split = order["CashExpMultiplier"].as_i64().unwrap_or(0);
        Ok((self.order_bonus(goods, Bonus::Coin, "OrderPrice", 100 + split)?,
            self.order_bonus(goods, Bonus::Exp, "OrderExp", 100 - split)?))
    }
}

#[cfg(test)]
mod tests;
