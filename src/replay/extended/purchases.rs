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
            let unit = buy_goods_unit_price(definition(id)?)?;
            cost = cost.checked_add(amount.checked_mul(unit).context("price overflow")?).context("price overflow")?;
        }
        spend_diamonds(&mut home.avatar_stats, cost)?;
        if context == -24 {
            return self.buy_missing_upgrade_tools(home, items, u32::try_from(int(f, 2)?)?);
        }
        for item in items {
            add(&mut home.avatar_stats, item[0].as_u64().unwrap() as u32, item[1].as_u64().unwrap() as u32)?;
        }
        if [-65, -64, -63, -62, -61, -60, -59, -46, -45, -38].contains(&context) {
            self.unknown("special diamond-purchase delivery context unknown; goods credited to storage instead");
        }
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
