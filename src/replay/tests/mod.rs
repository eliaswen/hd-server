use super::*;
use crate::protocol::{messages::OwnHomeData, stream::Writer, Message};

mod crops;
mod farm_objects;
mod progression;

pub(crate) fn without_offer_stats(stats: &BTreeMap<u32, u32>) -> BTreeMap<u32, u32> {
    stats.iter().filter(|(id, _)| !(1900069..=1900071).contains(*id)).map(|(&id, &value)| (id, value)).collect()
}

fn assert_same_except_offer_age(mut home: HomeData, mut expected: HomeData) {
    home.avatar_stats = without_offer_stats(&home.avatar_stats);
    expected.avatar_stats = without_offer_stats(&expected.avatar_stats);
    home.timer_saved_at_ms = None;
    expected.timer_saved_at_ms = None;
    assert_eq!(home, expected);
}

pub(crate) fn turn(a: u32, commands: &[Vec<u32>]) -> Vec<u8> {
    let mut w = Writer::new();
    w.vint(a).vint(0).vint(commands.len() as u32);
    for command in commands {
        for v in command {
            w.vint(*v);
        }
    }
    w.into_bytes()
}

fn apply(
    state: &mut Replay,
    home: &mut HomeData,
    a: u32,
    commands: &[Vec<u32>],
) -> Vec<ReplayNote> {
    let bytes = turn(a, commands);
    let t = EndClientTurn::parse(&bytes).unwrap();
    assert_eq!(t.decoded.len(), commands.len());
    state.apply(home, &t, &bytes)
}

pub(super) fn schema_command(kind: u32, fields: Vec<Value>) -> TurnCommand {
    TurnCommand::Schema {
        command_type: kind,
        fields,
        raw: vec![],
    }
}
