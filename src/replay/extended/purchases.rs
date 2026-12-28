//! Purchases: field items and seeds (command 8), goods with diamonds (39).
use super::*;

impl Replay {
    pub(super) fn buy_field_item(&mut self, home: &mut HomeData, f: &[Value]) -> Result<()> {
        let id = u32::try_from(int(f, 0)?)?;
        ensure!(id / 100000 == 4, "field or crop data required");
        let row = definition(id)?;
        let count = if id == 400000 {
            let placed = self.objects.iter().filter(|o| o.instance / 100000 == 4).count() as u32;
            let stored = home.avatar_stats.get(&id).copied().unwrap_or(0);
            placed.checked_add(stored).context("field count overflow")?
        } else {
            let level = home.avatar_stats.get(&1900002).copied().unwrap_or(1);
            ensure!(number(row, "UnlockLevel")? <= level, "crop locked at current level");
            // The planting palette buys one seed through the field-item
            // purchase executor, not command 39's OrderValue pricing.
            // Native price getters receive count 0 for this purchase.
            0
        };
        let cash = purchase_price(row, count)?;
        spend(&mut home.avatar_stats, cash)?;
        spend_diamonds(&mut home.avatar_stats, number(row, "DiamondPrice")?)?;
        add(&mut home.avatar_stats, id, 1)?;
        Ok(())
    }

    pub(super) fn buy_goods(&mut self, home: &mut HomeData, f: &[Value]) -> Result<()> {
        let items = f[0].as_array().context("missing purchase list")?;
        ensure!(!items.is_empty(), "empty buy list");
        let context = int(f, 1)?;
        let mut cost = 0u32;
        for item in items {
            let id = item[0].as_u64().context("invalid item")? as u32;
            let amount = u32::try_from(item[1].as_i64().context("invalid amount")?)?;
            ensure!((1..20_000_000).contains(&amount), "invalid purchase amount");
            let price = if id == crate::game::home::CASH {
                missing_coins_price(amount, home.avatar_stats.get(&1900002).copied().unwrap_or(1))?
            } else {
                amount.checked_mul(buy_goods_unit_price(definition(id)?)?).context("price overflow")?
            };
            cost = cost.checked_add(price).context("price overflow")?;
        }
        spend_diamonds(&mut home.avatar_stats, cost)?;
        if context == -24 {
            return self.buy_missing_upgrade_tools(home, items, u32::try_from(int(f, 2)?)?);
        }
        if context == -45 {
            return self.buy_missing_spot_tools(home, items, u32::try_from(int(f, 2)?)?, int(f, 3)?);
        }
        if context == -38 {
            self.note_land_tools(items, u32::try_from(int(f, 2)?)?)?;
        }
        for item in items {
            add(&mut home.avatar_stats, item[0].as_u64().unwrap() as u32, item[1].as_u64().unwrap() as u32)?;
        }
        if [-65, -64, -63, -62, -61, -60, -59, -46].contains(&context) {
            self.unknown("special diamond-purchase delivery context unknown; goods credited to storage instead");
        }
        Ok(())
    }

    /// Command 39, context -38: "buy missing" when unlocking land. The client
    /// marks each tool as paid for this area and sets the player's stock of it
    /// to 0 (0x4d04b3). It forgets the marks when the farm is reloaded, so the
    /// server puts the tools into storage, where command 90 takes them.
    fn note_land_tools(&mut self, items: &[Value], area: u32) -> Result<()> {
        ensure!(matches!(area / 100000, 80 | 133), "land tool purchase target is not a land area");
        let base = definition(area)?;
        let table = &tables()[&type_tables()[&(area / 100000)]];
        let mut tools = Vec::new();
        for row in std::iter::once(base).chain(continuation_rows(table, base)?) {
            if let Some(name) = row.get("CollectionTool").filter(|name| !name.is_empty()) {
                tools.push(crate::game::starter::resolve(name)?.0);
            }
        }
        for item in items {
            let slot = tools.iter().position(|tool| item[0] == *tool).context("tool does not unlock this land area")?;
            let index = self.land_tools.iter().position(|entry| entry.0 == area).unwrap_or_else(|| {
                self.land_tools.push((area, 0));
                self.land_tools.len() - 1
            });
            self.land_tools[index].1 |= 1 << slot;
        }
        Ok(())
    }

