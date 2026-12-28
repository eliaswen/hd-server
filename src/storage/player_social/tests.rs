use super::*;
use crate::{
    game::{home::HomeData, neighborhood::{LEADER, MEMBER, Member, Neighborhood, Settings}},
    protocol::{Message, messages::{EndClientTurn, FriendList, OwnHomeData}, neighborhood::DonationRequest, stream::{Reader, Writer}},
    replay::Replay,
};
use std::collections::BTreeMap;

fn account(store: &Store) -> u64 {
    store.login(&[0; 12]).unwrap().id
}

fn request(store: &Store, id: u64, request: Request) -> Vec<Outgoing> {
    store.player_social_request(id, request, &mut None).unwrap()
}

fn entry_state(body: &[u8]) -> (u64, u32) {
    let mut wrapped = Writer::new();
    wrapped.vint(1).raw(body);
    let list = FriendList::from_bytes(&wrapped.into_bytes()).unwrap();
    (list.0[0].id, list.0[0].values[2])
}

#[test]
fn friend_requests_push_to_the_other_account_and_survive_reopen() {
    let (store, root) = super::super::test_store("friend-book");
    let a = account(&store);
    let b = account(&store);
    let mut subscriber = store.subscribe_neighborhood(b, None).unwrap();
    assert_eq!(entry_state(&request(&store, a, Request::Send(b))[0].body), (b, 2));
    assert_eq!(entry_state(&subscriber.receiver.try_recv().unwrap().body), (a, 3));
    let accept = request(&store, b, Request::Accept(a));
    assert_eq!(entry_state(&accept[0].body), (a, 4));
    // Opening the friends bar loads the friends too.
    let bar: Vec<_> = request(&store, b, Request::Following).iter().map(|out| out.msg_type).collect();
    assert_eq!(bar, [20227, 20890, 26656]);
    let duplicate = request(&store, a, Request::Send(b));
    let mut failure = Reader::new(&duplicate[0].body);
    assert_eq!((duplicate[0].msg_type, failure.long().unwrap(), failure.vint().unwrap()), (25045, b, 10));
    assert_eq!(request(&store, a, Request::Follow(b))[0].msg_type, 28885);
    request(&store, a, Request::Like(b));
    request(&store, a, Request::Like(b));
    assert_eq!(request(&store, b, Request::LikeCount(b))[0].body[8..], [1]);
    request(&store, b, Request::SetAccepts(b, false));
    assert_eq!(entry_state(&request(&store, b, Request::Block(a))[0].body), (a, 6));
    drop(subscriber);
    drop(store);
    let store = super::super::open_file(root.join("accounts.json"), HomeData::default()).unwrap();
    let replies = request(&store, b, Request::Book);
    assert_eq!(replies[0].body, [0, 0]);
    assert_eq!(&replies[1].body[..2], &[3, 1]);
    assert_eq!(entry_state(&replies[1].body[2..]), (a, 6));
    assert_eq!(request(&store, a, Request::Following)[0].body, [0]);
    assert_eq!(request(&store, a, Request::Send(b))[0].body[8..], [12]);
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

pub(in crate::storage) fn group(store: &Store, a: u64, b: u64, level: u32) {
    let mut backend = store.lock().unwrap();
    let previous = backend.load_neighborhoods().unwrap();
    let mut next = previous.clone();
    next.next_id = 1;
    next.groups.insert(1, Neighborhood {
        id: 1,
        settings: Settings { name: "Test group".into(), motto: "".into(), description: "".into(),
            badge: [0; 3], kind: 1, min_level: 1, flag: false, language: "EN".into(), tags: 0 },
        members: BTreeMap::from([(a, Member { name: "A".into(), role: LEADER, level, joined_at: 0 }),
            (b, Member { name: "B".into(), role: MEMBER, level, joined_at: 0 })]),
        stream: Vec::new(), requests: BTreeMap::new(),
    });
    backend.save_neighborhoods(&previous, &next).unwrap();
}

fn turn(commands: &[Vec<u8>], tick: u32) -> Vec<u8> {
    let mut writer = Writer::new();
    writer.vint(tick).vint(0).vint(commands.len() as u32);
    for command in commands {
        writer.raw(command);
    }
    writer.into_bytes()
}

#[test]
fn offline_donation_settles_once_and_collects_the_first_saved_item() {
    let (store, root) = super::super::test_store("item-request");
    let requester = account(&store);
    let donor = account(&store);
    group(&store, requester, donor, 12);
    let item = 400001;
    use serde_json::json;
    let mut home = crate::game::starter::new_home().unwrap();
    home.avatar_stats.extend([(1900002, 12), (item, 12)]);
    store.replace_home(requester, home.clone()).unwrap();
    store.replace_home(donor, home.clone()).unwrap();
    let mut replay = Replay::new(&home).unwrap();
    let post = Writer::new().vint(199).vint(item).vint(3).vint(1).clone().into_bytes();
    store.capture_turn_with_replay(requester, &turn(&[post], 1), Some(&mut replay)).unwrap();
    let request = DonationRequest { item, qty: 3, group: 1, donor, requester };
    let super::super::request_board::DonationStart::Ready(held) = store.start_donation(donor, request).unwrap() else { panic!("donation was not reserved") };
    let echo = turn(&[held.command.body.clone()], 2);
    assert!(EndClientTurn::parse(&echo).unwrap().raw_remainder.is_empty());
    assert_eq!(store.home(donor).unwrap().avatar_stats[&item], 12);
    store.settle_donation(&held).unwrap();
    store.settle_donation(&held).unwrap();
    assert_eq!(store.home(donor).unwrap().avatar_stats[&item], 9);
    assert_eq!(store.home(donor).unwrap().avatar_stats[&1900163], 3);
    let home = store.home(requester).unwrap();
    assert_eq!(crate::replay::help::object(&home, 17400000).unwrap()["DonationList"]["Donations"], json!([item, item, item]));
    let collect = Writer::new().vint(201).vint(3).clone().into_bytes();
    store.capture_turn_with_replay(requester, &turn(&[collect], 3), Some(&mut replay)).unwrap();
    assert_eq!(store.home(requester).unwrap().avatar_stats[&item], 13);
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_thanked_boat_helper_gets_one_letter_and_collects_one_card() {
    let (store, root) = super::super::test_store("gift-thanks");
    let owner = account(&store);
    let helper = account(&store);
    use serde_json::json;
    let mut home = crate::game::starter::new_home().unwrap();
    home.avatar_stats.insert(1900002, 15);
    store.replace_home(helper, home.clone()).unwrap();
    home.c["Objects"].as_array_mut().unwrap().push(json!({
        "ID":5800000,"X":0,"Y":0,"State":4,"StayTime":10000,
        "boat_order":{"RandomSeed":42,"crate_array":[{"data_global_id":400001,"amount":3,"completed":true}]}
    }));
    home.replay_state["BoatHelp"] = json!([[0,1,crate::replay::help::account_json(helper)]]);
    store.replace_home(owner, home.clone()).unwrap();
    let mut replay = Replay::new(&home).unwrap();
    let thank = Writer::new().vint(102).vint(1).vint(0).long(helper).vint(1).clone().into_bytes();
    let sent = turn(&[thank], 1);
    store.capture_turn_with_replay(owner, &sent, Some(&mut replay)).unwrap();
    store.capture_turn_with_replay(owner, &sent, Some(&mut replay)).unwrap();
    let letters = store.deliver_letters(helper).unwrap();
    assert_eq!(letters.len(), 1);
    assert_eq!(letters[0].state, 3);
    assert_eq!(letters[0].sender, owner);
    let home = store.home(helper).unwrap();
    let message = home.message();
    assert_eq!(OwnHomeData::from_bytes(&message.to_bytes()).unwrap().letters, letters);
    let collect = Writer::new().vint(103).vint(3).clone().into_bytes();
    let mut replay = Replay::new(&home).unwrap();
    store.capture_turn_with_replay(helper, &turn(&[collect], 3), Some(&mut replay)).unwrap();
    assert_eq!(store.home(helper).unwrap().avatar_stats[&1900076], 1);
    assert!(store.deliver_letters(helper).unwrap().is_empty());
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn online_receipt_waits_for_the_exact_echo_and_survives_reconnect() {
    let (store, root) = super::super::test_store("online-item-request");
    let requester = account(&store);
    let donor = account(&store);
    group(&store, requester, donor, 12);
    let item = 400001;
    use serde_json::json;
    let mut home = crate::game::starter::new_home().unwrap();
    home.avatar_stats.extend([(1900002, 12), (item, 12)]);
    store.replace_home(requester, home.clone()).unwrap();
    store.replace_home(donor, home.clone()).unwrap();
    let mut replay = Replay::new(&home).unwrap();
    let post = Writer::new().vint(199).vint(item).vint(3).vint(1).clone().into_bytes();
    store.capture_turn_with_replay(requester, &turn(&[post], 1), Some(&mut replay)).unwrap();
    let mut receiver = store.subscribe_neighborhood(requester, store.neighborhood_avatar(requester).unwrap().as_ref()).unwrap();
    receiver.watch_farm(Some(requester));
    let donation = |qty| {
        let request = DonationRequest { item, qty, group: 1, donor, requester };
        let super::super::request_board::DonationStart::Ready(held) = store.start_donation(donor, request).unwrap() else { panic!("no reservation") };
        store.settle_donation(&held).unwrap();
    };
    donation(1);
    let saved = store.home(requester).unwrap();
    assert_eq!(crate::replay::request_board::receipts(&saved).unwrap().len(), 1);
    let echo = std::iter::from_fn(|| receiver.receiver.try_recv().ok()).find(|out| out.msg_type == 28430).unwrap();
    let body = turn(&[echo.body], 2);
    assert!(EndClientTurn::parse(&body).unwrap().raw_remainder.is_empty());
    assert_eq!(crate::replay::help::object(&saved, 17400000).unwrap()["DonationList"]["Donations"]
        .as_array().map_or(0, Vec::len), 0);
    store.capture_turn_with_replay(requester, &body, Some(&mut replay)).unwrap();
    store.capture_turn_with_replay(requester, &body, Some(&mut replay)).unwrap();
    assert_eq!(crate::replay::help::object(&store.home(requester).unwrap(), 17400000).unwrap()["DonationList"]["Donations"], json!([item]));
    donation(1);
    drop(receiver);
    let delivered = store.own_home_for_delivery(requester).unwrap();
    assert_eq!(crate::replay::help::object(&delivered, 17400000).unwrap()["DonationList"]["Donations"], json!([item, item]));
    assert!(crate::replay::request_board::receipts(&store.home(requester).unwrap()).unwrap().is_empty());
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn boat_ranking_puts_points_before_previous_rank_and_includes_requester() {
    let (store, root) = super::super::test_store("boat-ranking");
    let a = account(&store);
    let b = account(&store);
    let mut home = crate::game::starter::new_home().unwrap();
    home.farm_name = Some("North Farm".into());
    home.avatar_stats.extend([(1900002, 20), (1900073, 25), (1900074, 17)]);
    store.replace_home(b, home).unwrap();
    request(&store, a, Request::Send(b));
    request(&store, b, Request::Accept(a));
    let reply = request(&store, a, Request::BoatLeaderboard { friends: true });
    assert_eq!(reply[0].msg_type, 23917);
    let mut r = Reader::new(&reply[0].body);
    assert_eq!(r.vint().unwrap(), 2);
    assert_eq!(r.vint().unwrap(), 1);
    assert_eq!(r.vint().unwrap(), 42);
    assert_eq!(r.signed_vint().unwrap(), -1);
    assert_eq!(r.long().unwrap(), b);
    assert_eq!(r.string().unwrap().as_deref(), Some("North Farm"));
    assert_eq!(r.vint().unwrap(), 20);
    assert_eq!(r.long().unwrap(), b);
    assert_eq!(r.vint().unwrap(), 2);
    assert_eq!(r.vint().unwrap(), 0);
    assert_eq!(r.signed_vint().unwrap(), -1);
    assert_eq!(r.long().unwrap(), a);
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn visited_tree_revival_saves_the_helper_and_owner_only_once() {
    let (store, root) = super::super::test_store("tree-revival");
    let owner = account(&store);
    let helper = account(&store);
    let observer = account(&store);
    use serde_json::json;
    let mut home = crate::game::starter::new_home().unwrap();
    home.avatar_stats.insert(1900002, 20);
    store.replace_home(helper, home.clone()).unwrap();
    home.c["Objects"].as_array_mut().unwrap().push(json!({
        "ID":6200000,"X":1,"Y":1,"Phase":2,"RState":1,"HID":-17,"Fruits":[true,true,true,true]
    }));
    store.replace_home(owner, home.clone()).unwrap();
    let mut owner_socket = store.subscribe_neighborhood(owner, None).unwrap();
    owner_socket.watch_farm(Some(owner));
    let mut visitor_socket = store.subscribe_neighborhood(observer, None).unwrap();
    visitor_socket.watch_farm(Some(owner));
    assert!(store.revive_tree(owner, helper, -17).unwrap());
    assert!(!store.revive_tree(owner, helper, -17).unwrap());
    let owner_push = owner_socket.receiver.try_recv().unwrap();
    let visitor_push = visitor_socket.receiver.try_recv().unwrap();
    assert_eq!(owner_push.msg_type, 23591);
    assert_eq!(visitor_push.msg_type, 21817);
    let saved = store.home(owner).unwrap();
    let tree = crate::replay::help::object(&saved, 6200000).unwrap();
    assert_eq!(tree["RState"], 2);
    assert_eq!(tree["RL"], helper);
    assert!(tree["GrowTimer"].is_null());
    assert_eq!(store.home(helper).unwrap().avatar_stats[&1900040], 1);
    drop(owner_socket);
    drop(visitor_socket);
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn older_saves_without_a_donations_area_can_request_and_receive() {
    let (store, root) = super::super::test_store("missing-donations-area");
    let requester = account(&store);
    let donor = account(&store);
    group(&store, requester, donor, 12);
    let item = 400001;
    let mut home = crate::game::starter::new_home().unwrap();
    home.avatar_stats.extend([(1900002, 12), (item, 12)]);
    home.c["Objects"].as_array_mut().unwrap().retain(|object| object["ID"] != 17400000);
    store.replace_home(requester, home.clone()).unwrap();
    store.replace_home(donor, home).unwrap();
    // The first turn runs on the delivered farm; the save may still be older.
    let delivered = store.own_home_for_delivery(requester).unwrap();
    let area = crate::replay::help::object(&delivered, 17400000).unwrap();
    assert_eq!((area["X"].as_i64(), area["Y"].as_i64()), (Some(10), Some(40)));
    let mut replay = Replay::new(&delivered).unwrap();
    let post = Writer::new().vint(199).vint(item).vint(3).vint(1).clone().into_bytes();
    store.capture_turn_with_replay(requester, &turn(&[post], 1), Some(&mut replay)).unwrap();
    let request = DonationRequest { item, qty: 2, group: 1, donor, requester };
    let super::super::request_board::DonationStart::Ready(held) = store.start_donation(donor, request).unwrap() else { panic!("donation was not reserved") };
    store.settle_donation(&held).unwrap();
    let saved = store.own_home_for_delivery(requester).unwrap();
    assert_eq!(crate::replay::help::object(&saved, 17400000).unwrap()["DonationList"]["Donations"], serde_json::json!([item, item]));
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}
