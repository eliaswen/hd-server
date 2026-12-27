//! Mine rewards.
use super::*;

impl Replay {
    /// Command 64 rolls the mine's private RNG once for diamonds and once per
    /// ore. The first reward uses a one-second timer; all later rewards queue
    /// behind it with zero duration.
    pub(in crate::replay) fn start_mining(&mut self, home: &mut HomeData, tool: i32) -> Result<()> {
        let tool = u32::try_from(tool)?;
        ensure!(tool / 100000 == 22, "mine requires a tool");
        let tool_row = definition(tool)?;
        ensure!(feature_enabled("Mine", home)?, "mine locked at current level");
        let i = self.objects.iter().position(|o| o.instance / 100000 == 63)
            .context("mine not repaired")?;
        let mine = &mut self.objects[i].value;
        let row = definition(u32::try_from(mine["ID"].as_u64().context("mine ID missing")?)?)?;
        ensure!(number(row, "RepairPrice")? == 0, "mine not repaired");
        let seed = mine["RandomSeed"].as_i64().unwrap_or(0) as i32;
        let mut rng = rng::LogicRandom::new(seed);
        let list = queue(mine)?;
        ensure!(list["FinishedProductions"].as_array().unwrap().len()
            < replay_config()["MaxSurplusProductionGoods"] as usize, "finished mine surplus full");
        remove(&mut home.avatar_stats, tool, 1)?;

        let rows = &tables()["mines"];
        let tool_data = std::iter::once(row).chain(extended::continuation_rows(rows, row)?)
            .find(|r| r.get("Tool") == tool_row.get("Name"));
        let (base, chance) = match tool_data {
            Some(r) => (number(r, "NumOres")?, number(r, "DiamondChance")?),
            None => (0, 0),
        };
        let level = home.avatar_stats.get(&1900002).copied().unwrap_or(1);
        let mut pool = Vec::new();
        let mut weight = 0i32;
        for (index, ore) in named_data_rows(&tables()["mine_goods"]).enumerate() {
            if number(ore, "UnlockLevel")? <= level {
                weight = weight.checked_add(i32::try_from(number(ore, "Probability")?)?)
                    .context("mine ore pool weight overflow")?;
                pool.push((6400000 + index as u32, weight));
            }
        }
        ensure!(base == 0 || weight > 0, "mine has no unlocked ore rewards");
        let mut rewards = Vec::new();
        if rng.draw(100) < i32::try_from(chance)? {
            rewards.push(1900015);
        }
        let extra = boosters::bonus(1, boosters::percentage(home, "MiningMoreOres", None)?);
        for _ in 0..base.saturating_add(extra) {
            let roll = rng.draw(weight);
            let &(ore, _) = pool.iter().find(|(_, cumulative)| roll < *cumulative)
                .context("mine ore roll out of range")?;
            rewards.push(ore);
        }
        let active = list["Productions"].as_array_mut().unwrap();
        for (index, id) in rewards.into_iter().enumerate() {
            active.push(json!({"ID": id, "Timer": timers::new(u32::from(index == 0))}));
        }
        mine["RandomSeed"] = json!(rng.state);
        let ores = base.saturating_add(extra);
        if ores > 0 {
            self.derby_events.push(crate::game::derby::Event::Progress { kind: 6, item: None, count: ores });
        }
        Ok(())
    }
}