    /// Command 39, context -45: "buy missing" when unlocking a fishing spot,
    /// after the caller has charged the diamonds. Each tool is marked as paid
    /// on the spot and the player's stock of it drops to 0. The bought units
    /// are not added. Command 113 then does not charge that tool.
    fn buy_missing_spot_tools(&mut self, home: &mut HomeData, items: &[Value], data: u32, instance: i32) -> Result<()> {
        const READY: &str = "UpgradeCollectionToolReadyDatas";
        ensure!(instance / 100000 == 96, "unlock tool purchase target is not a fishing spot");
        let index = self.position(instance)?;
        let spot = &mut self.objects[index].value;
        ensure!(spot["ID"] == data && spot["State"] == 0, "purchase requires the matching locked spot");
        let needed = super::super::lake::spot_tools(spot)?;
        let mut ready = spot[READY].as_array().cloned().unwrap_or_default();
        for item in items {
            let id = item[0].as_u64().context("invalid item")? as u32;
            let amount = needed.get(&id).with_context(|| format!("data ID {id} does not unlock this fishing spot"))?;
            ensure!(!ready.contains(&json!(id)), "unlock tool {id} is already paid");
            let held = home.avatar_stats.get(&id).copied().unwrap_or(0);
            let shortfall = amount.saturating_sub(held);
            ensure!(shortfall > 0 && item[1].as_u64().unwrap_or(0) >= u64::from(shortfall),
                "purchase does not cover the missing quantity for tool {id}");
            ready.push(json!(id));
            home.avatar_stats.insert(id, 0);
        }
        spot[READY] = json!(ready);
        Ok(())
    }
}

/// Command 39 (LogicBuyGoodsWithDiamondsCommand) unit price, per the data-item
/// constructor 0x323846 and pricer 0x4cfe2c (static, R40): `OrderValue` when
/// positive, otherwise `DiamondPrice`, otherwise 0; then at least 1. No level
/// discount and no context-dependent price; each item costs `amount * unit`.
pub(in crate::replay) fn buy_goods_unit_price(row: &Row) -> Result<u32> {
    let order_value = number(row, "OrderValue")?;
    let unit = if order_value > 0 {
        order_value
    } else {
        number(row, "DiamondPrice")?
    };
    Ok(unit.max(1))
}

