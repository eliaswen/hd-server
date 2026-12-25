//! Neighborhoods over an encrypted session.
use super::*;

#[test]
fn encrypted_neighborhood_creation_join_chat_and_avatar_refresh() {
    use crate::protocol::stream::Writer;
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
        .vint(0).vint(10).bool(false).string("EN").long(0);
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
    let mut found=false;
    for frame in &step.replies {
        let body=owner_cipher.receive(frame);
        if frame.msg_type==26017 {
            let avatar=OwnHomeData::from_bytes(&body).unwrap().neighborhood.unwrap();
            assert_eq!(avatar.id,group);assert_eq!(avatar.role,2);found=true;
        }
    }
    assert!(found);
    let mut join=Writer::new();join.long(group);
    let step=other.handle(&other_cipher.send(13902,&join.into_bytes())).unwrap();
    assert_eq!(step.replies[0].msg_type,28057);
    assert_eq!(step.replies[1].msg_type,28430);
    for frame in &step.replies {other_cipher.receive(frame);}
    let mut chat=Writer::new();chat.string("hello");
    let step=other.handle(&other_cipher.send(11023,&chat.into_bytes())).unwrap();
    assert!(step.replies.iter().any(|f|f.msg_type==27171));
    for frame in &step.replies {other_cipher.receive(frame);}
    // Deliver unsolicited frames through the same nonce sequence used by TCP.
    let mut got_chat=false;
    while let Some(out)=owner.social.as_mut().and_then(|s|s.receiver.try_recv().ok()) {
        let (_,frame)=owner.seal_social(&out).unwrap();
        let body=owner_cipher.receive(&frame);
        if frame.msg_type==27171 && body.ends_with(b"hello") {got_chat=true;}
    }
    assert!(got_chat);
    let mut kick=Writer::new();
    kick.vint(1).vint(0).vint(1).vint(138).long(2).vint(1);
    let step=owner.handle(&owner_cipher.send(11292,&kick.into_bytes())).unwrap();
    for frame in &step.replies {owner_cipher.receive(frame);}
    assert!(store.neighborhood_avatar(2).unwrap().is_none());
    let mut got_clear=false;
    while let Some(out)=other.social.as_mut().and_then(|s|s.receiver.try_recv().ok()) {
        let (_,frame)=other.seal_social(&out).unwrap();
        let body=other_cipher.receive(&frame);
        if frame.msg_type==28430 && body.starts_with(&[0x87,0x02]) {got_clear=true;}
    }
    assert!(got_clear);
    assert_eq!(store.home(1).unwrap().avatar_stats[&1900000],500);
    drop(owner);drop(other);drop(cfg);drop(store);std::fs::remove_dir_all(dir).unwrap();
}
