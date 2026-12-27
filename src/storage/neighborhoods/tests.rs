use super::*;
use crate::{
    game::home::HomeData,
    net::session::Outgoing,
    protocol::{neighborhood::Request, stream::Writer},
};

fn player(store: &Store, id: u64, level: u32, cash: u32) {
    let mut w = Writer::new();
    w.long(id).string("test-token");
    store.login(&w.into_bytes()).unwrap();
    let mut home = store.home(id).unwrap();
    home.farm_name = Some(format!("Farmer {id}"));
    home.avatar_stats
        .extend([(1900000, cash), (1900002, level)]);
    store.replace_home(id, home).unwrap();
}

fn settings(kind: u32) -> Settings {
    Settings {
        name: "Farm Club".into(),
        motto: "Welcome".into(),
        description: "Friendly".into(),
        badge: [146717760, 12500005, 79608878],
        kind,
        min_level: 10,
        flag: false,
        language: "EN".into(),
        tags: 0x208,
    }
}

fn drain(s: &mut Subscription) -> Vec<Outgoing> {
    let mut out = Vec::new();
    while let Ok(message) = s.receiver.try_recv() {
        out.push(message);
    }
    out
}

#[test]
fn membership_creation_chat_roles_kick_and_persistence() {
    let (store, dir) = crate::storage::test_store("neighborhood");
    store.set_account_recovery(true);
    player(&store, 1, 10, 600);
    player(&store, 2, 10, 100);
    player(&store, 3, 9, 100);
    let mut first = store.subscribe_neighborhood(1, None).unwrap();
    let mut second = store.subscribe_neighborhood(2, None).unwrap();
    store
        .neighborhood_request(1, Request::Create(settings(0)))
        .unwrap();
    let id = store.neighborhood_avatar(1).unwrap().unwrap().id;
    assert_eq!(store.home(1).unwrap().avatar_stats[&1900000], 100);
    assert!(
        store
            .neighborhood_request(1, Request::Create(settings(0)))
            .is_err()
    );
    assert_eq!(
        drain(&mut first)
            .iter()
            .map(|o| o.msg_type)
            .collect::<Vec<_>>(),
        [28430, 26968, 27554, 26973]
    );
    let fail = store.neighborhood_request(3, Request::Join(id)).unwrap();
    assert_eq!(fail[0].body, [0, 4, 0]);
    let ok = store.neighborhood_request(2, Request::Join(id)).unwrap();
    assert_eq!(ok[0].msg_type, 28057);
    assert_eq!(ok[0].body[0], 1);
    assert_eq!(store.neighborhood_avatar(2).unwrap().unwrap().role, MEMBER);
    assert!(drain(&mut second).iter().any(|o| o.msg_type == 28430));
    drain(&mut first);
    store
        .neighborhood_request(2, Request::Chat("hello".into()))
        .unwrap();
    assert_eq!(drain(&mut first)[0].msg_type, 27554);
    assert_eq!(drain(&mut second)[0].msg_type, 27554);
    let state = store.lock().unwrap().load_neighborhoods().unwrap();
    let chat = state.groups[&id].stream.last().unwrap().id;
    store
        .neighborhood_request(1, Request::Seen(vec![chat]))
        .unwrap();
    assert!(
        store.lock().unwrap().load_neighborhoods().unwrap().groups[&id]
            .stream
            .last()
            .unwrap()
            .seen
            .contains(&1)
    );
    store.neighborhood_request(1, Request::Notice("Welcome".into())).unwrap();
    assert_eq!(drain(&mut first)[0].msg_type, 27171);
    assert_eq!(drain(&mut second)[0].msg_type, 27171);
    let current = store.neighborhood_avatar(1).unwrap();
    let mut reconnect = store.subscribe_neighborhood(1, current.as_ref()).unwrap();
    let history = drain(&mut reconnect);
    assert!(history.iter().any(|out| out.msg_type == 27554));
    assert!(history.iter().any(|out| out.msg_type == 27171));
    drop(reconnect);

    assert!(store.neighborhood_request(2, Request::Kick(1)).is_err());
    store
        .neighborhood_request(1, Request::Role(LEADER, 2))
        .unwrap();
    assert_eq!(store.neighborhood_avatar(2).unwrap().unwrap().role, LEADER);
    assert_eq!(
        store.neighborhood_avatar(1).unwrap().unwrap().role,
        COLEADER
    );
    for sub in [&mut first, &mut second] {
        assert!(drain(sub).iter().any(|out| {
            out.msg_type == 28430
                && crate::protocol::stream::Reader::new(&out.body).vint().unwrap() == 137
        }));
    }
    store.neighborhood_request(2, Request::Kick(1)).unwrap();
    assert!(store.neighborhood_avatar(1).unwrap().is_none());
    let messages = drain(&mut first);
    assert!(messages.iter().any(|o| o.msg_type == 28430));
    assert!(messages.iter().any(|o| o.msg_type == 23698));
    assert!(
        store
            .neighborhood_request(1, Request::Chat("unauthorized".into()))
            .is_err()
    );
    drop(first);
    drop(second);
    drop(store);
    let store =
        crate::storage::open_file(dir.join("accounts.json"), HomeData::default()).unwrap();
    assert_eq!(store.neighborhood_avatar(2).unwrap().unwrap().id, id);
    assert_eq!(store.home(1).unwrap().avatar_stats[&1900000], 100);
    let state = store.lock().unwrap().load_neighborhoods().unwrap();
    assert!(
        state.groups[&id]
            .stream
            .iter()
            .any(|e| e.id == chat && e.seen.contains(&1))
    );
    assert_eq!(state.inbox[&1].last().unwrap().kind, InboxKind::Kick);
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn requests_invites_and_board_are_permission_checked() {
    let (store, dir) = crate::storage::test_store("neighborhood-requests");
    store.set_account_recovery(true);
    for id in 1..=4 {
        player(&store, id, 12, 1000);
    }
    store
        .neighborhood_request(1, Request::Create(settings(1)))
        .unwrap();
    let id = store.neighborhood_avatar(1).unwrap().unwrap().id;
    assert_eq!(
        store.neighborhood_request(2, Request::Join(id)).unwrap()[0].body,
        [0, 2, 0]
    );
    assert_eq!(
        store
            .neighborhood_request(2, Request::RequestJoin(id, "please".into()))
            .unwrap()[0]
            .msg_type,
        24315
    );
    let entry = store.lock().unwrap().load_neighborhoods().unwrap().groups[&id].requests[&2];
    assert!(
        store
            .neighborhood_request(3, Request::Respond(entry, true))
            .is_err()
    );
    store
        .neighborhood_request(1, Request::Respond(entry, true))
        .unwrap();
    assert!(store.neighborhood_avatar(2).unwrap().is_some());
    assert!(store.neighborhood_request(2, Request::Invite(3)).is_err());
    store
        .neighborhood_request(1, Request::Role(ELDER, 2))
        .unwrap();
    assert_eq!(
        store.neighborhood_request(2, Request::Invite(3)).unwrap()[0].msg_type,
        28630
    );
    let invitation = store.lock().unwrap().load_neighborhoods().unwrap().inbox[&3][0].id;
    assert!(
        store
            .neighborhood_request(4, Request::Accept(invitation))
            .is_err()
    );
    store
        .neighborhood_request(3, Request::Accept(invitation))
        .unwrap();
    assert_eq!(store.neighborhood_avatar(3).unwrap().unwrap().id, id);
    let before = store.home(3).unwrap();
    assert_eq!(
        store.neighborhood_request(3, Request::Board).unwrap()[0].body,
        [0]
    );
    assert_eq!(
        store.neighborhood_request(3, Request::Donate).unwrap()[0].msg_type,
        29318
    );
    assert_eq!(store.home(3).unwrap(), before);
    store.neighborhood_request(1, Request::Leave).unwrap();
    assert_eq!(store.neighborhood_avatar(2).unwrap().unwrap().role, LEADER);
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

/// Badges captured from the client's editor in 12793.
#[test]
fn create_and_edit_check_the_packed_badge() {
    let (store, dir) = crate::storage::test_store("neighborhood-badge");
    store.set_account_recovery(true);
    player(&store, 1, 10, 600);
    let with = |badge| Settings { badge, ..settings(0) };
    let good = [146717760, 12500005, 79608878];
    let bad = [
        [1, 2, 3],
        [12500005, 12500005, 12500014], // pattern as background
        [12500000, 12500004, 12500035], // past the last row
        [12500000, 1 << 24 | 12500004, 12500008], // coloured pattern
        [128 << 24 | 12500000, 12500004, 12500008], // colour over 7 bits
        [12600000, 12500004, 12500008], // another table
    ];
    for badge in bad {
        assert!(store.neighborhood_request(1, Request::Create(with(badge))).is_err(), "{badge:?}");
    }
    assert_eq!(store.home(1).unwrap().avatar_stats[&1900000], 600);

    // The captured request body, from the wire to storage.
    let body = [
        0x80, 0xf1, 0xf5, 0x8b, 0x01, 0xa5, 0xf0, 0xf5, 0x0b, 0xae, 0xf0, 0xf5, 0x4b, 0, 0, 0, 4,
        b't', b'e', b's', b't', 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x0a, 0, 0, 0, 0, 2, b'E', b'N', 0, 0, 0,
        0, 0, 0, 0, 0,
    ];
    let request = Request::decode(12793, &body).unwrap().unwrap();
    store.neighborhood_request(1, request).unwrap();
    assert_eq!(store.neighborhood_avatar(1).unwrap().unwrap().badge, good);

    for badge in bad {
        assert!(store.neighborhood_request(1, Request::Edit(with(badge))).is_err(), "{badge:?}");
    }
    let edited = [113163297, 12500007, 29277242];
    store.neighborhood_request(1, Request::Edit(with(edited))).unwrap();
    drop(store);
    let store =
        crate::storage::open_file(dir.join("accounts.json"), HomeData::default()).unwrap();
    assert_eq!(store.neighborhood_avatar(1).unwrap().unwrap().badge, edited);
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn leaders_answer_join_requests_by_their_chat_entry() {
    let (store, dir) = crate::storage::test_store("neighborhood-request-entry");
    store.set_account_recovery(true);
    for id in 1..=3 {
        player(&store, id, 12, 1000);
    }
    store.neighborhood_request(1, Request::Create(settings(1))).unwrap();
    let id = store.neighborhood_avatar(1).unwrap().unwrap().id;
    let ask = |player| {
        store.neighborhood_request(player, Request::RequestJoin(id, "please".into())).unwrap();
        store.lock().unwrap().load_neighborhoods().unwrap().groups[&id].requests[&player]
    };
    // The client sends the ID of the chat entry, not of the player.
    let first = ask(2);
    assert_eq!(first, 3);
    let second = ask(3);
    store.neighborhood_request(1, Request::Respond(first, false)).unwrap();
    assert!(store.neighborhood_avatar(2).unwrap().is_none());
    // An answered entry must not admit the player whose ID it shares.
    assert!(store.neighborhood_request(1, Request::Respond(first, true)).is_err());
    assert!(store.neighborhood_avatar(3).unwrap().is_none());
    store.neighborhood_request(1, Request::Respond(second, true)).unwrap();
    assert_eq!(store.neighborhood_avatar(3).unwrap().unwrap().id, id);
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}
