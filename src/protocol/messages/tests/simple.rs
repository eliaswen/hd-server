//! Handshake, friend, stand and notice messages.
use super::*;

#[test]
fn roadside_incremental_message_codecs() {
    let own = OwnStandSold { stand: 2, buyer: 42 };
    assert_eq!(own.to_bytes(), [2, 0, 0, 0, 0, 0, 0, 0, 42]);
    assert_eq!(OwnStandSold::from_bytes(&own.to_bytes()).unwrap(), own);
    let revived = FruitTreeRevived { help_id: -123456, helper: 0x102030405, owner: 42 };
    let started = FruitTreeReviveStarted { help_id: revived.help_id, owner: revived.owner, helper: revived.helper };
    assert_eq!(FruitTreeRevived::from_bytes(&revived.to_bytes()).unwrap(), revived);
    assert_eq!(FruitTreeReviveStarted::from_bytes(&started.to_bytes()).unwrap(), started);
    let mut expected = Writer::new();
    expected.signed_vint(revived.help_id).long(revived.helper).long(revived.owner);
    assert_eq!(revived.to_bytes(), expected.into_bytes());
    let mut expected = Writer::new();
    expected.signed_vint(started.help_id).long(started.owner).long(started.helper);
    assert_eq!(started.to_bytes(), expected.into_bytes());
    let sold = RoadsideStandSold { stand: 2, buyer: u64::MAX, seller: 12345 };
    assert_eq!(RoadsideStandSold::from_bytes(&sold.to_bytes()).unwrap(), sold);
    let refill = RoadsideStandRefill { quantity: 3, stand: 2, price: 10, item: 400001, owner: 42 };
    assert_eq!(RoadsideStandRefill::from_bytes(&refill.to_bytes()).unwrap(), refill);
    for buyer in [None, Some(1)] {
        for owner in [None, Some(2)] {
            let result = RoadsidePurchaseResult { buyer, owner, kind: 0, quantity: 3, amount: 10, stand: 2, unknown: -1, item: 400001 };
            assert_eq!(RoadsidePurchaseResult::from_bytes(&result.to_bytes()).unwrap(), result);
        }
    }
}

#[test]
fn _empty_friend_list_is_one_zero_byte() {
    assert_eq!(EmptyFriendList.to_bytes(), [0]);
    assert_eq!(EmptyFriendList::from_bytes(&[0]).unwrap(), EmptyFriendList);
    assert!(EmptyFriendList::from_bytes(&[1]).is_err());
    assert!(EmptyFriendList::from_bytes(&[0, 0]).is_err());
    assert!(FriendListRequest::from_bytes(&[]).is_ok());
    assert!(FriendListRequest::from_bytes(&[0]).is_err());
}

#[test]
fn friend_reports_match_captured_layouts() {
    let ids = vec![
        0x7fff_ffff_0000_0001,
        0x7fff_ffff_0000_0002,
        0x7fff_ffff_0000_0003,
    ];
    let mut w = Writer::new();
    w.vint(ids.len() as u32);
    for &id in &ids {
        w.long(id);
    }
    let mut request = w.clone();
    request.string("EN");
    let request = request.into_bytes();
    assert_eq!(request.len(), 31);
    assert_eq!(
        FriendIdReport::decode(14690, &request).unwrap(),
        FriendIdReport::WithLanguage {
            ids: ids.clone(),
            language: Some("EN".into())
        }
    );
    assert!(FriendIdReport::decode(14690, &request[..30]).is_err());
    w.bool(true).long(0);
    assert_eq!(
        FriendIdReport::decode(17887, &w.into_bytes()).unwrap(),
        FriendIdReport::WithFlag {
            ids,
            flag: true,
            trailing_id: 0
        }
    );
}

#[test]
fn player_visit_matches_live_target_account_capture() {
    let bytes = [0, 0, 0, 0, 0, 0, 0, 0, 1];
    let visit = VisitPlayer {
        selector: 0,
        target_account_id: 1,
    };
    assert_eq!(visit.to_bytes(), bytes);
    assert_eq!(VisitPlayer::from_bytes(&bytes).unwrap(), visit);
    assert!(VisitPlayer::from_bytes(&bytes[..8]).is_err());
    assert!(VisitPlayer::from_bytes(&[0; 10]).is_err());
}

