//! Farm names in home snapshots and rename requests.

use super::*;

#[test]
fn own_home_sends_null_name_by_default() {
    let bytes = OwnHomeData::default().to_bytes();
    assert_eq!(bytes[4..8], [0xff; 4]);
    assert_eq!(OwnHomeData::from_bytes(&bytes).unwrap().farm_name, None);
}

#[test]
fn own_home_name_round_trips_and_shifts_layout() {
    let base = OwnHomeData::default();
    let named = OwnHomeData {
        farm_name: Some("Orchard".into()),
        ..base.clone()
    };
    let bytes = named.to_bytes();
    assert_eq!(bytes[4..8], 7u32.to_be_bytes());
    assert_eq!(&bytes[8..15], b"Orchard");
    assert_eq!(bytes.len(), base.to_bytes().len() + 7);
    assert_eq!(OwnHomeData::from_bytes(&bytes).unwrap(), named);
}

#[test]
fn name_response_codes() {
    assert_eq!(ChangeHomeNameResponse::Ok.to_bytes(), [1]);
    assert_eq!(ChangeHomeNameResponse::Failed.to_bytes(), [0]);
    assert_eq!(ChangeHomeNameResponse::BadWord.to_bytes(), [2]);
}

#[test]
fn name_validation() {
    assert_eq!(
        ChangeHomeName(" Orchard ".into()).validate().as_deref(),
        Some("Orchard")
    );
    assert_eq!(ChangeHomeName("  ".into()).validate(), None);
    assert_eq!(ChangeHomeName("a\nb".into()).validate(), None);
    assert_eq!(
        ChangeHomeName("é".repeat(25))
            .validate()
            .map(|n| n.chars().count()),
        Some(25)
    );
    assert_eq!(ChangeHomeName("x".repeat(26)).validate(), None);
}
