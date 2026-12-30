//! Buying farm objects: placing buildings, fields and decorations (command 4)
//! and adding animals to a habitat (command 5).
use super::*;
use extended::int;

impl Replay {
    pub(super) fn purchase_object(&mut self, home: &mut HomeData, command_type: u32, fields: &[Value]) -> Result<()> {
        let int = |i: usize| int(fields, i);
        if command_type == 4 {
            let temporary = fields
                .get(5)
                .and_then(Value::as_bool)
                .context("temporary shop object flag missing or invalid")?;
            ensure!(
                !temporary,
                "TempShopObject feature disabled (client error 0xb)"
            );
        }
        let id = u32::try_from(int(0)?)?;
        let row = definition(id)?;
        let level = home.avatar_stats.get(&1900002).copied().unwrap_or(1);
        if command_type == 4 && matches!(id / 100000, 78 | 79) {
            return self.purchase_pet_object(home, fields, id, row, level);
        }
        let decoration = storable_decoration(id);
        let from_storage = command_type == 4 && has_stored_decoration(id, home)?;
        ensure!(
            from_storage || number(row, "UnlockLevel")? <= level,
            "purchase locked at current level"
        );

        let count = self
            .objects
            .iter()
            .filter(|o| o.value["ID"] == id || o.value["TargetData"] == id)
            .count() as u32;
        let obj = if command_type == 4 {
            self.placed_object(fields, id, row, level, count)?
        } else {
            self.housed_animal(fields, id, row)?
        };
        if from_storage {
            remove(&mut home.avatar_stats, id, 1)?;
        } else {
            if let Some(voucher) = row.get("Vouchers").filter(|name| !name.is_empty()) {
                let (id, _) = crate::game::starter::resolve(voucher)?;
                remove(&mut home.avatar_stats, id, number(row, "VoucherCount")?)?;
            }
            let price = purchase_price(row, count)?;
            spend(&mut home.avatar_stats, price)?;
            if decoration {
                extended::bump(home, "MoneySpentOnDecorations", price)?;
            }
            if id / 100000 != 4 && row.contains_key("DiamondPrice") {
                let diamonds = number(row, "DiamondPrice")?;
                spend_diamonds(&mut home.avatar_stats, diamonds)?;
                if decoration {
                    // Diamonds count as the coins they are worth at this level.
                    let worth = u64::from(diamonds) * u64::from(number(level_row(level)?, "DiamondsToCoinsRate")?) / 100;
                    extended::bump(home, "MoneySpentOnDecorations", u32::try_from(worth)?)?;
                }
            }
        }
        let instance = self.create(obj)?;
        if id / 100000 == 62 {
            let i = self.position(i32::try_from(instance)?)?;
            fruit_trees::plant(&mut self.objects[i].value)?;
            boosters::start_tree_timer(&mut self.objects[i].value, home)?;
        }
        // : only decorations grant BuyExp on purchase;
        // processing buildings grant ExpToBuild at claim instead.
        if command_type == 4 && decoration && !from_storage && level < 700 {
            award_home_xp(home, number(row, "BuyExp")?)?;
        }
        Ok(())
    }

    /// The new object for command 4, as a construction site if it takes time.
    fn placed_object(&self, fields: &[Value], id: u32, row: &'static Row, level: u32, count: u32) -> Result<Value> {
        let int = |i: usize| int(fields, i);
        let mut obj = json!({"ID":id});
        ensure!(int(1)? == -1, "replacement placement unsupported");
        ensure!(
            int(2)? % 512 == 0 && int(3)? % 512 == 0,
            "object position is not tile-aligned"
        );
        ensure!(
            if self.is_town() {
                storable_decoration(id) || id / 100000 == 134
            } else {
                storable_decoration(id) || [4, 6, 11, 62].contains(&(id / 100000))
            },
            "object purchase category unsupported"
        );
        if id / 100000 == 62 {
            let fruit = tables()["fruits"]
                .iter()
                .find(|fruit| {
                    fruit.get("ProcessingBuilding") == row.get("Name")
                })
                .context("fruit tree has no crop definition")?;
            ensure!(
                number(fruit, "UnlockLevel")? <= level,
                "fruit tree locked at current level"
            );
        }
        if let Some(column) =
            row.get("MaxHabitatsColumnName").filter(|s| !s.is_empty())
        {
            ensure!(
                count < number(level_row(level)?, column)?,
                "building limit reached"
            );
        }
        if id == 400000 {
            let count = self
                .objects
                .iter()
                .filter(|o| o.instance / 100000 == 4)
                .count();
            ensure!(
                count < number(level_row(level)?, "MaxFields")? as usize,
                "field limit reached"
            );
        }
        ensure!(id / 100000 != 134 || count == 0, "service building already placed");
        let (width, height) = if self.is_town() { town::SIZE } else { (85, 71) };
        ensure!(
            (0..width * 512).contains(&int(2)?)
                && (0..height * 512).contains(&int(3)?),
            "placement outside the map"
        );
        obj["X"] = json!(int(2)? / 512);
        obj["Y"] = json!(int(3)? / 512);
        // Command 4's first packed boolean is the object's
        // mirrored orientation (confirmed by client research).
        let mirrored = fields
            .get(4)
            .and_then(Value::as_bool)
            .context("placement mirrored flag missing or invalid")?;
        if mirrored {
            obj["Mirrored"] = json!(true);
        }
        // Duration from the building CSV is an  hypothesis.
        let seconds = if id / 100000 == 62 { 0 } else { duration(row)? };
        if seconds > 0 {
            obj["ID"] = json!(construction_site(row)?);
            obj["TargetData"] = json!(id);
            obj["ConstructionTimer"] = timers::new(seconds);
        }
        Ok(obj)
    }

    /// The new animal for command 5, inside its habitat.
    fn housed_animal(&self, fields: &[Value], id: u32, row: &Row) -> Result<Value> {
        let int = |i: usize| int(fields, i);
        let mut obj = json!({"ID":id});
        ensure!(id / 100000 == 13, "command 5 requires animal data");
        let habitat = self.position(int(3)?)?;
        ensure!(
            self.objects[habitat].instance / 100000 == 11,
            "animal habitat not found"
        );
        ensure!(
            fields.get(4) == Some(&json!(false)),
            "animal purchase flag unsupported"
        );
        let habitat_data = definition(
            self.objects[habitat].value["ID"].as_u64().unwrap() as u32,
        )?;
        ensure!(
            habitat_data["Animal"] == row["Name"],
            "animal does not match habitat"
        );
        let habitat_index = self.objects[..habitat]
            .iter()
            .filter(|o| o.instance / 100000 == 11)
            .count();
        // Live world-position reads confirm saved animal
        // tiles are offsets: the client adds the habitat origin.
        for (axis, field, size) in
            [("X", 1, "TileWidth"), ("Y", 2, "TileHeight")]
        {
            let origin =
                self.objects[habitat].value[axis].as_i64().unwrap_or(0);
            let extent = i64::from(number(habitat_data, size)?);
            ensure!(extent > 0, "animal habitat has no footprint");
            let tile = i64::from(int(field)?.div_euclid(512));
            obj[axis] = json!((tile - origin).clamp(0, extent - 1));
        }
        let residents = self
            .objects
            .iter()
            .filter(|o| {
                o.instance / 100000 == 13
                    && o.value["AnimalHabitatIndex"] == habitat_index
            })
            .count();
        ensure!(
            residents < number(habitat_data, "Capacity")? as usize,
            "habitat full"
        );
        obj["AnimalHabitatIndex"] = json!(habitat_index);
        obj["Fed"] = json!(false);
        Ok(obj)
    }
}
