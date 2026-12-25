//! Crop commands: harvesting, planting and the diamond speed-up.
use super::*;

impl Replay {
    /// Returns false for a field whose crop was already credited.
    pub(super) fn harvest(&mut self, home: &mut HomeData, field: i32) -> Result<bool> {
        let i = self.position(field)?;
        let o = &self.objects[i];
        ensure!(o.instance / 100000 == 4, "harvest requires a field");
        if o.harvested {
            return Ok(false);
        }
        let id = o.value["ID"].as_u64().unwrap() as u32;
        ensure!(id != 400000, "cannot harvest empty field");
        let left = timers::remaining(&o.value["Timer"]);
        if left > 0 {
            // Client and server clocks can drift; the client is authoritative
            // for the harvest itself, so credit it and only report the gap.
            self.warnings.push(format!(
                "harvested field {field} with {left} server ticks of growth left"
            ));
        }
        let row = definition(id)?;
        add(&mut home.avatar_stats, id, number(row, "Harvest")?)?;
        award_home_xp(home, number(row, "ExpCollect")?)?;
        self.objects[i].harvested = true;
        achievements::count_timed(home, achievements::Timed::Harvest);
        Ok(true)
    }

    pub(super) fn plant(&mut self, home: &mut HomeData, object_id: i32, data_id: i32) -> Result<()> {
        let i = self.position(object_id)?;
        ensure!(
            self.objects[i].value["ID"] == 400000,
            "plant requires EmptyField"
        );
        let id = u32::try_from(data_id)?;
        ensure!(id / 100000 == 4 && id != 400000, "invalid crop");
        let row = definition(id)?;
        let level = home.avatar_stats.get(&1900002).copied().unwrap_or(1);
        ensure!(
            number(row, "UnlockLevel")? <= level,
            "crop locked at current level"
        );
        let quantity = home.avatar_stats.get(&id).copied().unwrap_or(0);
        ensure!(quantity > 0, "no crop in silo for planting");
        home.avatar_stats.insert(id, quantity - 1);
        self.replace(i, id)?;
        // Growth: TimeMin*60 + TimeSec seconds (0x4e31fe), as remaining
        // 66 ms ticks. The client loads TicksLeft verbatim (0x44bfe4), so
        // the timer advances here and in elapsed_home. The optional
        // duration modifier the client applies is not modeled.
        let field = self.objects.last_mut().context("planted field missing")?;
        let seconds = boosters::start_timer(&mut field.value, home, "FasterCrops", &row["Name"], duration(row)?)?;
        let timer = timers::new(seconds);
        if timer.is_object() {
            field.value["Timer"] = timer;
        }
        Ok(())
    }

    /// Command 24 (analytics "Instant complete"): diamond speed-up of a growing
    /// crop. Handler 0x16432a zeroes the field's TicksLeft. The cost uses the
    /// shared InstantComplete formula; its use for crops is inferred.
    pub(super) fn instant_crop(&mut self, home: &mut HomeData, field: i32) -> Result<()> {
        let i = self.position(field)?;
        let o = &self.objects[i];
        ensure!(o.instance / 100000 == 4, "crop speed-up requires a field");
        let id = o.value["ID"].as_u64().unwrap_or(0) as u32;
        ensure!(
            id != 400000 && !o.harvested,
            "crop speed-up requires a growing crop"
        );
        if timers::remaining(&o.value["Timer"]) == 0 {
            self.warnings.push(format!(
                "crop speed-up on field {field} that the server already counts as ripe; no diamonds charged"
            ));
            return Ok(());
        }
        let cost = instant_cost(home, id, &o.value["Timer"])?;
        spend_diamonds(&mut home.avatar_stats, cost)?;
        if let Some(value) = self.objects[i].value.as_object_mut() {
            value.remove("Timer");
        }
        Ok(())
    }
}