/// Diamonds for missing coins. The client converts them at the level's rate,
/// which is in coins per 100 diamonds, and rounds up (0x4cbfce).
fn missing_coins_price(coins: u32, level: u32) -> Result<u32> {
    let rate = number(level_row(level)?, "DiamondsToCoinsRate")?;
    ensure!(rate > 0, "level {level} has no coin price");
    Ok((coins.min(i32::MAX as u32 / 100) * 100).div_ceil(rate).max(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::tests::run;
    use crate::protocol::{Message, messages::OwnHomeData};

    #[test]
    fn buy_goods_price_prefers_order_value_then_diamond_price() {
        let price = |id| buy_goods_unit_price(definition(id).unwrap()).unwrap();
        assert_eq!(price(1500001), 6); // Milk: OrderValue 6, no DiamondPrice.
        assert_eq!(price(1600000), 2); // Chicken Food: no OrderValue, DiamondPrice 2.
        assert_eq!(price(400001), 1); // Wheat: both 1.
    }

    #[test]
    fn missing_coins_use_the_rate_of_the_level() {
        // Level 26 sells 2176 coins for 100 diamonds.
        for (coins, price) in [(1, 1), (21, 1), (22, 2), (2176, 100), (2177, 101), (21359, 982)] {
            assert_eq!(missing_coins_price(coins, 26).unwrap(), price, "{coins} coins");
        }
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.extend([(1900000, 641), (1900001, 1000), (1900015, 0), (1900131, 0), (1900002, 26)]);
        let mut state = Replay::new(&home).unwrap();
        run(&mut state, &mut home, 39, vec![json!([[1900000, 21359]]), json!(-22), json!(-1), json!(-1), json!(1)]);
        assert_eq!(home.avatar_stats[&1900000], 22000);
        assert_eq!(home.avatar_stats[&1900001], 18);
    }

    #[test]
    fn land_tools_are_remembered_until_the_land_is_unlocked() {
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.extend([(1900000, 1_000_000), (1900001, 10_000), (1900002, 30)]);
        let mut state = Replay::new(&home).unwrap();
        // As recorded live: each kind of tool is its own purchase.
        for (tool, paid) in [(3800006, 1), (3800008, 5), (3800007, 7)] {
            run(&mut state, &mut home, 39, vec![json!([[tool, 5]]), json!(-38), json!(8000007), json!(-1), json!(1)]);
            assert_eq!(state.land_tools, [(8000007, paid)]);
        }
        // The client keeps the entry, without its marks.
        run(&mut state, &mut home, 90, vec![json!(8000007), json!(1)]);
        assert_eq!(state.land_tools, [(8000007, 0)]);
        for tool in [3800006, 3800007, 3800008] {
            assert_eq!(home.avatar_stats.get(&tool).copied().unwrap_or(0), 0);
        }
        // Wheat does not unlock land.
        assert!(state.note_land_tools(&[json!([400001, 1])], 8000007).is_err());
    }

    #[test]
    fn seed_purchase_supports_every_crop_at_its_unlock_level() {
        let crops = tables()["fields"]
            .iter()
            .filter(|row| row.get("Name").is_some_and(|name| !name.is_empty()))
            .enumerate()
            .skip(1);
        for (index, row) in crops {
            let id = 400000 + index as u32;
            let price = number(row, "DiamondPrice").unwrap();
            assert!(price > 0);
            let mut home = crate::game::starter::new_home().unwrap();
            home.avatar_stats
                .insert(1900002, number(row, "UnlockLevel").unwrap());
            home.avatar_stats.insert(1900001, price);
            let coins = home.avatar_stats[&1900000];
            let mut state = Replay::new(&home).unwrap();
            state.advance_to(1); // adds the wheel of fortune from level 8
            let mut prepared = home.clone();
            state.save_objects(&mut prepared);
            let objects = prepared.c;
            let bytes = crate::replay::tests::turn(1, &[vec![8, id, 1]]);
            let notes = state.apply(&mut home, &EndClientTurn::parse(&bytes).unwrap(), &bytes);
            assert!(notes.is_empty(), "{}: {notes:?}", row["Name"]);
            assert_eq!(home.avatar_stats[&id], 1, "{}", row["Name"]);
            assert_eq!(home.avatar_stats[&1900001], 0);
            assert_eq!(home.avatar_stats[&1900000], coins);
            assert_eq!(home.c, objects);
        }
    }

    #[test]
    fn seed_purchase_rejects_locked_invalid_and_unaffordable_items_atomically() {
        for (level, diamonds, id, reason) in [
            (4, 10, 400003, "crop locked"),
            (5, 1, 400003, "insufficient diamonds"),
            (5, 10, 400099, "data row out of range"),
            (5, 10, 1600000, "field or crop data required"),
        ] {
            let mut home = crate::game::starter::new_home().unwrap();
            home.avatar_stats.insert(1900002, level);
            home.avatar_stats.insert(1900001, diamonds);
            let stats = home.avatar_stats.clone();
            let objects = home.c.clone();
            let mut state = Replay::new(&home).unwrap();
            let bytes = crate::replay::tests::turn(1, &[vec![8, id, 1]]);
            let notes = state.apply(&mut home, &EndClientTurn::parse(&bytes).unwrap(), &bytes);
            assert!(notes.iter().any(|note| note.contains(reason)), "{notes:?}");
            assert_eq!(home.avatar_stats, stats);
            assert_eq!(home.c, objects);
        }
    }

    #[test]
    fn soybean_seed_purchase_survives_reload_and_can_be_planted() {
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.insert(1900002, 5);
        home.avatar_stats.insert(1900001, 10);
        let mut state = Replay::new(&home).unwrap();
        let bytes = crate::replay::tests::turn(1, &[vec![8, 400003, 1]]);
        assert!(
            state
                .apply(&mut home, &EndClientTurn::parse(&bytes).unwrap(), &bytes)
                .is_empty()
        );
        let mut home: HomeData =
            serde_json::from_slice(&serde_json::to_vec(&home).unwrap()).unwrap();
        let message = OwnHomeData::from_bytes(&home.message().to_bytes()).unwrap();
        assert_eq!(message.avatar_stats[&400003], 1);
        assert_eq!(message.avatar_stats[&1900001], 8);
        let mut state = Replay::new(&home).unwrap();
        let bytes = crate::replay::tests::turn(
            2,
            &[
                vec![2, 400000, 2],
                vec![22, 400000, 2],
                vec![23, 400000, 2],
                vec![1, 400006, 400003, 2],
            ],
        );
        assert!(
            state
                .apply(&mut home, &EndClientTurn::parse(&bytes).unwrap(), &bytes)
                .is_empty()
        );
        assert_eq!(home.avatar_stats[&400003], 0);
        assert_eq!(home.avatar_stats[&1900001], 8);
        assert!(
            home.c["Objects"]
                .as_array()
                .unwrap()
                .iter()
                .any(|o| o["ID"] == 400003)
        );
    }

    #[test]
    fn seed_purchase_matches_captured_sugarcane_price_and_preserves_field_purchase() {
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.insert(1900002, 9);
        home.avatar_stats.insert(1900001, 14);
        let coins = home.avatar_stats[&1900000];
        let mut state = Replay::new(&home).unwrap();
        let bytes =
            crate::replay::tests::turn(28818, &[vec![8, 400004, 28818], vec![8, 400000, 28818]]);
        assert!(
            state
                .apply(&mut home, &EndClientTurn::parse(&bytes).unwrap(), &bytes)
                .is_empty()
        );
        assert_eq!(home.avatar_stats[&400004], 1);
        assert_eq!(home.avatar_stats[&1900001], 11);
        assert_eq!(home.avatar_stats[&400000], 1);
        assert_eq!(home.avatar_stats[&1900000], coins - 1);
    }

    #[test]
    fn buy_missing_milk_costs_six_per_unit() {
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.insert(1900001, 18);
        let mut state = Replay::new(&home).unwrap();
        run(
            &mut state,
            &mut home,
            39,
            vec![
                json!([[1500001, 2]]),
                json!(-26),
                json!(-1),
                json!(-1),
                json!(1),
            ],
        );
        assert_eq!(home.avatar_stats[&1900001], 6);
        assert_eq!(home.avatar_stats[&1500001], 2);
    }

    #[test]
    fn missing_spot_tools_are_marked_on_the_spot_and_not_credited() {
        use crate::game::home::DIAMONDS;
        const DEED: u32 = 3800006;
        const MALLET: u32 = 3800007;
        const NAIL: u32 = 3800001;
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.extend([(DIAMONDS, 100), (DEED, 3), (MALLET, 3), (NAIL, 2)]);
        home.c["Objects"].as_array_mut().unwrap().extend([
            json!({"ID": 9600000, "X": 10, "Y": 5, "State": 1}),
            json!({"ID": 9600001, "X": 18, "Y": 11, "State": 0}),
        ]);
        let mut replay = Replay::new(&home).unwrap();
        let mut buy = |home: &mut HomeData, tool: u32, spot: u32, tick: u32| {
            let mut wire = crate::protocol::stream::Writer::new();
            wire.vint(tick).vint(0).vint(1).vint(39).u8(1).vint(tool).vint(1);
            wire.u8((-45i8) as u8).vint(spot).vint(spot).vint(tick);
            let body = wire.into_bytes();
            let turn = EndClientTurn::parse(&body).unwrap();
            assert_eq!(turn.decoded.len(), 1);
            replay.apply(home, &turn, &body)
        };
        // Spot 2 needs 4 deeds, mallets and stakes. A missing one costs 12 diamonds.
        buy(&mut home, DEED, 9600001, 1);
        let spot = |home: &HomeData| home.c["Objects"].as_array().unwrap().iter().find(|o| o["ID"] == 9600001).unwrap().clone();
        assert_eq!(home.avatar_stats[&DIAMONDS], 88);
        assert_eq!(home.avatar_stats[&DEED], 0);
        assert_eq!(spot(&home)["UpgradeCollectionToolReadyDatas"], json!([DEED]));
        // Paid twice, not needed by the spot, and a spot without tools.
        for (tick, tool, target, reason) in [
            (2, DEED, 9600001, "already paid"),
            (3, NAIL, 9600001, "does not unlock"),
            (4, DEED, 9600000, "matching locked spot"),
            (5, DEED, 9600009, "not found"),
        ] {
            let notes = buy(&mut home, tool, target, tick);
            assert!(notes.iter().any(|note| note.contains(reason)), "{reason}: {notes:?}");
        }
        assert_eq!(home.avatar_stats[&DIAMONDS], 88);
        assert_eq!(home.avatar_stats[&NAIL], 2);
        assert_eq!(spot(&home)["UpgradeCollectionToolReadyDatas"], json!([DEED]));
        buy(&mut home, MALLET, 9600001, 6);
        assert_eq!(home.avatar_stats[&MALLET], 0);
        assert_eq!(spot(&home)["UpgradeCollectionToolReadyDatas"], json!([DEED, MALLET]));
    }

    #[test]
    fn _buy_goods_decoder_keeps_list_pairs_and_signed_context() {
        use crate::protocol::stream::Writer;
        let mut w = Writer::new();
        w.vint(304)
            .vint(0)
            .vint(1)
            .vint(39)
            .u8(1)
            .vint(1600000)
            .vint(1)
            .u8((-27i8) as u8)
            .raw(&[0x7f, 0x7f])
            .vint(1);
        let parsed = EndClientTurn::parse(&w.into_bytes()).unwrap();
        if let TurnCommand::Schema { fields, .. } = &parsed.decoded[0] {
            assert_eq!(fields[0], json!([[1600000, 1]]));
            assert_eq!(fields[1], -27);
        } else {
            panic!("wrong buy command");
        }
    }

    #[test]
    fn expansion_purchases_charge_materials_once_and_roll_back_on_shortage() {
        use crate::protocol::stream::Writer;
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.insert(crate::game::home::DIAMONDS, 300);
        let mut replay = Replay::new(&home).unwrap();
        let mut wire = Writer::new();
        wire.vint(10).vint(0).vint(2).vint(39).u8(3);
        for material in 3800006..=3800008 {
            wire.vint(material).vint(6);
        }
        wire.u8((-38i8) as u8).vint(8000007).vint(0).vint(1);
        wire.vint(90).vint(8000007).vint(2);
        let body = wire.into_bytes();
        let turn = EndClientTurn::parse(&body).unwrap();
        assert_eq!(turn.decoded.len(), 2);
        replay.apply(&mut home, &turn, &body);
        assert_eq!(home.avatar_stats[&crate::game::home::DIAMONDS], 84);
        for material in 3800006..=3800008 {
            assert_eq!(home.avatar_stats[&material], 1);
        }
        assert_eq!(home.message().unlocked[&80][0], 1 << 7);
        let mut replay = Replay::new(&home).unwrap();
        let body = crate::replay::tests::turn(20, &[vec![90, 8000007, 4], vec![90, 8000008, 5]]);
        let turn = EndClientTurn::parse(&body).unwrap();
        let notes = replay.apply(&mut home, &turn, &body);
        assert!(notes
            .iter()
            .any(|note| note.contains("insufficient inventory")));
        assert_eq!(home.message().unlocked[&80][0], 1 << 7);
        for material in 3800006..=3800008 {
            assert_eq!(home.avatar_stats[&material], 1);
        }
    }
}
