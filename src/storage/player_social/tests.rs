use super::*;
use crate::{
    game::home::HomeData,
    protocol::{Message, messages::FriendList, stream::{Reader, Writer}},
};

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
