//! Repairing fixed buildings and finishing construction early.
use super::*;

impl Replay {
    /// Command 4 repairs a fixed building, including older homes where the
    /// client creates the broken object at its map position after loading.
    pub(in crate::replay) fn repair_fixed_building(
        &mut self,
        home: &mut HomeData,
        repaired_id: u32,
        instance: i32,
        x: i32,
        y: i32,
        mirrored: bool,
    ) -> Result<()> {
        let (broken_id, feature, label) = match repaired_id {
            5600001 => (5600000, "Boat", "dock"),
            6300001 => (6300000, "Mine", "mine"),
            9500001 if self.lake.is_none() => (9500000, "FishingBoat", "fishing boat"),
            10600001 if self.lake.is_some() => (10600000, "NetFishing", "net maker"),
            10700001 if self.lake.is_some() => (10700000, "LobsterFishing", "lobster pool"),
            15400001 if self.lake.is_some() => (15400000, "DuckCatching", "duck salon"),
            12400001 => (12400000, "Neighborhood", "neighborhood building"),
            13000001 => (13000000, "Train", "railcar station"),
            13900001 if self.is_town() => (13900000, "PersonalTrain", "personal train"),
            18900001 if self.is_town() => (18900000, "Sanctuary", "sanctuary bookstand"),
            _ => anyhow::bail!("unsupported fixed building repair"),
        };
        let class = broken_id / 100000;
        ensure!(feature_enabled(feature, home)?, "{label} locked at current level");
        ensure!(instance / 100000 == class as i32, "repair requires a {label}");
        ensure!(x % 512 == 0 && y % 512 == 0, "repair position is not tile-aligned");
        ensure!(!self.objects.iter().any(|o|
            o.value["ID"] == repaired_id || o.value["TargetData"] == repaired_id
        ), "{label} already repaired or under construction");

        let old = self.objects.iter().position(|o| o.instance == instance as u32);
        let (expected_x, expected_y) = if let Some(i) = old {
            let object = &self.objects[i].value;
            ensure!(object["ID"] == broken_id, "repair target is not the broken {label}");
            (object["X"].as_i64().unwrap_or(0), object["Y"].as_i64().unwrap_or(0))
        } else {
            ensure!(instance == broken_id as i32 && !self.objects.iter().any(|o| o.value["ID"] == broken_id),
                "broken {label} instance missing");
            let (x, y) = crate::game::special_objects::position(broken_id)
                .context("fixed building position missing")?;
            (i64::from(x), i64::from(y))
        };
        ensure!((i64::from(x / 512), i64::from(y / 512)) == (expected_x, expected_y),
            "{label} repair must use the existing building position");

        let broken = definition(broken_id)?;
        let repaired = definition(repaired_id)?;
        let site = construction_site(repaired)?;
        let seconds = duration(repaired)?;
        spend(&mut home.avatar_stats, number(broken, "RepairPrice")?)?;
        if let Some(i) = old {
            self.objects.remove(i);
        } else {
            // The first instance already exists on the client. A later
            // claim must allocate the next serial in this loaded session.
            self.next.entry(class).and_modify(|next| *next = (*next).max(1)).or_insert(1);
        }
        let mut object = json!({
            "ID": site, "TargetData": repaired_id,
            "X": expected_x, "Y": expected_y,
            "ConstructionTimer": timers::new(seconds),
        });
        if mirrored {
            object["Mirrored"] = json!(true);
        }
        self.create(object)?;
        Ok(())
    }

    pub(in crate::replay) fn instant_construction(&mut self, home: &mut HomeData, site: i32) -> Result<()> {
        let i = self.position(site)?;
        ensure!(
            self.objects[i].instance / 100000 == 21,
            "speed-up requires construction site"
        );
        if timers::remaining(&self.objects[i].value["ConstructionTimer"]) == 0 {
            return Ok(());
        }
        let target = u32::try_from(
            self.objects[i].value["TargetData"]
                .as_u64()
                .context("construction has no target")?,
        )?;
        // Static trace: construction uses the shared instant-complete formula
        // with the target building's first CSV row, including the free-level rule.
        let cost = instant_cost(home, target, &self.objects[i].value["ConstructionTimer"])?;
        spend_diamonds(&mut home.avatar_stats, cost)?;
        self.objects[i].value["ConstructionTimer"] = Value::Null;
        Ok(())
    }
}