#[test]
fn one_friend_matches_experiment_and_round_trips() {
    let list = FriendList(vec![FriendEntry {
        id: 1,
        name: "Test".into(),
        facebook_id: None,
        gamecenter_id: None,
        values: [1, 0, 0, 0],
    }]);
    let mut expected = vec![1];
    expected.extend_from_slice(&1u64.to_be_bytes());
    expected.extend_from_slice(&4u32.to_be_bytes());
    expected.extend_from_slice(b"Test");
    expected.extend_from_slice(&[0xff; 8]);
    expected.extend_from_slice(&[1, 0, 0, 0]);
    assert_eq!(list.to_bytes(), expected);
    assert_eq!(FriendList::from_bytes(&expected).unwrap(), list);
    assert_eq!(FriendList::default().to_bytes(), vec![0]);
    expected.pop();
    assert!(FriendList::from_bytes(&expected).is_err());
}

#[test]
fn home_minimal_payloads_match_spec() {
    // HOME_PROTOCOL.md: 23549 and 25491 minimal payloads are 00 00 00 00.
    assert_eq!(HomeSync::default().to_bytes(), [0, 0, 0, 0]);
    assert_eq!(EntityBatch::default().to_bytes(), [0, 0, 0, 0]);
    assert_eq!(
        PingReply::default().to_bytes(),
        [0, 0, 0, 0xff, 0xff, 0xff, 0xff]
    );
    // GLM states 9 bytes, but its own field list (VInt + 2xBE32 + VInt) is 10.
    assert_eq!(OptionalIdsReply.to_bytes(), [0; 10]);
    assert_eq!(AccountSummary.to_bytes(), [0; 14]);
    let ping = PingReply {
        value: 5,
        text: Some("x".into()),
    };
    assert_eq!(PingReply::from_bytes(&ping.to_bytes()).unwrap(), ping);
}

#[test]
fn other_device_connected_matches_decoder() {
    let d = OtherDeviceConnected { reason: 1 };
    assert_eq!(d.to_bytes(), [0, 0, 0, 1]);
    assert_eq!(OtherDeviceConnected::from_bytes(&d.to_bytes()).unwrap(), d);
}

#[test]
fn status_notice_layout() {
    let notice = StatusNotice::new(3, "hi");
    let bytes = notice.to_bytes();
    assert_eq!(
        crate::net::connection::hex(&bytes),
        "00000003ffffffff00000002686900000000".to_owned() + "00ffffffff0000"
    );
    assert_eq!(StatusNotice::from_bytes(&bytes).unwrap(), notice);
}

#[test]
fn client_hello_round_trips() {
    let original = ClientHello {
        protocol: 3,
        key_version: 14,
        major: 1,
        minor: 43,
        build: 150,
        fingerprint: "synthetic-test-fingerprint".into(),
        unknown: [2, 2],
    };
    let bytes = original.to_bytes();
    let hello = ClientHello::from_bytes(&bytes).unwrap();
    hello.check_supported().unwrap();
    assert_eq!(hello, original);
}

#[test]
fn login_ok_matches_previously_accepted_bytes() {
    let ok = LoginOk {
        server_time: "T".into(),
        ..LoginOk::development(1, "local-development-account")
    };
    // Byte layout the live client accepted (legacy hand-written encoder).
    let mut legacy = vec![0x01, 0x2b, 0x96, 0x02, 0x00, 0x00];
    legacy.extend(1u64.to_be_bytes());
    legacy.extend(1u64.to_be_bytes());
    for s in [
        "T",
        "2026-11-20T00:00:00Z",
        "local-development-account",
        "",
        "",
        "",
        "",
        "FR",
        "",
    ] {
        legacy.extend((s.len() as u32).to_be_bytes());
        legacy.extend(s.as_bytes());
    }
    legacy.extend([0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(ok.to_bytes(), legacy);
    assert_eq!(LoginOk::from_bytes(&legacy).unwrap(), ok);
    // T0b: trimmed drops the last 6 bytes (field-18 int + 2 bit bytes).
    let trimmed = LoginOk {
        tail: LoginOkTail::Trimmed,
        ..ok.clone()
    };
    assert_eq!(trimmed.to_bytes(), &legacy[..legacy.len() - 6]);
    assert_eq!(LoginOk::from_bytes(&trimmed.to_bytes()).unwrap(), trimmed);
    let boxed = LoginOk {
        tail: LoginOkTail::Boxed,
        ..ok
    };
    let mut expected = legacy[..legacy.len() - 6].to_vec();
    expected.extend([0, 0, 0, 4, 0, 0, 0, 0]);
    assert_eq!(boxed.to_bytes(), expected);
}
