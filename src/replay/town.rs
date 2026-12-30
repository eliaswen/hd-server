//! The player's own town. Its starting layout comes from the resources and is
//! kept in the account's replay extensions, apart from the farm.
use super::*;
use std::path::Path;

mod simulation;
#[cfg(test)]
mod simulation_tests;
mod visitors;
pub(crate) use simulation::catch_up;
pub(super) use simulation::{finish_timers, Run};

pub(crate) const DOCUMENT: &str = "Town";
/// When the town was last saved, in milliseconds.
pub(crate) const SAVED_AT: &str = "TownSavedAtMs";
/// The town's starting layout in the resources, which only the first visit reads.
const LAYOUT: &str = "train_station_0.csv";
const REPUTATION_LEVEL: u32 = 1900105;
/// Tiles of the town map.
pub(super) const SIZE: (i32, i32) = (60, 32);

/// Gives the account a town with the objects the client adds to it, and the
/// reputation level the client starts it with. A saved town is never replaced,
/// and errors leave the home unchanged.
pub(crate) fn prepare(home: &mut HomeData) -> Result<()> {
    let mut next = home.clone();
    prepare_from(&mut next, &crate::data::resource_data::path(LAYOUT))?;
    simulation::add_fixed_objects(&mut next)?;
    *home = next;
    Ok(())
}

fn prepare_from(home: &mut HomeData, path: &Path) -> Result<()> {
    let saved = &home.replay_state[DOCUMENT];
    if saved.is_null() {
        home.replay_state[DOCUMENT] = read_layout(path)?;
    } else {
        ensure!(saved["Objects"].is_array(), "town has no Objects array");
    }
    let level = home.avatar_stats.entry(REPUTATION_LEVEL).or_default();
    *level = (*level).max(1);
    Ok(())
}

/// Data ID of a named town hall or town obstacle.
fn data_id(name: &str) -> Result<u32> {
    for (class, table) in [(138, "town_halls"), (5, "forests")] {
        let rows = tables().get(table).with_context(|| format!("{table} definitions missing"))?;
        if let Some(index) = named_data_rows(rows).position(|row| row["Name"] == name) {
            return Ok(class * 100_000 + index as u32);
        }
    }
    anyhow::bail!("unknown town object: {name}")
}

