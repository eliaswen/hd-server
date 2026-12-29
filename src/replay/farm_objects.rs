//! Commands on objects already on the farm: moving, flipping, painting,
//! storing decorations and claiming finished buildings.
use super::*;
use extended::int;

impl Replay {
    pub(super) fn store_decoration(&mut self, home: &mut HomeData, instance: i32) -> Result<()> {
        ensure!(feature_enabled("DecoStorage", home)?, "DecoStorage feature disabled");
        let index = self.position(instance)?;
        let id = self.objects[index].value["ID"]
            .as_u64()
            .and_then(|id| u32::try_from(id).ok())
            .context("invalid decoration data ID")?;
        ensure!(storable_decoration(id), "object cannot be stored as a decoration");
        add(&mut home.avatar_stats, id, 1)?;
        self.objects.remove(index);
        Ok(())
    }

    pub(super) fn flip_object(&mut self, instance: i32) -> Result<()> {
        let i = self.position(instance)?;
        ensure!(self.objects[i].instance / 100000 != 78, "cannot flip a pet (client error 3)");
        let object = self.objects[i]
            .value
            .as_object_mut()
            .context("invalid farm object")?;
        match object.get("Mirrored") {
            None | Some(Value::Bool(false)) => {
                object.insert("Mirrored".into(), json!(true));
            }
            Some(Value::Bool(true)) => {
                object.remove("Mirrored");
            }
            _ => anyhow::bail!("invalid object mirrored flag"),
        }
        Ok(())
    }

    /// Returns false when a move from storage names no object on the farm.
    pub(super) fn move_object(&mut self, fields: &[Value]) -> Result<bool> {
        let int = |i: usize| int(fields, i);
        // Captured move confirmed by the player: instance,
        // fixed-point delta X/Y, flag, old X/Y, data ID, tick.
        // The flag's meaning is unconfirmed; retain orientation.
        if fields.get(3) == Some(&json!(true)) {
            self.unknown("move from saved layout/storage recognized; layout-object lookup is untraced, ordinary move attempted only if instance exists");
            if self.position(int(0)?).is_err() {
                return Ok(false);
            }
        }
        let i = self.position(int(0)?)?;
        ensure!(self.objects[i].instance / 100000 != 78, "cannot move a pet (client error 7)");
        let before = self.objects[i].value.clone();
        let anchored = self.objects[i].value["X"].as_i64().unwrap_or(0)
            == i64::from(int(4)?)
            && self.objects[i].value["Y"].as_i64().unwrap_or(0)
                == i64::from(int(5)?);
        if !anchored {
            self.unknown("move anchor differs from stored position; using  absolute fixed-point coordinates");
        }
        for (axis, field) in [("X", 1), ("Y", 2)] {
            let delta = int(field)?;
            ensure!(delta % 512 == 0, "move is not tile-aligned");
            let old = self.objects[i].value[axis].as_i64().unwrap_or(0);
            self.objects[i].value[axis] = json!(if anchored {
                old + i64::from(delta / 512)
            } else {
                i64::from(delta.div_euclid(512))
            });
        }
        if self.objects[i].instance / 100000 == 79 {
            ensure!(before["X"] != self.objects[i].value["X"] || before["Y"] != self.objects[i].value["Y"],
                "habitat is already on that tile (client error 8)");
        }
        Ok(true)
    }

    /// Returns false when the part was already painted.
    pub(super) fn paint_part(&mut self, home: &mut HomeData, fields: &[Value]) -> Result<bool> {
        let int = |i: usize| int(fields, i);
        let i = self.position(int(0)?)?;
        let id = u32::try_from(
            self.objects[i].value["ID"]
                .as_u64()
                .context("paint object ID missing")?,
        )?;
        let row = definition(id)?;
        // Client 0x1c4a6f -> 0x4bd5c6 reads BuildingFixExp;
        // base loader 0x2fb813..0x2fb85a defaults to game_config.
        let xp = if row.contains_key("BuildingFixExp") {
            number(row, "BuildingFixExp")?
        } else {
            replay_config()["BuildingFixExp"]
        };
        let part = usize::try_from(int(1)?)?;
        let parts = self.objects[i]
            .value
            .get_mut("BrokenParts")
            .and_then(Value::as_array_mut)
            .context("building has no broken parts")?;
        let value = parts.get_mut(part).context("paint part out of range")?;
        if value == &json!(false) {
            return Ok(false);
        }
        ensure!(value == &json!(true), "invalid broken part state");
        *value = json!(false);
        award_home_xp(home, xp)?;
        Ok(true)
    }

    pub(super) fn claim_construction(&mut self, home: &mut HomeData, site: i32) -> Result<()> {
        let i = self.position(site)?;
        ensure!(
            self.objects[i].instance / 100000 == 21,
            "claim requires construction site"
        );
        ensure!(
            timers::remaining(&self.objects[i].value["ConstructionTimer"]) == 0,
            "construction is not finished"
        );
        let target = self.objects[i].value["TargetData"]
            .as_u64()
            .context("construction has no target")?;
        let target = u32::try_from(target)?;
        // Construction XP comes from the target row for every class.
        let xp = number(definition(target)?, "ExpToBuild")?;
        self.replace(i, target)?;
        match target / 100000 {
            6 => extended::bump(home, "BuildingsConstructedCount", 1)?,
            134 => extended::bump(home, "ServiceBuildingCount", 1)?,
            56 => self.expect_first_boat()?,
            _ => {}
        }
        award_home_xp(home, xp)?;
        Ok(())
    }
}
