//! Tool-offer rotation at the avatar timer boundary.
use super::*;

const OFFER: u32 = 1900069;
const LEFT: u32 = 1900070;
const STATE: u32 = 1900071;
const RETRY_UNITS: u32 = 600_000 / 66;

fn rules() -> &'static (Vec<(&'static str, u32, bool)>, Vec<&'static Row>) {
    static RULES: OnceLock<(Vec<(&str, u32, bool)>, Vec<&Row>)> = OnceLock::new();
    RULES.get_or_init(|| {
        let offers: Vec<_> = named_data_rows(&tables()["tool_offers"]).collect();
        let tools = [(22, "tools"), (38, "collection_tools")].into_iter()
            .flat_map(|(kind, table)| {
                named_data_rows(&tables()[table]).enumerate().map({
                    let offers = &offers;
                    move |(index, row)| {
                        let name = row["Name"].as_str();
                        let valid = offers.iter().any(|offer| offer["Tool"] == name);
                        (name, kind * 100000 + index as u32, valid)
                    }
                })
            }).collect();
        (tools, offers)
    })
}

pub(super) fn age_offline(home: &mut HomeData, units: u64) {
    if let Some(left) = home.avatar_stats.get_mut(&LEFT) {
        *left = left.saturating_sub(units.min(u64::from(u32::MAX)) as u32);
    }
}

pub(super) fn time_left(home: &HomeData) -> Option<u32> {
    home.avatar_stats.get(&LEFT).copied()
}

impl Replay {
    /// The stored timer lacks the time spent offline, which only the delivered
    /// copy of the home was aged by.
    pub(super) fn resume_offer_timer(&mut self, home: &mut HomeData) {
        if let Some(left) = self.delivered_offer_timer.take() {
            home.avatar_stats.insert(LEFT, left);
        }
    }

    fn rotate_offer(&mut self, home: &mut HomeData) -> Result<()> {
        let balance = |id| home.avatar_stats.get(&id).copied().unwrap_or(0);
        let level = balance(1900002).max(1);
        // Persisted purchase time is the available proxy for the client's
        // elapsed time since purchase. An account with no purchases is free.
        let spender = (balance(1900034) > 0 || balance(1900035) > 0)
            && self.clock.saturating_sub(balance(1900056)) / 86400 < replay_config()["DaysWithoutSpendingLimit"];
        let previous = definition(balance(OFFER)).ok().and_then(|row| row.get("Tool")).map(String::as_str);
        let (tools, offers) = rules();
        let minimum = tools.iter().filter(|(_, _, valid)| *valid).map(|(_, id, _)| balance(*id)).min();
        let lowest: Vec<_> = tools.iter().filter_map(|&(name, id, valid)| {
            (valid && Some(balance(id)) == minimum).then_some(name)
        }).collect();

        let selected = match lowest.as_slice() {
            [] => None,
            [only] if Some(*only) != previous => Some(*only),
            [_] => {
                let start = self.shared_draw(tools.len() as i32)? as usize;
                tools[start..].iter().chain(&tools[..start])
                    .find_map(|&(name, _, valid)| valid.then_some(name))
            }
            _ => {
                let mut references = Vec::new();
                let mut counts = BTreeMap::new();
                for class in [62, 148, 5] {
                    for object in self.objects.iter().filter(|o| o.instance / 100000 == class) {
                        let value = &object.value;
                        let row = definition(value["ID"].as_u64().unwrap_or(0) as u32)?;
                        let qualifies = match class {
                            62 => fruit_trees::exhausted(value)?,
                            148 => row["Name"] == "Dandelion" && timers::remaining(&value["GrowTimer"]) == 0,
                            _ => matches!(row.get("Type").map(String::as_str), Some("1" | "2")),
                        };
                        if qualifies && let Some(tool) = row.get("Tool").map(String::as_str)
                            && lowest.contains(&tool)
                        {
                            let count = counts.entry(tool).or_insert(0);
                            if *count < 5 {
                                references.push(tool);
                                *count += 1;
                            }
                        }
                    }
                }
                let preferred = if references.is_empty() {
                    None
                } else {
                    Some(references[self.shared_draw(references.len() as i32)? as usize])
                };
                if preferred.is_none() || preferred == previous {
                    Some(lowest[self.shared_draw(lowest.len() as i32)? as usize])
                } else {
                    preferred
                }
            }
        };
        let mut candidates = Vec::new();
        for (index, row) in offers.iter().enumerate() {
            if Some(row["Tool"].as_str()) != selected || row["Enabled"] != "true"
                || (row["Spender"] == "true") != spender
            {
                continue;
            }
            let end = number(row, "LevelDisabled")?;
            if level >= number(row, "LevelEnabled")? && (end == 0 || level < end) {
                candidates.push((8500000 + index as u32, row));
            }
        }
        let (id, units) = if candidates.is_empty() {
            (0, RETRY_UNITS)
        } else {
            let (id, row) = candidates[self.shared_draw(candidates.len() as i32)? as usize];
            let units = u64::from(number(row, "DurationMinutes")?) * 60_000 / 66;
            (id, u32::try_from(units)?)
        };
        home.avatar_stats.extend([(OFFER, id), (LEFT, units), (STATE, 0)]);
        Ok(())
    }