fn read_layout(path: &Path) -> Result<Value> {
    let mut reader = csv::ReaderBuilder::new().has_headers(false).flexible(true)
        .from_path(path).with_context(|| format!("opening {LAYOUT}"))?;
    let mut section = String::new();
    let (mut width, mut height) = (0, 0);
    let mut id = None;
    let mut objects = Vec::new();
    for row in reader.records() {
        let row = row?;
        if let Some(marker) = row.get(0).filter(|s| !s.is_empty()) {
            section = marker.to_owned();
            continue;
        }
        if row.iter().all(str::is_empty) { continue; }
        let cell = |index| row.get(index).unwrap_or_default();
        match section.as_str() {
            // One type row with a cell per column, then one row per tile row.
            "TileMap" if cell(1) == "int" => width = row.iter().filter(|s| *s == "int").count() as u32,
            "TileMap" if width > 0 => height += 1,
            "Objects" if !cell(1).is_empty() => id = Some(data_id(cell(1))?),
            "Objects" if !matches!(cell(2), "X" | "int") => {
                let coordinate = |index, limit: u32| -> Result<u32> {
                    let text = cell(index);
                    let value = if text.is_empty() { 0 } else {
                        text.parse().with_context(|| format!("invalid town coordinate: {text}"))?
                    };
                    ensure!(value < limit, "town object outside the map");
                    Ok(value)
                };
                let id = id.context("town object has no name")?;
                let mut object = json!({"ID": id, "X": coordinate(2, width)?, "Y": coordinate(3, height)?});
                match cell(4) {
                    "TRUE" => object["Mirrored"] = json!(true),
                    "" | "FALSE" => {}
                    other => anyhow::bail!("invalid Mirrored value: {other}"),
                }
                objects.push(object);
            }
            _ => {}
        }
    }
    ensure!(objects.iter().filter(|o| o["ID"] == 13800000).count() == 1, "town needs one Town Hall");
    Ok(json!({"TileMapWidth": width, "TileMapHeight": height, "ObjectVersion": 0, "Objects": objects}))
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPUTATION: u32 = 1900105;

    /// A made-up layout in the resource's shape.
    fn layout(objects: &str) -> String {
        format!("TileMap,,,,\n,t,t,t,t\n,int,int,int,int\n,1,1,1,1\n,1,1,1,1\n,1,1,1,1\n\
            SpecialObjects,,,,\n,Name,X,Y,\n,String,int,int,\n,Drasine,1,1,\n\
            Objects,,,,\n{objects}Sounds,,,,\n,Name,,,\n,ignored,,,\n")
    }

    fn block(name: &str, rows: &str) -> String {
        format!(",{name},,,\n,,X,Y,Mirrored\n,,int,int,boolean\n{rows}")
    }

    fn file(tag: &str, contents: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("hd-town-{tag}-{}.csv", std::process::id()));
        std::fs::write(&path, contents).unwrap();
        path
    }

    #[test]
    fn first_visit_saves_the_layout_and_starting_reputation() {
        let path = file("first", &layout(&(block("Town Hall", ",,2,1,\n")
            + &block("rock_2x2_01", ",,,2,TRUE\n,,3,,FALSE\n"))));
        let mut home = HomeData::default();
        prepare_from(&mut home, &path).unwrap();
        std::fs::remove_file(path).unwrap();
        assert_eq!(home.replay_state["Town"], json!({
            "TileMapWidth": 4, "TileMapHeight": 3, "ObjectVersion": 0,
            "Objects": [
                {"ID": 13800000, "X": 2, "Y": 1},
                {"ID": 500001, "X": 0, "Y": 2, "Mirrored": true},
                {"ID": 500001, "X": 3, "Y": 0},
            ],
        }));
        assert_eq!(home.avatar_stats[&REPUTATION], 1);
    }

    #[test]
    fn farm_replay_preserves_a_town_created_after_login() {
        let mut home = crate::game::starter::new_home().unwrap();
        let mut replay = Replay::new(&home).unwrap();
        let town = json!({"Objects":[{"ID":13800000,"X":13,"Y":8}]});
        home.replay_state[DOCUMENT] = town.clone();
        replay.save_objects(&mut home);
        assert_eq!(home.replay_state[DOCUMENT], town);
    }

    #[test]
    fn a_saved_town_is_kept_without_reading_the_layout() {
        let mut home = HomeData::default();
        let saved = json!({"Objects": [{"ID": 13800000, "Rank": 2}]});
        home.replay_state["Town"] = saved.clone();
        home.avatar_stats.insert(REPUTATION, 3);
        prepare_from(&mut home, Path::new("/nonexistent")).unwrap();
        assert_eq!(home.replay_state["Town"], saved);
        assert_eq!(home.avatar_stats[&REPUTATION], 3);
    }

    #[test]
    fn invalid_towns_leave_the_home_unchanged() {
        let hall = block("Town Hall", ",,1,1,\n");
        let cases = [
            layout(""),
            layout(&block("rock_1x1_01", ",,1,1,\n")),
            layout(&(hall.clone() + &block("no_such_object", ",,1,1,\n"))),
            layout(&(hall.clone() + &block("rock_1x1_01", ",,4,1,\n"))),
            layout(&(hall.clone() + &block("rock_1x1_01", ",,1,-1,\n"))),
            layout(&(hall.clone() + &block("rock_1x1_01", ",,1,1,maybe\n"))),
            layout(&(hall.clone() + &hall)),
            format!("Objects,,,,\n{hall}"),
        ];
        for (index, contents) in cases.iter().enumerate() {
            let path = file("invalid", contents);
            let mut home = HomeData::default();
            let before = home.clone();
            assert!(prepare_from(&mut home, &path).is_err(), "case {index}");
            assert_eq!(home, before, "case {index}");
            std::fs::remove_file(path).unwrap();
        }
        let mut home = HomeData::default();
        assert!(prepare_from(&mut home, Path::new("/nonexistent")).is_err());
        home.replay_state["Town"] = json!({});
        assert!(prepare_from(&mut home, Path::new("/nonexistent")).is_err());
    }

    #[test]
    #[ignore = "requires an authorized train_station_0.csv and its expected objects in TOWN_STARTER_OBJECTS"]
    fn first_visit_reads_the_external_layout() {
        let expected = std::env::var("TOWN_STARTER_OBJECTS").expect("TOWN_STARTER_OBJECTS");
        let expected: Value = serde_json::from_str(&std::fs::read_to_string(expected).unwrap()).unwrap();
        let mut home = HomeData::default();
        prepare(&mut home).unwrap();
        let town = &home.replay_state["Town"];
        assert_eq!((&town["TileMapWidth"], &town["TileMapHeight"]), (&json!(60), &json!(32)));
        assert_eq!(town["Objects"], expected);
    }
}
