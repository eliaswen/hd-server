//! Building upgrades: command 11, and the upgrade screen's "buy missing"
//! path of command 39 (context -24).
use super::*;

/// A building upgraded through rank stats (silo, barn, tackle box, ...).
struct StorageUpgrade {
    rank: &'static str,
    bits: Option<&'static str>,
    table: Option<&'static str>,
}

impl StorageUpgrade {
    fn of(data: u32) -> Option<Self> {
        let (rank, bits, table) = match data / 100000 {
            18 => ("SiloRank", Some("SiloUpgradeBits"), Some("silos")),
            14 => ("WarehouseRank", Some("WarehouseUpgradeBits"), Some("warehouses")),
            102 => ("TackleBoxRank", Some("TackleBoxUpgradeBits"), Some("tackle_box")),
            _ => return None,
        };
        Some(Self { rank, bits, table })
    }

    /// The base row's CollectionTool1..3 as item IDs, in slot (bit) order,
    /// and the number of ranks: one row per rank, unnamed rows continuing it.
    /// None when the building's table has no upgrade tools.
    fn tools(&self, data: u32) -> Result<Option<([Option<u32>; 3], usize)>> {
        let Some(table) = self.table else {
            return Ok(None);
        };
        let name = definition(data)?.get("Name").context("storage name missing")?;
        let rows = tables().get(table).context("storage table missing; regenerate resources")?;
        let start = rows
            .iter()
            .position(|r| r.get("Name") == Some(name))
            .context("storage row missing")?;
        let levels = 1 + rows[start + 1..]
            .iter()
            .take_while(|r| r.get("Name").is_none_or(String::is_empty))
            .count();
        let mut tools = [None; 3];
        for (slot, key) in ["CollectionTool1", "CollectionTool2", "CollectionTool3"].iter().enumerate() {
            if let Some(tool) = rows[start].get(*key).filter(|n| !n.is_empty()) {
                tools[slot] = Some(crate::game::starter::resolve(tool)?.0);
            }
        }
        Ok(Some((tools, levels)))
    }
}

impl Replay {
    pub(super) fn upgrade(&mut self, home: &mut HomeData, f: &[Value]) -> Result<()> {
        let instance = int(f, 0)?;
        if self.is_lake() && matches!(instance / 100000, 14 | 18) {
            return self.upgrade_farm_storage(home, instance / 100000);
        }
        let i = self.position(instance)?;
        let data = self.objects[i].value["ID"].as_u64().unwrap() as u32;
        if matches!(data / 100000, 6 | 100 | 106) {
            if int(f, 1)? != 0 {
                self.unknown("production building upgrade type is not a slot purchase; effect unresolved");
                return Ok(());
            }
            let base = definition(data)?;
            let rows = tables()
                .get(type_tables().get(&(data / 100000)).context("production table missing")?)
                .context("processing buildings table missing; regenerate resources")?;
            let prices: Vec<_> = continuation_rows(rows, base)?.collect();
            // Static capacity/purchase traces establish Rank and Price indexing.
            // The maximum rank being the CSV block's row count remains inferred.
            let max_rank = prices.len() + 1;
            let rank = super::super::production::production_rank(&self.objects[i].value, max_rank);
            ensure!(rank < max_rank, "production slots already at maximum");
            let price = prices[rank - 1];
            ensure!(price.get("Price").is_some_and(|p| !p.trim().is_empty()), "production slot price missing; regenerate resources");
            spend_diamonds(&mut home.avatar_stats, number(price, "Price")?)?;
            self.objects[i].value["Rank"] = json!(rank + 1);
            return Ok(());
        }
        if matches!(data / 100000, 107 | 154) {
            ensure!(self.is_lake(), "upgrade requires the fishing area");
            return self.start_lake_upgrade(home, i);
        }
        if (134..=139).contains(&(data / 100000)) {
            let upgrade = match int(f, 1)? {
                1 => "ServiceSlots",
                2 => "CoinBonus",
                3 => "ExpAndRepBonus",
                4 => "TimeBonus",
                _ => anyhow::bail!("invalid service upgrade type"),
            };
            let rank = self.objects[i].state["ServiceUpgrades"][upgrade].as_u64().unwrap_or(0);
            let next_rank = rank.checked_add(1).context("service upgrade overflow")?;
            if data / 100000 == 134 {
                let base = definition(data)?;
                let rows = &tables()["service_buildings"];
                let row = continuation_rows(rows, base)?.nth(usize::try_from(rank)?).context("service upgrade rank out of range")?;
                ensure!(row.contains_key("CollectionTool1Amount"), "service upgrade amounts missing; regenerate resources");
                ensure!(number(row, upgrade)? > 0, "service upgrade already at maximum");
                for key in ["CollectionTool1", "CollectionTool2", "CollectionTool3"] {
                    self.spend_tool(home, row, key)?;
                }
            }
            self.objects[i].state["ServiceUpgrades"][upgrade] = json!(next_rank);
            self.unknown("service upgrade counter saved in replay metadata; client JSON keys unresolved");
            return Ok(());
        }
        if let Some(rank) = self.upgrade_storage(home, data)? {
            self.objects[i].value["Rank"] = json!(rank);
        }
        Ok(())
    }

