//! Turn headers and commands.
use super::*;

#[test]
fn typed_turns_stop_at_unknown_and_truncated_commands() {
    let mut w = Writer::new();
    w.vint(10).vint(20).vint(8);
    for vals in [
        vec![1, 400000, 400001, 3],
        vec![2, 400001, 4],
        vec![22, 400001, 4],
        vec![23, 400001, 4],
        vec![35, 3600000, 5],
        vec![34, 3600001, 6],
        vec![43, 4900000, 6],
        vec![305, 34, 3600002, 7],
    ] {
        for value in vals {
            w.vint(value);
        }
    }
    let bytes = w.into_bytes();
    let turn = EndClientTurn::parse(&bytes).unwrap();
    assert_eq!(turn.decoded.len(), 7);
    assert_eq!(turn.to_bytes(), bytes);
    assert_eq!(EndClientTurn::completed_tutorial_rows(&bytes), vec![1]);
    assert!(matches!(
        turn.decoded[0],
        TurnCommand::Plant {
            object_id: 400000,
            data_id: 400001,
            tick: 3
        }
    ));
    // An unknown command's apparent tutorial payload must never execute.
    let mut w = Writer::new();
    w.vint(0)
        .vint(0)
        .vint(2)
        .vint(305)
        .vint(34)
        .vint(3600017)
        .vint(1);
    let bytes = w.into_bytes();
    let turn = EndClientTurn::parse(&bytes).unwrap();
    assert!(turn.decoded.is_empty());
    assert_eq!(turn.raw_remainder, bytes[3..]);
    assert_eq!(turn.to_bytes(), bytes);
    assert!(EndClientTurn::completed_tutorial_rows(&bytes).is_empty());
    let truncated = [0, 0, 1, 34, 0x80];
    let turn = EndClientTurn::parse(&truncated).unwrap();
    assert!(turn.decoded.is_empty());
    assert_eq!(turn.raw_remainder, [34, 0x80]);
    assert_eq!(turn.to_bytes(), truncated);
    // Signed command ID/tick values are represented as int32, not quantities.
    let signed = [0, 0, 1, 2, 0x7f, 0x40];
    let turn = EndClientTurn::parse(&signed).unwrap();
    assert_eq!(
        turn.decoded,
        vec![TurnCommand::Harvest {
            object_id: -1,
            tick: -64
        }]
    );
    assert_eq!(turn.to_bytes(), signed);
}

#[test]
fn captured_turn_headers_and_opaque_payloads() {
    let first = [
        0xb0, 0x04, 0xc1, 0xe6, 0xbb, 0xa8, 0x00, 0x02, 0x22, 0x91, 0xba, 0xb7, 0x03, 0xb5,
        0x01, 0x23, 0x80, 0xba, 0xb7, 0x03, 0xb5, 0x01,
    ];
    let second = [0x8d, 0x0e, 0x93, 0x8d, 0x85, 0xad, 0x01, 0x00];
    let mut shared = Reader::new(&first);
    assert_eq!(shared.vint().unwrap(), 304);
    assert!(shared.vint().is_err());
    let mut shared = Reader::new(&second);
    assert_eq!(shared.vint().unwrap(), 909);
    assert_eq!(shared.vint().unwrap(), 181445459);
    let turn = EndClientTurn::parse(&first).unwrap();
    assert_eq!(
        (turn.a, turn.b, turn.n, turn.first_command_type),
        (304, 2_189_916_545, 2, Some(34))
    );
    assert_eq!(EndClientTurn::completed_tutorial_rows(&first), vec![17]);
    assert_eq!(turn.to_bytes(), first);
    assert_eq!(turn.rest, first[9..]);
    let turn = EndClientTurn::parse(&second).unwrap();
    assert_eq!(
        (turn.a, turn.b, turn.n, turn.first_command_type),
        (909, 181445459, 0, None)
    );
    assert!(turn.rest.is_empty());
    assert_eq!(turn_vint(&mut &[0x7f][..]), Some(u32::MAX));
    assert_eq!(turn_vint(&mut &[0xc0, 0x7f][..]), Some((-64_i32) as u32));
    for malformed in [&[][..], &[0x80][..], &[0, 0, 1][..], &[0xff; 8][..]] {
        assert!(EndClientTurn::parse(malformed).is_none());
    }
    // Unknown command payloads are kept byte-for-byte without decoding them.
    assert_eq!(
        EndClientTurn::parse(&[0, 0, 1, 1, 255, 255]).unwrap().rest,
        [255, 255]
    );
}
