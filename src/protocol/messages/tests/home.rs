//! Home snapshot layouts and JSON blobs.
use super::*;
use crate::protocol::messages::{blobs::*, home::*};
use flate2::{Compression, write::ZlibEncoder};
use serde_json::{Value, json};
use std::{collections::BTreeMap, io::Write};

#[test]
fn roadside_avatar_stands_match_the_documented_wire_bytes() {
    let mut home = OwnHomeData {
        roadside_stands: vec![
            RoadsideStand { item: 400001, quantity: 3, price: 10, ..Default::default() },
            RoadsideStand { item: 1500000, quantity: 1, price: 8, buyer: Some(12345), advertised: true },
        ],
        ..Default::default()
    };
    let bytes = home.to_bytes();
    let expected = [2, 0, 10, 3, 0x81, 0xea, 0x30, 1, 0, 0, 0, 0, 0, 0, 0x30, 0x39, 1, 8, 1, 0xa0, 0x8d, 0xb7, 1];
    assert_eq!(&bytes[368..368 + expected.len()], &expected);
    assert_eq!(bytes[395 + expected.len() - 1], 1);
    assert_eq!(OwnHomeData::from_bytes(&bytes).unwrap(), home);
    home.helper_inventory[0].insert(1500000, 4);
    home.helper_inventory[1].insert(2300000, 17);
    home.roadside_stands.push(RoadsideStand { item: 400002, quantity: 1, price: 1, advertised: true, ..Default::default() });
    assert_eq!(OwnHomeData::from_bytes(&home.to_bytes()).unwrap(), home);
}

#[test]
fn visit_home_layouts_and_prefix_validation() {
    let blobs = [json!({"a":1}), json!({"text":"été"}), json!({"Objects":[]})];
    let empty = OwnHomeData {
        farm_name: Some(String::new()),
        blobs: blobs.clone(),
        ..OwnHomeData::default()
    };
    check_home_layout(
        &AiHomeData {
            home: empty.clone(),
        }
        .to_bytes(),
        &empty,
    );
    let home = OwnHomeData {
        avatar_stats: BTreeMap::from([
            (1900000, 12345),
            (1900001, 87),
            (1900002, 15),
            (1900003, 73),
            (400001, 52),
        ]),
        unlocked: crate::game::starter::unlocks(15),
        fields_unlocked: 0x7f,
        tutorial_words: [1, 2, 3, 4, 5, 6],
        farm_name: Some("Visiting farmer".into()),
        blobs: blobs.clone(),
        ..OwnHomeData::default()
    };
    let ai = AiHomeData { home: home.clone() };
    let mut encoded = ai.to_bytes();
    assert_eq!(encoded, home.to_bytes());
    assert_eq!(AiHomeData::from_bytes(&encoded).unwrap(), ai);
    // The trailer still validates even when name/stats move its offsets.
    let presence = 395 + home.to_bytes().len()
        - OwnHomeData {
            blobs: blobs.clone(),
            ..OwnHomeData::default()
        }
        .to_bytes()
        .len();
    encoded[presence] = 0;
    assert!(AiHomeData::from_bytes(&encoded).is_err());
    let other = OtherHomeData {
        owner: OwnHomeData { farm_name: Some("Owner".into()), account_id: 4294967298,
            second_id: 4294967298, clock: 12345, ..Default::default() },
        visitor: OwnHomeData { farm_name: Some("Visitor".into()), account_id: 9,
            second_id: 9, ..Default::default() },
        blobs: blobs.clone(),
    };
    let mut encoded = other.to_bytes();
    assert_eq!(&encoded[12..28], &[0,0,0,1,0,0,0,2,0,0,0,1,0,0,0,2]);
    assert_eq!(OtherHomeData::from_bytes(&encoded).unwrap(), other);
    assert!(OwnHomeData::from_bytes(&encoded).is_err());
    encoded.pop();
    assert!(OtherHomeData::from_bytes(&encoded).is_err());
}

fn check_home_layout(bytes: &[u8], home: &OwnHomeData) {
    let mut r = Reader::new(bytes);
    let mut prefix = [0; 411];
    prefix[395] = 1;
    prefix[own_home_bitset_offset(4)..own_home_bitset_offset(4) + 4]
        .copy_from_slice(&home.fields_unlocked.to_be_bytes());
    for (index, word) in home.tutorial_words.iter().enumerate() {
        let start = own_home_bitset_offset(36) + index * 4;
        prefix[start..start + 4].copy_from_slice(&word.to_be_bytes());
    }
    assert_eq!(r.raw(411).unwrap(), prefix);
    for expected in &home.blobs {
        let total = r.int().unwrap() as usize;
        assert!(total >= 4);
        let size = u32::from_le_bytes(r.array().unwrap()) as usize;
        let compressed = r.raw(total - 4).unwrap();
        let mut json = Vec::new();
        flate2::read::ZlibDecoder::new(compressed)
            .read_to_end(&mut json)
            .unwrap();
        assert_eq!(size, json.len());
        assert_eq!(serde_json::from_slice::<Value>(&json).unwrap(), *expected);
    }
    r.finish().unwrap();
}

