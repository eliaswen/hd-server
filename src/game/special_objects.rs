//! Positions of objects fixed to the own-farm map by the client's loader.
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::OnceLock};

// Object classes use these keys in the level document's SpecialObjects section;
// several keys differ from the corresponding data table's row name.
const CLASSES: &[(u32, &str)] = &[
    (2, "Car"),
    (10, "House"),
    (32, "OrderTable"),
    (35, "RoadsideShop"),
    (40, "MailBox"),
    (56, "Dock"),
    (63, "Mine"),
    (71, "BoyBox"),
    (73, "MovieTicket"),
    (74, "SpinWheelCar"),
    (88, "BoatScoreBoard"),
    (91, "GiftMailBox"),
    (92, "Gift"),
    (95, "FishingBoat"),
    (103, "EventBoard"),
    (124, "NeighborhoodBuilding"),
    (130, "Drasine"),
    (157, "TownRequestBoard"),
    (163, "Derby"),
    (174, "NeighborhoodDonationsArea"),
    (175, "NeighborhoodRequestBoard"),
    (178, "HelperHouse"),
    (182, "HelperCollectionArea"),
    (204, "RenovatorStand"),
    (223, "BoardgameMapObject"),
];

fn positions() -> &'static BTreeMap<u32, (i32, i32)> {
    static POSITIONS: OnceLock<BTreeMap<u32, (i32, i32)>> = OnceLock::new();
    POSITIONS.get_or_init(|| {
        let records: Vec<Vec<String>> = serde_json::from_str(
            &crate::data::resource_data::load("starter/level_0.json"),
        ).expect("invalid starter level document");
        let rows = records.iter().skip_while(|row| {
            row.first().map(String::as_str) != Some("SpecialObjects")
        });
        // Skip the section name, column names and column types.
        let mut positions = BTreeMap::new();
        for row in rows.skip(3).take_while(|row| {
            row.first().is_none_or(String::is_empty)
        }) {
            let [_, name, x, y, ..] = row.as_slice() else { continue };
            let Some(&(class, _)) = CLASSES.iter().find(|(_, key)| *key == name) else {
                continue;
            };
            let x = x.parse().expect("invalid SpecialObjects X");
            let y = y.parse().expect("invalid SpecialObjects Y");
            positions.insert(class, (x, y));
        }
        positions
    })
}

/// The client uses the fixed position for every data row of the mapped class.
pub(crate) fn position(data_id: u32) -> Option<(i32, i32)> {
    positions().get(&(data_id / 100000)).copied()
}

/// Apply the map's fixed position while preserving the saved object state.
pub(crate) fn normalize(object: &mut Value) {
    let Some(id) = object["ID"].as_u64().and_then(|id| u32::try_from(id).ok()) else {
        return;
    };
    if let Some((x, y)) = position(id) {
        object["X"] = json!(x);
        object["Y"] = json!(y);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starter_and_existing_home_delivery_use_fixed_positions() {
        let mut home = crate::game::starter::new_home().unwrap();
        let objects = home.c["Objects"].as_array_mut().unwrap();
        let house = objects.iter_mut().find(|o| o["ID"] == 1000000).unwrap();
        assert_eq!((house["X"].as_i64(), house["Y"].as_i64()), (Some(15), Some(14)));
        let broken_parts = house["BrokenParts"].clone();
        house["X"] = json!(16);
        house["Y"] = json!(15);
        let shop = objects.iter_mut().find(|o| o["ID"] == 3500000).unwrap();
        shop["X"] = json!(26);
        shop["Y"] = json!(40);
        let shop_timers = shop["AITimer"].clone();

        let delivered = crate::replay::orders::prepare(home).unwrap();
        let objects = delivered.c["Objects"].as_array().unwrap();
        let house = objects.iter().find(|o| o["ID"] == 1000000).unwrap();
        assert_eq!((house["X"].as_i64(), house["Y"].as_i64()), (Some(15), Some(14)));
        assert_eq!(house["BrokenParts"], broken_parts);
        let shop = objects.iter().find(|o| o["ID"] == 3500000).unwrap();
        assert_eq!((shop["X"].as_i64(), shop["Y"].as_i64()), (Some(12), Some(32)));
        assert_eq!(shop["AITimer"], shop_timers);
    }

    #[test]
    fn all_special_objects_use_the_fixed_own_farm_tiles() {
        let expected = [
            (2, 17, 21), (10, 15, 14), (32, 14, 19), (35, 12, 32),
            (40, 19, 32), (56, -4, 13), (63, 18, -3), (71, 26, 33),
            (73, 19, 33), (74, 22, 37), (88, -1, 15), (91, 21, 32),
            (92, 15, 17), (95, -3, 19), (103, 10, 33), (124, 9, 37),
            (130, 20, 42), (157, 23, 41), (163, 14, 37), (174, 10, 40),
            (175, 15, 41), (178, 21, -13), (182, 19, -6), (204, 26, 40),
            (223, 6, 33),
        ];
        assert_eq!(positions().len(), expected.len());
        for (class, x, y) in expected {
            let id = class * 100000 + 1;
            let mut object = json!({"ID":id,"X":99,"Y":98,"State":3,"Timer":{"TicksLeft":10}});
            normalize(&mut object);
            assert_eq!(object, json!({"ID":id,"X":x,"Y":y,"State":3,"Timer":{"TicksLeft":10}}));
        }
        let mut movable = json!({"ID":600000,"X":7,"Y":8});
        normalize(&mut movable);
        assert_eq!(movable, json!({"ID":600000,"X":7,"Y":8}));
    }
}
