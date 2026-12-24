//! Tool-offer rotation. Preferred-tool pools are inferred from enabled rows.
use super::*;

const OFFER: u32 = 1900069;
const LEFT: u32 = 1900070;
const STATE: u32 = 1900071;

impl Replay {
    fn rotate_offer(&mut self, home: &mut HomeData) -> Result<()> {
        let balance = |id| home.avatar_stats.get(&id).copied().unwrap_or(0);
        let level = balance(1900002);
        let spender = balance(1900057) > 0;
        let previous = definition(balance(OFFER)).ok().and_then(|row| row.get("Tool"));
        let mut tools = Vec::new();
        let mut candidates = Vec::new();
        let mut lowest = u32::MAX;
        for (index, row) in named_data_rows(&tables()["tool_offers"]).enumerate() {
            let end = number(row,"LevelDisabled")?;
            if row["Enabled"] != "true" || (row["Spender"] == "true") != spender
                || level < number(row,"LevelEnabled")? || (end != 0 && level >= end) {
                continue;
            }
            let tool = &row["Tool"];
            let held = balance(crate::game::starter::resolve(tool)?.0);
            if held < lowest {
                tools.clear();
                lowest = held;
            }
            if held == lowest && !tools.contains(&tool) { tools.push(tool); }
            candidates.push((8500000 + index as u32, row));
        }
        let (id, seconds) = if tools.is_empty() {
            (0,600)
        } else {
            let mut selected = tools[self.shared_draw(tools.len() as i32)? as usize];
            if Some(selected) == previous {
                selected = tools[self.shared_draw(tools.len() as i32)? as usize];
            }
            candidates.retain(|(_, row)| &row["Tool"] == selected);
            let (id, row) = candidates[self.shared_draw(candidates.len() as i32)? as usize];
            (id, number(row,"DurationMinutes")? * 60)
        };
        home.avatar_stats.extend([(OFFER,id),(LEFT,seconds*30),(STATE,0)]);
        Ok(())
    }

    /// Split the simulation at offer boundaries so the world draws are taken
    /// between the corresponding boat and ambient updates.
    pub(super) fn advance_farm(&mut self, home: &mut HomeData, tick: u32, notes: &mut Vec<String>) -> u64 {
        let mut elapsed = 0;
        let mut rotations = 0;
        while self.clock_tick < tick {
            let left = home.avatar_stats.get(&LEFT).copied().unwrap_or(0);
            let enabled = (left > 0 || home.avatar_stats.get(&1900002).copied().unwrap_or(1) >= 7)
                && feature_enabled("ToolOffers",home).unwrap_or(false);
            let rotate = enabled && rotations < 64;
            let end = if rotate { tick.min(self.clock_tick.saturating_add(left.max(1))) } else { tick };
            let delta = end - self.clock_tick;
            if let Err(error) = self.advance_boat(home,end) {
                notes.push(format!("boat timer: {error:#}"));
            }
            elapsed += self.advance_to(end);
            if !enabled { break }
            home.avatar_stats.insert(LEFT,left.saturating_sub(delta));
            if delta >= left {
                if !rotate {
                    notes.push("tool offer catch-up limit exceeded".into());
                    break;
                }
                rotations += 1;
                if let Err(error) = self.rotate_offer(home) {
                    notes.push(format!("tool offer rotation: {error:#}"));
                    home.avatar_stats.insert(LEFT,600*30);
                    home.avatar_stats.remove(&OFFER);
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
        home.avatar_stats.extend([(1900002,7),(LEFT,2),(STATE,1)]);
        let mut replay = Replay::new(&home).unwrap();
        let mut notes = Vec::new();
        replay.advance_farm(&mut home,1,&mut notes);
        assert_eq!(home.avatar_stats[&LEFT],1);
        replay.advance_farm(&mut home,3,&mut notes);
        assert!(notes.is_empty(),"{notes:?}");
        let row = definition(home.avatar_stats[&OFFER]).unwrap();
        assert_eq!(row["Enabled"],"true");
        assert_ne!(row["Spender"],"true");
        assert_eq!(home.avatar_stats[&STATE],0);
        assert_eq!(home.avatar_stats[&LEFT],number(row,"DurationMinutes").unwrap()*1800-1);
    }
}