#[test]
fn sparse_stats_variable_count_and_unrelated_entries() {
    let home = OwnHomeData {
        avatar_stats: (0..64).map(|id| (1_900_000 + id, 8192 + id)).collect(),
        ..OwnHomeData::default()
    };
    let bytes = home.to_bytes();
    assert_eq!(
        &bytes[OWN_HOME_STATS_OFFSET..OWN_HOME_STATS_OFFSET + 2],
        &[0x80, 1]
    );
    assert_eq!(OwnHomeData::from_bytes(&bytes).unwrap(), home);
    // Duplicate keys and absurd counts are rejected, rather than silently
    // dropping an existing entry or allocating from an untrusted count.
    for fields in [vec![2, 1, 7, 1, 9], vec![0x80, 0x80, 0x80, 1]] {
        let mut bytes = vec![0; OWN_HOME_STATS_OFFSET];
        bytes.extend(fields);
        assert!(OwnHomeData::from_bytes(&bytes).is_err());
    }
}

#[test]
fn own_home_help_vectors() {
    let home = OwnHomeData {
        boat_help: vec![(0,1,2,Some(123)), (0,2,3,None)],
        truck_help: vec![(None,-234,1,false), (Some(12),42,2,true)],
        ..OwnHomeData::default()
    };
    assert_eq!(OwnHomeData::from_bytes(&home.to_bytes()).unwrap(),home);
    for count in [1,64,u32::MAX] {
        let mut w = Writer::new();
        w.raw(&OWN_HOME_PREFIX[..OWN_HOME_AVATAR_VECTOR_OFFSET]).vint(count);
        assert!(OwnHomeData::from_bytes(&w.into_bytes()).is_err());
    }
}

#[test]
fn own_home_round_trips_the_clock() {
    let home = OwnHomeData { clock: 1_797_962_400, ..OwnHomeData::default() };
    assert_eq!(OwnHomeData::from_bytes(&home.to_bytes()).unwrap(), home);
}

#[test]
fn own_home_rejects_invalid_prefix_and_extra_or_missing_blobs() {
    let mut bytes = OwnHomeData::default().to_bytes();
    bytes[395] = 0;
    assert!(
        OwnHomeData::from_bytes(&bytes)
            .unwrap_err()
            .to_string()
            .contains("prefix")
    );
    bytes[395] = 1;
    // The first value is the clock, which can be anything.
    bytes[0] = 1;
    assert_eq!(OwnHomeData::from_bytes(&bytes).unwrap().clock, 1);
    bytes[0] = 0;
    for len in [0, 410, 411, 429, 447, bytes.len() - 1] {
        assert!(
            OwnHomeData::from_bytes(&bytes[..len]).is_err(),
            "length {len}"
        );
    }
    bytes.extend_from_slice(&[0; 4]);
    assert!(
        OwnHomeData::from_bytes(&bytes)
            .unwrap_err()
            .to_string()
            .contains("trailing")
    );
}

#[test]
fn json_blob_rejects_bad_lengths_streams_and_json() {
    fn container(json: &[u8], size: u32, truncate: bool, extra: bool) -> Vec<u8> {
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::best());
        encoder.write_all(json).unwrap();
        let mut compressed = encoder.finish().unwrap();
        if truncate {
            compressed.pop();
        }
        if extra {
            compressed.push(0);
        }
        let mut w = Writer::new();
        w.int((4 + compressed.len()) as u32)
            .raw(&size.to_le_bytes())
            .raw(&compressed);
        w.into_bytes()
    }
    for bytes in [
        vec![0, 0, 0, 3, 0, 0, 0],
        vec![255; 4],
        container(b"{}", 3, false, false),
        container(b"{}", 1, false, false),
        container(b"{}", (MAX_JSON_BLOB + 1) as u32, false, false),
        container(b"{}", 2, true, false),
        container(b"{}", 2, false, true),
        container(b"{", 1, false, false),
        container(b"\xff", 1, false, false),
    ] {
        assert!(read_json_blob(&mut Reader::new(&bytes)).is_err());
    }
    let mut corrupt = container(b"{}", 2, false, false);
    *corrupt.last_mut().unwrap() ^= 1;
    assert!(read_json_blob(&mut Reader::new(&corrupt)).is_err());
}