    pub(super) fn advance_farm(&mut self, home: &mut HomeData, tick: u32, notes: &mut Vec<ReplayNote>) -> u64 {
        let enabled = feature_enabled("ToolOffers", home).unwrap_or(false);
        let mut elapsed = 0;
        let mut rotations = 0;
        let mut helper_steps = 0;
        let mut refills = self.away_mode == 1;
        while self.clock_tick < tick {
            // Simulation processes ticks in [clock_tick, end). Only odd ticks
            // consume a unit, so a missing timer first expires at tick 1.
            let left = home.avatar_stats.get(&LEFT).copied().unwrap_or(0);
            let first = self.clock_tick | 1;
            let boundary = first.saturating_add(left.saturating_sub(1).saturating_mul(2)).saturating_add(1);
            let helper_boundary = if self.away_mode == 1 && helper_steps < 720 {
                self.next_helper_work().map(|units| first.saturating_add((units - 1).saturating_mul(2)).saturating_add(1))
            } else { None };
            let end = if enabled && rotations < 64 { tick.min(boundary) } else { tick };
            let end = end.min(helper_boundary.unwrap_or(tick));
            let refill = self.next_order_refill(home).filter(|_| refills)
                .map(|units| first.saturating_add((units - 1).saturating_mul(2)).saturating_add(1));
            let end = end.min(refill.unwrap_or(tick));
            let units = end / 2 - self.clock_tick / 2;
            let before_board = end == 2 && ((enabled && boundary == 2) || helper_boundary == Some(2));
            if before_board {
                for world in &mut self.worlds {
                    world.defer_board();
                }
            }
            let mut vouchers = Vec::new();
            if refill == Some(end) {
                let (mut candidate, mut next_home) = (self.clone(), home.clone());
                match candidate.refill_orders_at(&mut next_home, end - 1, units) {
                    Ok(slots) => (*self, *home, vouchers) = (candidate, next_home, slots),
                    Err(error) => {
                        refills = false;
                        notes.push(ReplayNote::simulation(format!("order board generation skipped: {error:#}")));
                    }
                }
            }
            let helper_ticks = self.away_mode == 1 && end - self.clock_tick <= 108_000
                && self.objects.iter().any(|o| o.value["ID"] == 17800000
                    && ["Caretaker", "Miller"].iter().any(|name| o.value[*name]["State"].as_u64().is_some_and(|s| (1..=4).contains(&s))));
            if !helper_ticks && let Err(error) = self.advance_boat(home, end) {
                notes.push(ReplayNote::simulation(format!("boat timer: {error:#}")));
            }
            if helper_ticks {
                while self.clock_tick < end {
                    elapsed += self.advance_helper_tick(home, notes, helper_steps < 720);
                }
            } else {
                let inputs = self.helper_walk_inputs(home);
                for world in &mut self.worlds { world.helper_inputs(inputs); }
                elapsed += self.advance_with(end, self.mastery(home));
            }
            if let Err(error) = self.add_vouchers(home, &vouchers) {
                notes.push(ReplayNote::simulation(format!("order voucher: {error:#}")));
            }
            boosters::age_manager_in_mode(home, u64::from(units), self.away_mode);
            if self.away_mode == 1 && helper_steps < 720 {
                if !helper_ticks { self.run_helpers(home, units, notes); }
                if helper_boundary == Some(end) {
                    helper_steps += 1;
                    if helper_steps == 720 && end < tick { notes.push(ReplayNote::simulation("farm helper work limit exceeded")); }
                }
            }
            if enabled && (units > 0 || left > 0) {
                home.avatar_stats.insert(LEFT, left.saturating_sub(units));
                if end >= boundary {
                    if rotations == 64 {
                        notes.push(ReplayNote::simulation("tool offer catch-up limit exceeded"));
                        break;
                    }
                    rotations += 1;
                    if let Err(error) = self.rotate_offer(home) {
                        notes.push(ReplayNote::simulation(format!("tool offer rotation: {error:#}")));
                        home.avatar_stats.extend([(OFFER, 0), (LEFT, RETRY_UNITS), (STATE, 0)]);
                    }
                }
            }
            if before_board {
                for world in &mut self.worlds {
                    world.finish_board();
                }
            }
        }
        elapsed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn timed_offers() {
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.extend([(1900002, 1), (LEFT, 2), (STATE, 1)]);
        let mut replay = Replay::new(&home).unwrap();
        let mut notes = Vec::new();
        replay.advance_farm(&mut home, 1, &mut notes);
        assert_eq!(home.avatar_stats[&LEFT], 2);
        replay.advance_farm(&mut home, 2, &mut notes);
        assert_eq!(home.avatar_stats[&LEFT], 1);
        replay.advance_farm(&mut home, 4, &mut notes);
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(home.avatar_stats[&STATE], 0);
        assert_eq!(home.avatar_stats[&OFFER], 0);
        assert_eq!(home.avatar_stats[&LEFT], RETRY_UNITS);
    }
}
