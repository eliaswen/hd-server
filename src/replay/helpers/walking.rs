//! Work predicates read by the hired helpers' movement state machine.
use super::*;

const HOUSE: u32 = 17800000;

impl Replay {
    pub(in crate::replay) fn helper_walk_inputs(&self, home: &HomeData) -> [world_rng::helpers::HelperInput; 2] {
        [0, 1].map(|index| self.helper_walk_input(home, index))
    }

    fn helper_walk_input(&self, home: &HomeData, index: usize) -> world_rng::helpers::HelperInput {
        let name = NAMES[index];
        let helper = self.objects.iter().find(|object| object.value["ID"] == HOUSE)
            .map(|object| &object.value[name]);
        let state = helper.and_then(|helper| helper["State"].as_i64())
            .and_then(|state| i32::try_from(state).ok()).unwrap_or_default();
        let declined = helper.is_some_and(|helper| helper["OfferDeclined"] == true);

        let goods = goods(index);
        let orders = helper.and_then(|helper| helper["Orders"].as_array());
        let short: Vec<_> = goods.iter().enumerate().filter_map(|(slot, &item)| {
            let order = orders.and_then(|orders| orders.get(slot)).and_then(Value::as_u64).unwrap_or(0);
            let stock = home.helper_inventory[index].get(&item).copied().unwrap_or(0);
            (u64::from(stock) < order).then_some(item)
        }).collect();
        let want = !short.is_empty();
        let blocked = short.iter().any(|&item| self.helper_item_blocked(home, index, item));
        let used: u64 = home.helper_inventory[index].iter()
            .filter(|&(&item, _)| index != 0 || item / 100000 != 16)
            .map(|(_, &amount)| u64::from(amount)).sum();
        let full = want && capacity(home, index).is_ok_and(|capacity| used >= u64::from(capacity));

        world_rng::helpers::HelperInput { state, declined, want, blocked, full }
    }

    fn helper_item_blocked(&self, home: &HomeData, index: usize, item: u32) -> bool {
        if index == 1 {
            return !self.helper_can_make(home, item) && !self.helper_in_building(item);
        }

        let Ok(item_row) = definition(item) else { return true; };
        let item_name = item_row.get("Name").map(String::as_str).unwrap_or_default();
        let animal = named_data_rows(&tables()[&type_tables()[&13]]).enumerate()
            .find(|(_, row)| row.get("Good").is_some_and(|good| good == item_name));
        let Some((animal_index, animal)) = animal else { return true; };
        let feed = animal.get("Feed").and_then(|name| crate::game::starter::resolve(name).ok()).map(|(id, _)| id);
        let Some(feed) = feed else { return true; };

        if available(home, feed) >= 1 { return false; }
        let animal_id = 1300000 + animal_index as u32;
        if self.objects.iter().any(|object| object.value["ID"] == animal_id
            && object.value["Fed"] == true)
        {
            return false;
        }
        !self.helper_can_make(home, feed) && !self.helper_in_building(feed)
    }

    // Native 0x1f35a0 -> 0xb0f14 counts main stock plus the helper map
    // selected by the ingredient type, including the other helper's goods.
    fn helper_can_make(&self, home: &HomeData, item: u32) -> bool {
        production::recipe(item).is_ok_and(|recipe| recipe.iter().all(|&(ingredient, count)| {
            let crop_reserve = if (ingredient / 100000 == 4 && ingredient != 400000)
                || ingredient / 100000 == 61 { 10 } else { 0 };
            available(home, ingredient) >= count.saturating_add(crop_reserve)
        }))
    }