    /// The "barn full" dialog also upgrades the barn from the lake, whose
    /// object list has no silo or barn: use the ones on the saved farm.
    fn upgrade_farm_storage(&mut self, home: &mut HomeData, class: i32) -> Result<()> {
        let class = u64::try_from(class)?;
        let index = home.c["Objects"].as_array().into_iter().flatten()
            .position(|o| o["ID"].as_u64().is_some_and(|id| id / 100000 == class))
            .context("farm storage building not found")?;
        let data = u32::try_from(home.c["Objects"][index]["ID"].as_u64().unwrap())?;
        if let Some(rank) = self.upgrade_storage(home, data)? {
            home.c["Objects"][index]["Rank"] = json!(rank);
        }
        Ok(())
    }

    /// Charge a storage upgrade and return the new rank.
    fn upgrade_storage(&mut self, home: &mut HomeData, data: u32) -> Result<Option<u32>> {
        // Storage-style upgrades (0xdeae2). The rank lives in an
        // avatar stat, read as max(1, rank) by 0x65d2fe: a missing rank is
        // level 1. Each of the base row's CollectionTool1..3 costs that
        // many units, unless its upgrade bit is set (see command 39,
        // context -24): the bit is then spent instead, and the whole bits
        // stat is reset afterwards. No coins. The new rank is rank + 1,
        // or 2 from a missing rank.
        let Some(upgrade) = StorageUpgrade::of(data) else {
            self.unknown("upgrade target cost/state unknown");
            return Ok(None);
        };
        let rank_id = stat(upgrade.rank)?;
        let rank = home.avatar_stats.get(&rank_id).copied().unwrap_or(0).max(1);
        if let Some((tools, levels)) = upgrade.tools(data)? {
            ensure!((rank as usize) < levels, "storage upgrade already at maximum");
            let bits_id = upgrade.bits.map(stat).transpose()?;
            let bits = bits_id
                .and_then(|id| home.avatar_stats.get(&id).copied())
                .unwrap_or(0);
            for (bit, tool) in tools.into_iter().enumerate() {
                match tool {
                    Some(id) if bits & (1 << bit) == 0 => self.spend_item(home, id, rank)?,
                    _ => {}
                }
            }
            if let Some(id) = bits_id.filter(|_| bits != 0) {
                home.avatar_stats.insert(id, 0);
            }
        } else {
            self.unknown("upgrade cost for this building unknown; rank applied without charge");
        }
        let next = rank.checked_add(1).context("upgrade rank overflow")?;
        home.avatar_stats.insert(rank_id, next);
        Ok(Some(next))
    }

