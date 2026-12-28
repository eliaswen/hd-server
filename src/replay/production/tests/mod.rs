use super::*;
use crate::protocol::{messages::OwnHomeData, Message};

mod construction;
mod mining;
mod queues;

fn farm(level: u32) -> HomeData {
    let mut home = crate::game::starter::new_home().unwrap();
    home.avatar_stats.extend([
        (1900002, level),
        (1900001, 10),
        (1900015, 0),
        (400001, 20),
        (400002, 10),
    ]);
    let objects = home.c["Objects"].as_array_mut().unwrap();
    for o in objects.iter_mut() {
        if o["ID"] == 2100003 {
            o["ID"] = json!(1100000);
            o.as_object_mut().unwrap().remove("TargetData");
        }
    }
    objects.extend([
        json!({"ID":1300000,"X":14,"Y":22,"AnimalHabitatIndex":0,"Fed":false}),
        json!({"ID":600000,"X":25,"Y":25}),
        json!({"ID":600001,"X":28,"Y":25}),
    ]);
    home
}

fn apply(
    state: &mut Replay,
    home: &mut HomeData,
    tick: u32,
    commands: &[Vec<u32>],
) -> Vec<ReplayNote> {
    let bytes = crate::replay::tests::turn(tick, commands);
    let turn = EndClientTurn::parse(&bytes).unwrap();
    assert_eq!(turn.decoded.len(), commands.len());
    state.apply(home, &turn, &bytes)
}

fn object(home: &HomeData, id: u32) -> &Value {
    home.c["Objects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["ID"] == id)
        .unwrap()
}
