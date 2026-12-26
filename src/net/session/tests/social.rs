//! Neighborhoods over an encrypted session.
use super::*;

#[test]
fn encrypted_neighborhood_creation_join_chat_and_avatar_commands() {
    use crate::protocol::stream::{Reader, Writer};
    let (store, dir) = crate::storage::test_store("encrypted-neighborhood");
    store.set_account_recovery(true);
    let cfg = Config {
        accounts: Some(store.clone()),
        account_home: true,
        after_ready: Config::default_after_ready(),
        ..config()
    };
    let client=TestClient::new(&cfg.secret);
    let connect=|id:u64| {
        let mut login_body=Writer::new();
        login_body.long(id).string("neighborhood-test");
        let mut session=Session::new(&cfg);
        let hello=session.handle(&TestClient::hello()).unwrap();
        let login=session.handle(&client.login_body(&hello.replies[0],&login_body.into_bytes())).unwrap();
        let (_,mut cipher)=client.login_ok(&login.replies[0]);
        let mut home=store.home(id).unwrap();
        home.farm_name=Some(format!("Farm {id}"));
        home.command_replay = true;
        home.avatar_stats.extend([(1900000,1000),(1900002,10)]);
        store.replace_home(id,home).unwrap();
        let ready=session.handle(&cipher.send(10366,&[])).unwrap();
        for frame in &ready.replies {cipher.receive(frame);}
        (session,cipher)
    };
    let (mut owner,mut owner_cipher)=connect(1);
    let (mut other,mut other_cipher)=connect(2);
    let mut create=Writer::new();
    create.vint(146717760).vint(12500005).vint(79608878).string("Club").string("Motto").string("Description")
        .vint(0).vint(10).bool(false).string("EN").long(0x208);
    let step=owner.handle(&owner_cipher.send(12793,&create.into_bytes())).unwrap();
    let mut command=None;
    for frame in &step.replies {
        let body=owner_cipher.receive(frame);
        if frame.msg_type==28430 {command=Some(body);}
    }
    let group=store.neighborhood_avatar(1).unwrap().unwrap().id;
    let mut turn=Writer::new();
    turn.vint(0).vint(0).vint(1).raw(&command.unwrap());
    let step=owner.handle(&owner_cipher.send(11292,&turn.into_bytes())).unwrap();
    assert!(step.replies.iter().all(|frame| frame.msg_type != 26017));
    for frame in &step.replies {
        owner_cipher.receive(frame);
    }
    assert!(owner.replay.is_some());
    assert_eq!(owner.delivered_neighborhood, store.neighborhood_avatar(1).unwrap());

    let search_count = |owner: &mut Session<'_>, cipher: &mut ClientCiphers, kind: i32, league: i32, language: i32, tags: u64| {
        let mut query = Writer::new();
        query.string("club").int(kind as u32).int(league as u32).int(language as u32).long(tags);
        let step = owner.handle(&cipher.send(12392, &query.into_bytes())).unwrap();
        assert_eq!(step.replies[0].msg_type, 23933);
        Reader::new(&cipher.receive(&step.replies[0])).vint().unwrap()
    };
    assert_eq!(search_count(&mut owner, &mut owner_cipher, 0, -1, 0, 0x208), 1);
    assert_eq!(search_count(&mut owner, &mut owner_cipher, 1, -1, 0, 0), 0);
    assert_eq!(search_count(&mut owner, &mut owner_cipher, -1, -1, 1, 0), 0);
    assert_eq!(search_count(&mut owner, &mut owner_cipher, -1, -1, 0, 0x209), 0);
    assert_eq!(search_count(&mut owner, &mut owner_cipher, -1, 0, 0, 0), 0);

    let mut edit = Writer::new();
    edit.vint(146717760 + (1 << 24)).vint(12500005).vint(79608878)
        .vint(0).vint(10).bool(false).string("Description").string("Extra info")
        .string("EN").long(8);
    let step = owner.handle(&owner_cipher.send(11362, &edit.into_bytes())).unwrap();
    let mut badge_command = None;
    for frame in &step.replies {
        let body = owner_cipher.receive(frame);
        if frame.msg_type == 28430 {
            assert_eq!(Reader::new(&body).vint().unwrap(), 136);
            badge_command = Some(body);
        }
    }
    let mut turn = Writer::new();
    turn.vint(1).vint(0).vint(1).raw(&badge_command.unwrap());
    let step = owner.handle(&owner_cipher.send(11292, &turn.into_bytes())).unwrap();
    assert!(step.replies.iter().all(|frame| frame.msg_type != 26017));
    for frame in &step.replies { owner_cipher.receive(frame); }
    assert_eq!(owner.delivered_neighborhood, store.neighborhood_avatar(1).unwrap());
    assert_eq!(search_count(&mut owner, &mut owner_cipher, -1, -1, -1, 0x208), 0);
    assert_eq!(search_count(&mut owner, &mut owner_cipher, -1, -1, -1, 8), 1);
    let mut join=Writer::new();join.long(group);
    let step=other.handle(&other_cipher.send(13902,&join.into_bytes())).unwrap();
    assert_eq!(step.replies[0].msg_type,28057);
    assert_eq!(step.replies[1].msg_type,28430);
    let mut membership = None;
    for frame in &step.replies {
        let body = other_cipher.receive(frame);
        if frame.msg_type == 28430 { membership = Some(body); }
    }
    let mut turn = Writer::new();
    turn.vint(1).vint(0).vint(1).raw(&membership.unwrap());
    let step = other.handle(&other_cipher.send(11292, &turn.into_bytes())).unwrap();
    assert!(step.replies.iter().all(|frame| frame.msg_type != 26017));
    for frame in &step.replies { other_cipher.receive(frame); }
    assert_eq!(other.delivered_neighborhood, store.neighborhood_avatar(2).unwrap());
    let mut chat=Writer::new();chat.string("hello");
    let step=other.handle(&other_cipher.send(11023,&chat.into_bytes())).unwrap();
    assert!(step.replies.iter().any(|f|f.msg_type==27554));
    for frame in &step.replies {other_cipher.receive(frame);}
    // Deliver unsolicited frames through the same nonce sequence used by TCP.
    let mut got_chat=false;
    while let Some(out)=owner.social.as_mut().and_then(|s|s.receiver.try_recv().ok()) {
        let (_,frame)=owner.seal_social(&out).unwrap();
        let body=owner_cipher.receive(&frame);
        if frame.msg_type==27554 && body.ends_with(b"hello") {got_chat=true;}
    }
    assert!(got_chat);
    let mut kick=Writer::new();
    kick.vint(2).vint(0).vint(1).vint(138).long(2).vint(2);
    let step=owner.handle(&owner_cipher.send(11292,&kick.into_bytes())).unwrap();
    for frame in &step.replies {owner_cipher.receive(frame);}
    assert!(store.neighborhood_avatar(2).unwrap().is_none());
    let mut clear = None;
    while let Some(out)=other.social.as_mut().and_then(|s|s.receiver.try_recv().ok()) {
        let (_,frame)=other.seal_social(&out).unwrap();
        let body=other_cipher.receive(&frame);
        if frame.msg_type == 28430 && Reader::new(&body).vint().unwrap() == 135 { clear = Some(body); }
    }
    let mut turn = Writer::new();
    turn.vint(2).vint(0).vint(1).raw(&clear.unwrap());
    let step = other.handle(&other_cipher.send(11292, &turn.into_bytes())).unwrap();
    assert!(step.replies.iter().all(|frame| frame.msg_type != 26017));
    for frame in &step.replies { other_cipher.receive(frame); }
    assert!(other.delivered_neighborhood.is_none());
    assert_eq!(store.home(1).unwrap().avatar_stats[&1900000],500);
    drop(owner);drop(other);drop(cfg);drop(store);std::fs::remove_dir_all(dir).unwrap();
}