    /// Command 39, context -24: "buy missing" on the upgrade screen
    /// (0x4cfc22, branch at 0x4d00cf), after the caller has charged the
    /// diamonds. `building` (targetA) is the building's data ID. Each bought
    /// tool sets its slot's upgrade bit, and the player's stock of
    /// that tool, held plus bought, goes into the slot: storage
    /// drops to 0 and the bought units are not added. The next
    /// upgrade then does not charge that tool.
    pub(super) fn buy_missing_upgrade_tools(
        &mut self,
        home: &mut HomeData,
        items: &[Value],
        building: u32,
    ) -> Result<()> {
        let upgrade = StorageUpgrade::of(building)
            .filter(|u| u.bits.is_some())
            .context("upgrade tool purchase target is not a storage building")?;
        let (tools, _) = upgrade.tools(building)?.context("storage tools missing")?;
        let bits_id = stat(upgrade.bits.unwrap())?;
        let mut bits = home.avatar_stats.get(&bits_id).copied().unwrap_or(0);
        for item in items {
            let id = item[0].as_u64().unwrap() as u32;
            match tools.iter().position(|tool| *tool == Some(id)) {
                Some(slot) => {
                    bits |= 1 << slot;
                    home.avatar_stats.insert(id, 0);
                }
                None => self.unknown(format!("data ID {id} is not an upgrade tool of {building}; diamonds charged, item skipped")),
            }
        }
        home.avatar_stats.insert(bits_id, bits);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::tests::run;

    fn bakery_home(rank: Option<u64>) -> HomeData {
        let mut home = crate::game::starter::new_home().unwrap();
        let mut bakery = json!({"ID": 600000, "X": 10, "Y": 10, "ProductionTime": 39000});
        if let Some(rank) = rank {
            bakery["Rank"] = json!(rank);
        }
        home.c["Objects"].as_array_mut().unwrap().push(bakery);
        home.avatar_stats.insert(crate::game::home::DIAMONDS, 200);
        home
    }

    #[test]
    fn production_slots_charge_each_price_and_persist_rank_after_reload() {
        use crate::game::home::DIAMONDS;
        let mut home = bakery_home(None);
        let mut balance = 200;
        for (index, price) in [6, 9, 12, 15, 18, 21, 24].into_iter().enumerate() {
            let mut replay = Replay::new(&home).unwrap();
            run(&mut replay, &mut home, 11, vec![json!(600000), json!(0), json!(index + 1)]);
            balance -= price;
            let saved = serde_json::to_vec(&home).unwrap();
            home = serde_json::from_slice(&saved).unwrap();
            let reloaded = Replay::new(&home).unwrap();
            let bakery = &reloaded.objects[reloaded.position(600000).unwrap()].value;
            assert_eq!(bakery["Rank"], index + 2);
            assert_eq!(bakery["ProductionTime"], 39000);
            assert_eq!(home.avatar_stats[&DIAMONDS], balance);
        }
    }

    #[test]
    fn production_slot_rejections_preserve_state_and_later_commands_run() {
        use crate::game::home::{DIAMONDS, FREE_DIAMONDS};
        for (rank, diamonds, message) in [
            (None, 5, "insufficient diamonds"),
            (Some(8), 200, "already at maximum"),
            (Some(999), 200, "already at maximum"),
        ] {
            let mut home = bakery_home(rank);
            home.avatar_stats.insert(DIAMONDS, diamonds);
            home.avatar_stats.remove(&FREE_DIAMONDS);
            let mut replay = Replay::new(&home).unwrap();
            let before = replay.objects[replay.position(600000).unwrap()].value.clone();
            let bytes = crate::replay::tests::turn(10, &[vec![11, 600000, 0, 1], vec![2, 400000, 2]]);
            let notes = replay.apply(&mut home, &EndClientTurn::parse(&bytes).unwrap(), &bytes);
            assert!(notes.iter().any(|n| n.contains(message)), "{notes:?}");
            assert_eq!(replay.objects[replay.position(600000).unwrap()].value, before);
            assert_eq!(home.avatar_stats[&DIAMONDS], diamonds);
            assert_eq!(home.avatar_stats[&400001], 2, "later harvest still runs");
        }
    }

    #[test]
    fn production_slot_zero_rank_defaults_to_one_and_type_one_is_unresolved() {
        let mut home = bakery_home(Some(0));
        let mut replay = Replay::new(&home).unwrap();
        run(&mut replay, &mut home, 11, vec![json!(600000), json!(0), json!(1)]);
        let before = home.clone();
        run(&mut replay, &mut home, 11, vec![json!(600000), json!(1), json!(2)]);
        assert_eq!(home.c, before.c);
        assert_eq!(home.avatar_stats, before.avatar_stats);
        assert!(replay.warnings.iter().any(|(_, n)| n.contains("not a slot purchase")));
        assert_eq!(replay.objects[replay.position(600000).unwrap()].value["Rank"], 2);
    }

    #[test]
    fn _upgrade_without_tools_rolls_back_and_later_harvest_runs() {
        let mut home = crate::game::starter::new_home().unwrap();
        let mut state = Replay::new(&home).unwrap();
        let bytes = crate::replay::tests::turn(10, &[vec![11, 1800000, 0, 1], vec![2, 400000, 2]]);
        let notes = state.apply(&mut home, &EndClientTurn::parse(&bytes).unwrap(), &bytes);
        assert!(notes.iter().any(|n| n.contains("insufficient inventory")));
        assert!(!home.avatar_stats.contains_key(&1900006));
        assert_eq!(home.avatar_stats[&400001], 2);
        assert_eq!(home.avatar_stats[&1900003], 1);
    }

    fn storage_tools(names: [&str; 3]) -> [u32; 3] {
        names.map(|name| crate::game::starter::resolve(name).unwrap().0)
    }

    #[test]
    fn silo_upgrade_charges_rank_tools_and_raises_capacity_after_reload() {
        let mut home = crate::game::starter::new_home().unwrap();
        let tools = storage_tools(["Nail", "Screw", "Wood Panel"]);
        home.avatar_stats.extend(tools.map(|id| (id, 4)));
        let mut replay = Replay::new(&home).unwrap();
        // A missing rank is level 1: the first upgrade costs 1 of each tool
        // and lands on rank 2, the second costs 2 and lands on rank 3.
        run(&mut replay, &mut home, 11, vec![json!(1800000), json!(0), json!(1)]);
        assert_eq!(home.avatar_stats[&1900006], 2);
        for tool in tools {
            assert_eq!(home.avatar_stats[&tool], 3);
        }
        run(&mut replay, &mut home, 11, vec![json!(1800000), json!(0), json!(2)]);
        assert_eq!(home.avatar_stats[&1900006], 3);
        for tool in tools {
            assert_eq!(home.avatar_stats[&tool], 1);
        }
        let silo = home.c["Objects"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["ID"] == 1800000)
            .unwrap();
        assert_eq!(silo["Rank"], 3);
        // Rank 3 is the silos table's third row: capacity 100, not 50.
        let crop = 400001;
        home.avatar_stats.retain(|id, _| ![4, 61].contains(&(id / 100000)));
        assert!(super::super::production::storage_room(&home, crop, 100).unwrap());
        assert!(!super::super::production::storage_room(&home, crop, 101).unwrap());
    }

    #[test]
    fn buy_missing_silo_tools_sets_bits_and_upgrade_skips_them() {
        // The live capture: three "buy missing" purchases, then the upgrade.
        use crate::game::home::DIAMONDS;
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.insert(DIAMONDS, 100);
        let tools = storage_tools(["Nail", "Screw", "Wood Panel"]);
        let mut replay = Replay::new(&home).unwrap();
        for (tick, tool) in [95, 107, 119].into_iter().zip(tools) {
            run(
                &mut replay,
                &mut home,
                39,
                vec![json!([[tool, 1]]), json!(-24), json!(1800000), json!(1800000), json!(tick)],
            );
        }
        let bits = stat("SiloUpgradeBits").unwrap();
        assert_eq!(home.avatar_stats[&bits], 0b111);
        assert!(home.avatar_stats[&DIAMONDS] < 100, "diamonds are charged");
        for tool in tools {
            assert_eq!(home.avatar_stats[&tool], 0, "bought tools go into the slot, not storage");
        }
        run(&mut replay, &mut home, 11, vec![json!(1800000), json!(0), json!(153)]);
        assert_eq!(home.avatar_stats[&1900006], 2);
        assert_eq!(home.avatar_stats[&bits], 0);
    }

    #[test]
    fn buy_missing_moves_held_tools_into_the_slot() {
        use crate::game::home::DIAMONDS;
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.insert(DIAMONDS, 100);
        let [bolt, plank, tape] = storage_tools(["Bolt", "Plank", "Duct Tape"]);
        home.avatar_stats.extend([(bolt, 1), (plank, 2), (tape, 2)]);
        home.avatar_stats.insert(stat("WarehouseRank").unwrap(), 2);
        let mut replay = Replay::new(&home).unwrap();
        // Rank 2 needs 2 of each: one bolt is held, the other is bought.
        run(
            &mut replay,
            &mut home,
            39,
            vec![json!([[bolt, 1]]), json!(-24), json!(1400000), json!(1400000), json!(1)],
        );
        assert_eq!(home.avatar_stats[&bolt], 0);
        assert_eq!(home.avatar_stats[&stat("WarehouseUpgradeBits").unwrap()], 0b001);
        run(&mut replay, &mut home, 11, vec![json!(1400000), json!(0), json!(2)]);
        assert_eq!([bolt, plank, tape].map(|id| home.avatar_stats[&id]), [0, 0, 0]);
        assert_eq!(home.avatar_stats[&stat("WarehouseRank").unwrap()], 3);
    }

    #[test]
    fn barn_upgrade_bits_waive_tools_and_reset() {
        let mut home = crate::game::starter::new_home().unwrap();
        let tools = storage_tools(["Bolt", "Plank", "Duct Tape"]);
        home.avatar_stats.extend(tools.map(|id| (id, 2)));
        home.avatar_stats.insert(stat("WarehouseRank").unwrap(), 2);
        home.avatar_stats.insert(stat("WarehouseUpgradeBits").unwrap(), 0b010);
        let mut replay = Replay::new(&home).unwrap();
        run(&mut replay, &mut home, 11, vec![json!(1400000), json!(0), json!(1)]);
        assert_eq!(home.avatar_stats[&stat("WarehouseRank").unwrap()], 3);
        assert_eq!(home.avatar_stats[&stat("WarehouseUpgradeBits").unwrap()], 0);
        assert_eq!(
            tools.map(|id| home.avatar_stats[&id]),
            [0, 2, 0],
            "the plank's bit was set, so only bolt and duct tape cost 2"
        );
    }

    #[test]
    fn service_upgrade_and_pet_feed_use_table_materials() {
        let mut home = crate::game::starter::new_home().unwrap();
        home.c["Objects"].as_array_mut().unwrap().extend([
            json!({"ID": 13400000, "X": 10, "Y": 10}),
            json!({"ID": 7900000, "X": 9, "Y": 9, "Bowls": [false, false, false]}),
            json!({"ID": 7800000, "X": 10, "Y": 11, "State": 5}),
        ]);
        let mut replay = Replay::new(&home).unwrap();
        let tools = ["Bolt", "Duct Tape", "Stone Block"]
            .map(|name| crate::game::starter::resolve(name).unwrap().0);
        home.avatar_stats.extend(tools.map(|id| (id, 3)));
        let milk = crate::game::starter::resolve("Milk").unwrap().0;
        home.avatar_stats.insert(milk, 2);
        run(
            &mut replay,
            &mut home,
            11,
            vec![json!(13400000), json!(1), json!(1)],
        );
        run(&mut replay, &mut home, 86, vec![json!(7900000), json!(2)]);
        for tool in tools {
            assert_eq!(home.avatar_stats[&tool], 1);
        }
        assert_eq!(home.avatar_stats[&milk], 1);
        assert_eq!(home.c["Objects"].as_array().unwrap().iter().find(|o| o["ID"] == 7900000).unwrap()["Bowls"],
            json!([true, false, false]));
        assert_eq!(home.avatar_stats[&stat("PetFeedCount").unwrap()], 1);
        let reloaded = Replay::new(&home).unwrap();
        let index = reloaded.position(13400000).unwrap();
        assert_eq!(
            reloaded.objects[index].state["ServiceUpgrades"]["ServiceSlots"],
            1
        );
    }
}