    fn helper_in_building(&self, item: u32) -> bool {
        let Ok(row) = definition(item) else { return false; };
        let Some(building) = row.get("ProcessingBuilding")
            .filter(|name| !name.is_empty())
            .and_then(|name| crate::game::starter::resolve(name).ok())
            .map(|(id, _)| id) else { return false; };
        self.objects.iter().filter(|object| object.value["ID"] == building).any(|object| {
            ["Productions", "FinishedProductions"].into_iter().any(|key| {
                object.value.pointer(&format!("/ProductionList/{key}"))
                    .and_then(Value::as_array).is_some_and(|slots| slots.iter().any(|slot| {
                        slot.as_u64().is_some_and(|id| id == u64::from(item)) || slot["ID"].as_u64() == Some(u64::from(item))
                    }))
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn helper_house(home: &mut HomeData, caretaker_orders: Vec<u32>, miller_orders: Vec<u32>) {
        let objects = home.c["Objects"].as_array_mut().unwrap();
        objects.retain(|object| object["ID"] != HOUSE);
        objects.push(json!({
            "ID": HOUSE,
            "Caretaker": {"State": 2, "OfferDeclined": false, "Orders": caretaker_orders},
            "Miller": {"State": 2, "OfferDeclined": false, "Orders": miller_orders},
        }));
    }

    fn zeros(index: usize) -> Vec<u32> { vec![0; goods(index).len()] }

    #[test]
    fn predicates_include_helper_inventory_demand_and_storage_capacity() {
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.retain(|&id, _| id == 1900002);
        home.avatar_stats.insert(1900002, 45);
        home.c["Objects"].as_array_mut().unwrap().retain(|object| {
            object["ID"].as_u64().is_none_or(|id| id / 100000 != 13)
        });
        let mut caretaker_orders = zeros(0);
        caretaker_orders[0] = 2;
        let egg = goods(0)[0];
        home.avatar_stats.insert(egg, 100);
        let miller_orders = zeros(1);
        helper_house(&mut home, caretaker_orders, miller_orders);
        let replay = Replay::new(&home).unwrap();

        let [caretaker, miller] = replay.helper_walk_inputs(&home);
        assert!(caretaker.want);
        assert!(caretaker.blocked);
        assert!(!caretaker.full);
        assert!(!miller.want);

        let item = goods(0)[0];
        let capacity = capacity(&home, 0).unwrap();
        home.c["Objects"].as_array_mut().unwrap().iter_mut()
            .find(|object| object["ID"] == HOUSE).unwrap()["Caretaker"]["Orders"][0] = json!(capacity + 1);
        home.helper_inventory[0].insert(item, capacity);
        let replay = Replay::new(&home).unwrap();
        let caretaker = replay.helper_walk_inputs(&home)[0];
        assert!(caretaker.want);
        assert!(caretaker.full);

        home.helper_inventory[0].clear();
        let feed_name = definition(1300000).unwrap().get("Feed").unwrap();
        let feed = crate::game::starter::resolve(feed_name).unwrap().0;
        home.helper_inventory[0].insert(feed, capacity);
        let caretaker = replay.helper_walk_inputs(&home)[0];
        assert!(caretaker.want);
        assert!(!caretaker.full, "feed does not use caretaker storage capacity");
    }

    #[test]
    fn fed_animal_and_queued_miller_product_clear_blocked_predicate() {
        let mut home = crate::game::starter::new_home().unwrap();
        let mut caretaker_orders = zeros(0);
        caretaker_orders[0] = 1;
        let mut miller_orders = zeros(1);
        miller_orders[0] = 1;
        helper_house(&mut home, caretaker_orders, miller_orders);
        home.c["Objects"].as_array_mut().unwrap().push(json!({"ID": 1300000, "Fed": true}));

        let miller_item = goods(1)[0];
        let processing_building = crate::game::starter::resolve(
            definition(miller_item).unwrap().get("ProcessingBuilding").unwrap(),
        ).unwrap().0;
        home.c["Objects"].as_array_mut().unwrap().push(json!({
            "ID": processing_building,
            "ProductionList": {"Productions": [{"ID": miller_item}], "FinishedProductions": []},
        }));

        let replay = Replay::new(&home).unwrap();
        let [caretaker, miller] = replay.helper_walk_inputs(&home);
        assert!(!caretaker.blocked, "a fed matching animal satisfies caretaker work");
        assert!(!miller.blocked, "queued product satisfies miller work");
    }

    #[test]
    fn miller_can_use_caretakers_ingredient_stock() {
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.retain(|&id, _| id == 1900002);
        let caretaker_orders = zeros(0);
        let mut miller_orders = zeros(1);
        miller_orders[0] = 1;
        helper_house(&mut home, caretaker_orders, miller_orders);
        let milk = crate::game::starter::resolve("Milk").unwrap().0;
        home.helper_inventory[0].insert(milk, 1);

        let replay = Replay::new(&home).unwrap();
        assert!(!replay.helper_walk_inputs(&home)[1].blocked,
            "Miller can use milk in Caretaker storage");

        home.helper_inventory[0].clear();
        assert!(replay.helper_walk_inputs(&home)[1].blocked);
        home.avatar_stats.insert(milk, 1);
        assert!(!replay.helper_walk_inputs(&home)[1].blocked);
    }

    #[test]
    fn helper_and_boat_boundaries_match_small_step_advancement() {
        let mut initial = crate::game::starter::new_home().unwrap();
        initial.clock = 1_700_000_000;
        initial.avatar_stats.insert(1900002, 45);
        let caretaker_orders = zeros(0);
        let miller_orders = zeros(1);
        let objects = initial.c["Objects"].as_array_mut().unwrap();
        objects.retain(|object| object["ID"] != HOUSE && object["ID"] != 5800000);
        objects.push(json!({
            "ID": HOUSE,
            "Caretaker": {"State": 2, "OfferDeclined": false, "Orders": caretaker_orders,
                "Timer": {"StartSeconds": 1, "TicksLeft": 1}, "BoosterPendingState": -1},
            "Miller": {"State": 2, "OfferDeclined": false, "Orders": miller_orders,
                "Timer": {"StartSeconds": 1, "TicksLeft": 1000}, "BoosterPendingState": -1},
        }));
        objects.push(json!({"ID": 5800000, "State": 2, "StateTimer": 0}));

        let mut batch_home = initial.clone();
        let mut stepped_home = initial;
        let mut batch = Replay::new(&batch_home).unwrap();
        let mut stepped = Replay::new(&stepped_home).unwrap();
        let (mut batch_notes, mut stepped_notes) = (Vec::new(), Vec::new());
        batch.advance_farm(&mut batch_home, 40, &mut batch_notes);
        for tick in 1..=40 {
            stepped.advance_farm(&mut stepped_home, tick, &mut stepped_notes);
        }
        batch.save_objects(&mut batch_home);
        stepped.save_objects(&mut stepped_home);

        assert_eq!(batch_home.c["Objects"], stepped_home.c["Objects"]);
        assert_eq!(batch_home.avatar_stats, stepped_home.avatar_stats);
        assert_eq!(
            batch.worlds.iter().map(|world| (world.rng.state, world.rng.draws)).collect::<Vec<_>>(),
            stepped.worlds.iter().map(|world| (world.rng.state, world.rng.draws)).collect::<Vec<_>>(),
        );
        assert!(batch_notes.is_empty(), "{batch_notes:?}");
        assert!(stepped_notes.is_empty(), "{stepped_notes:?}");
        let caretaker = batch_home.c["Objects"].as_array().unwrap().iter()
            .find(|object| object["ID"] == HOUSE).unwrap();
        let boat = batch_home.c["Objects"].as_array().unwrap().iter()
            .find(|object| object["ID"] == 5800000).unwrap();
        assert_eq!(caretaker["Caretaker"]["State"], 3);
        assert_eq!(boat["State"], 5);
    }

    #[test]
    fn helper_hire_timer_does_not_expire_before_its_first_odd_tick() {
        let mut home = crate::game::starter::new_home().unwrap();
        let objects = home.c["Objects"].as_array_mut().unwrap();
        objects.retain(|object| object["ID"] != HOUSE);
        objects.push(json!({
            "ID": HOUSE,
            "Caretaker": {"State": 2, "Timer": {"StartSeconds": 1, "TicksLeft": 1}, "BoosterPendingState": -1},
            "Miller": {"State": 0},
        }));
        let mut replay = Replay::new(&home).unwrap();
        let mut notes = Vec::new();

        replay.advance_farm(&mut home, 1, &mut notes);
        replay.save_objects(&mut home);
        let house = home.c["Objects"].as_array().unwrap().iter()
            .find(|object| object["ID"] == HOUSE).unwrap();
        assert_eq!(house["Caretaker"]["State"], 2);

        replay.advance_farm(&mut home, 2, &mut notes);
        replay.save_objects(&mut home);
        let house = home.c["Objects"].as_array().unwrap().iter()
            .find(|object| object["ID"] == HOUSE).unwrap();
        assert_eq!(house["Caretaker"]["State"], 3);
        assert!(notes.is_empty(), "{notes:?}");
    }
}
