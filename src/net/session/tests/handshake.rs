//! Login, content updates, nonces and rejected frames.
use super::*;

#[test]
fn update_notice_is_encrypted_and_only_sent_on_fingerprint_mismatch() {
    let options = crate::content_update::tests::fixture("login");
    let update = crate::content_update::ContentUpdate::load(&options).unwrap();
    let master = update.master.clone();
    let manifest = update.manifest.clone();
    let mut cfg = config();
    cfg.updates = Some(std::sync::Arc::new(update));
    let client = TestClient::new(&cfg.secret);
    for fingerprint in ["old", master.as_str()] {
        let mut session = Session::new(&cfg);
        let mut frame = TestClient::hello();
        let mut hello = ClientHello::from_bytes(&frame.payload).unwrap();
        hello.fingerprint = fingerprint.to_owned();
        frame.payload = hello.to_bytes();
        let step = session.handle(&frame).unwrap();
        let step = session.handle(&client.login(&step.replies[0])).unwrap();
        assert_eq!(step.replies.len(), 1);
        let reply = &step.replies[0];
        if fingerprint == master {
            assert_eq!(reply.msg_type, LoginOk::TYPE);
            client.login_ok(reply);
        } else {
            assert_eq!(reply.msg_type, StatusNotice::TYPE);
            let (body, _) = client.login_response(reply);
            let notice = StatusNotice::from_bytes(&body).unwrap();
            assert_eq!(notice.kind, 7);
            assert_eq!(notice.text.as_deref(), Some(manifest.as_str()));
            assert_eq!(notice.message, None);
            assert!(matches!(session.state, State::UpdateSent));
        }
    }
    std::fs::remove_dir_all(options.assets_dir).unwrap();
}

#[test]
fn custom_login_response_installs_session_cipher_and_sends_in_order() {
    let notice = Outgoing::parse("notice:9:Login test").unwrap();
    let ping = Outgoing::new(&PingReply::default());
    let cfg = Config {
        after_login: Some(vec![notice.clone(), ping.clone()]),
        ..config()
    };
    let mut session = Session::new(&cfg);
    let client = TestClient::new(&cfg.secret);
    let hello = session.handle(&TestClient::hello()).unwrap();
    let step = session.handle(&client.login(&hello.replies[0])).unwrap();
    assert_eq!(step.replies.len(), 2);
    assert_eq!(step.replies[0].msg_type, notice.msg_type);
    assert_eq!(step.replies[1].msg_type, ping.msg_type);
    let expected = StatusNotice::new(9, concat!("Login test\nhd-server v", env!("CARGO_PKG_VERSION"))).to_bytes();
    assert_eq!(step.records[1].body, expected);
    assert!(step.records[1].encrypted);
    let (body, mut ciphers) = client.login_response(&step.replies[0]);
    assert_eq!(body, expected);
    assert_eq!(ciphers.receive(&step.replies[1]), ping.body);
    assert_eq!(session.post_login_counts(), Some((1, 0)));
    let ready = session.handle(&ciphers.send(10366, &[])).unwrap();
    assert_eq!(ready.replies[0].msg_type, SessionReady::TYPE);
    assert!(ciphers.peek(&ready.replies[0]).is_empty());
}

#[test]
fn suppressed_login_response_does_not_establish_session() {
    let cfg = Config {
        after_login: Some(Vec::new()),
        ..config()
    };
    let mut session = Session::new(&cfg);
    let client = TestClient::new(&cfg.secret);
    let hello = session.handle(&TestClient::hello()).unwrap();
    let step = session.handle(&client.login(&hello.replies[0])).unwrap();
    assert!(step.replies.is_empty());
    assert_eq!(session.post_login_counts(), None);
}

#[test]
fn full_handshake_post_login_and_ack() {
    let config = config();
    let mut session = Session::new(&config);
    let client = TestClient::new(&config.secret);

    let step = session.handle(&TestClient::hello()).unwrap();
    assert_eq!(step.replies.len(), 1);
    let server_hello = &step.replies[0];
    assert_eq!(
        (server_hello.msg_type, server_hello.payload.len()),
        (20100, 28)
    );

    let step = session.handle(&client.login(server_hello)).unwrap();
    let (ok, mut ciphers) = client.login_ok(&step.replies[0]);
    assert_eq!((ok.account_id, ok.pass_token.as_str()), (1, "token"));
    assert!(session.post_login_counts().is_some());

    let step = session.handle(&ciphers.send(10366, &[])).unwrap();
    assert_eq!(step.replies.len(), 1);
    assert_eq!(step.replies[0].msg_type, 29997);
    assert!(ciphers.peek(&step.replies[0]).is_empty());
    // A repeated 10366 does not resend.
    assert!(
        session
            .handle(&ciphers.send(10366, &[]))
            .unwrap()
            .replies
            .is_empty()
    );

    session.handle(&ciphers.send(10099, &[])).unwrap();
    assert_eq!(session.post_login_counts(), Some((1, 1)));

    // With a delay, frames are deferred, still sealed in nonce order.
    let delayed = Config {
        after_ready_delay: std::time::Duration::from_secs(1),
        after_ready: vec![Outgoing::new(&SessionReady::default()); 2],
        ..config
    };
    let mut session = Session::new(&delayed);
    let hello = session
        .handle(&TestClient::hello())
        .unwrap()
        .replies
        .remove(0);
    let step = session.handle(&client.login(&hello)).unwrap();
    let (_, mut ciphers) = client.login_ok(&step.replies[0]);
    let step = session.handle(&ciphers.send(10366, &[])).unwrap();
    assert!(step.replies.is_empty());
    assert_eq!(step.deferred.len(), 2);
    // A request arriving before the deferred send is sealed first; the
    // deferred frames follow in nonce order.
    let step2 = session.handle(&ciphers.send(13447, &[0])).unwrap();
    let types: Vec<u16> = step2.replies.iter().map(|f| f.msg_type).collect();
    assert_eq!(types, [22151, 23549]);
    assert_eq!(
        ciphers.receive(&step2.replies[0]),
        PingReply::default().to_bytes()
    );
    assert_eq!(
        ciphers.receive(&step2.replies[1]),
        HomeSync::default().to_bytes()
    );
    for out in &step.deferred {
        let (_, frame) = session.seal_deferred(out).unwrap();
        assert!(ciphers.peek(&frame).is_empty());
    }
    // 19336 after 13447: 22151 was already sent, so nothing new.
    let step3 = session.handle(&ciphers.send(19336, &[])).unwrap();
    assert!(step3.replies.is_empty());
    assert_eq!(session.seen_counts().unwrap()[&13447], 1);
}

#[test]
fn rejects_out_of_order_and_tampered_frames() {
    let config = config();
    let mut session = Session::new(&config);
    let login_first = Frame {
        msg_type: 10101,
        version: 0,
        payload: vec![0; 64],
    };
    assert!(session.handle(&login_first).is_err());

    let mut session = Session::new(&config);
    let client = TestClient::new(&config.secret);
    let hello = session
        .handle(&TestClient::hello())
        .unwrap()
        .replies
        .remove(0);
    let mut login = client.login(&hello);
    *login.payload.last_mut().unwrap() ^= 1;
    assert!(session.handle(&login).is_err());
}

#[test]
fn bad_credentials_get_a_notice_instead_of_login_ok() {
    let (store, dir) = crate::storage::test_store("bad-credentials");
    let account = store.login(&[0; 12]).unwrap();
    let config = Config {
        accounts: Some(store.clone()),
        account_home: true,
        ..config()
    };
    let mut session = Session::new(&config);
    let client = TestClient::new(&config.secret);
    let hello = session.handle(&TestClient::hello()).unwrap().replies.remove(0);
    let mut body = crate::protocol::stream::Writer::new();
    body.long(account.id).string("wrong-token");
    let step = session.handle(&client.login_body(&hello, &body.into_bytes())).unwrap();
    assert_eq!(step.replies.len(), 1);
    assert_eq!(step.replies[0].msg_type, StatusNotice::TYPE);
    let notice = StatusNotice::from_bytes(&step.records[1].body).unwrap();
    assert_eq!(notice.kind, LOGIN_TEXT_NOTICE);
    assert_eq!(
        notice.message.unwrap(),
        format!("{BAD_CREDENTIALS_TEXT}\nhd-server v{}", env!("CARGO_PKG_VERSION")),
    );
    assert!(matches!(session.state, State::LoginRejected));
    assert!(session.account.is_none());
    assert!(session.handle(&client.login(&hello)).is_err());
    assert_eq!(store.list().unwrap().as_array().unwrap().len(), 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn session_ready_does_not_consume_a_nonce() {
    let config = Config {
        after_ready: vec![
            Outgoing::new(&SessionReady::default()),
            Outgoing::new(&PingReply::default()),
            Outgoing::new(&SessionReady::default()),
            Outgoing::new(&HomeSync::default()),
        ],
        ..config()
    };
    let mut session = Session::new(&config);
    let client = TestClient::new(&config.secret);
    let hello = session
        .handle(&TestClient::hello())
        .unwrap()
        .replies
        .remove(0);
    let step = session.handle(&client.login(&hello)).unwrap();
    let (_, mut ciphers) = client.login_ok(&step.replies[0]);
    let replies = session.handle(&ciphers.send(10366, &[])).unwrap().replies;
    // Mirrors the live client: 22151 and 23549 decrypt at +2 and +4.
    assert!(ciphers.peek(&replies[0]).is_empty());
    assert_eq!(
        ciphers.receive(&replies[1]),
        PingReply::default().to_bytes()
    );
    assert_eq!(ciphers.receive(&replies[3]), HomeSync::default().to_bytes());
}

#[test]
fn tagged_client_logs_in_and_server_replies_with_tagged_nonce() {
    use crate::protocol::{client_tag, crypto};
    let config = config();
    let mut session = Session::new(&config);
    let client = TestClient::new(&config.secret);
    // A patched arm64 client with --allow-local-ranges and --bootstrap-url.
    let tag = (client_tag::REVISION << 8) | (1 << 4) | 0b0011;
    let nonce_key = client_tag::transform(&client.server_public, tag);

    let hello = session.handle(&TestClient::hello()).unwrap().replies.remove(0);
    let challenge = ServerHello::from_bytes(&hello.payload).unwrap().challenge;
    // Curve key is the real server key; only the nonce uses the tagged value.
    let public = x25519_dalek::x25519(client.secret, x25519_dalek::X25519_BASEPOINT_BYTES);
    let shared = crypto::shared(&client.secret, &client.server_public).unwrap();
    let mut login = challenge.to_vec();
    login.extend_from_slice(&client.nonce);
    login.extend_from_slice(&[0u8; 12]);
    let mut payload = public.to_vec();
    payload.extend(crypto::seal(
        &shared,
        &crypto::nonce(&[&public, &nonce_key]),
        &login,
    ));
    let frame = Frame { msg_type: 10101, version: 44182, payload };

    let step = session.handle(&frame).unwrap();
    assert_eq!(step.replies[0].msg_type, LoginOk::TYPE);
    // The response must be sealed with the tagged nonce, or the client cannot
    // open it. A plain-key nonce would fail here.
    let plain = crypto::open(
        &shared,
        &crypto::nonce(&[&client.nonce, &public, &nonce_key]),
        &step.replies[0].payload,
    )
    .expect("LoginOk opens with the tagged response nonce");
    let ok = LoginOk::from_bytes(&plain[56..]).unwrap();
    assert_eq!(ok.account_id, 1);
    // The plain server key must NOT open it (proves the server switched nonces).
    assert!(crypto::open(
        &shared,
        &crypto::nonce(&[&client.nonce, &public, &client.server_public]),
        &step.replies[0].payload,
    )
    .is_err());
}

#[test]
fn nonce_steps_apply_per_message_with_carry() {
    let mut c = Cipher::new([0; 32], [0xff; 24], vec![2, 1]);
    c.advance();
    assert_eq!(c.nonce[..2], [0x01, 0x00]);
    c.advance(); // step 1
    assert_eq!(c.nonce[0], 0x02);
    c.advance(); // last step repeats
    assert_eq!(c.nonce[0], 0x03);
}

#[test]
fn login_notice_kind_is_safe_unless_the_client_keeps_login_on_kick() {
    use crate::protocol::client_tag::REVISION;
    let base = (REVISION << 8) | (1 << 4); // revision 1, arm64, no flags
    let with_keep = base | 0b1000; // keep-login-on-kick set

    // Extended off: always the safe kind 10.
    assert_eq!(login_notice_kind(false, with_keep), 10);
    // Untagged client (tag 0): safe kind 10.
    assert_eq!(login_notice_kind(true, 0), 10);
    // Tagged but patched without keep-login-on-kick: safe kind 10.
    assert_eq!(login_notice_kind(true, base), 10);
    // Tagged with keep-login-on-kick: the richer kind 9 is safe to use.
    assert_eq!(login_notice_kind(true, with_keep), 9);
}

#[test]
fn extended_integration_turns_untagged_clients_away() {
    for (hd_mobile, text) in [(false, EXTENDED_REQUIRED_TEXT), (true, HD_MOBILE_REPATCH_TEXT)] {
        let config = Config { extended_client_integration: true, hd_mobile, ..config() };
        let mut session = Session::new(&config);
        let client = TestClient::new(&config.secret);
        let hello = session.handle(&TestClient::hello()).unwrap().replies.remove(0);
        // A stock (untagged) client authenticates with the real key, tag 0.
        let step = session.handle(&client.login(&hello)).unwrap();
        assert_eq!(step.replies.len(), 1);
        assert_eq!(step.replies[0].msg_type, StatusNotice::TYPE);
        let notice = StatusNotice::from_bytes(&step.records.last().unwrap().body).unwrap();
        assert_eq!(notice.kind, 10, "untagged clients are kicked with kind 10 (loading menu, no logout)");
        assert_eq!(
            notice.message.unwrap(),
            format!("{text}\nhd-server v{}\nhd-patcher v<unknown>", env!("CARGO_PKG_VERSION")),
        );
        assert!(matches!(session.state, State::LoginRejected));
    }
}

#[test]
fn extended_integration_admits_a_tagged_client_and_reports_its_patcher_version() {
    use crate::protocol::{client_tag, crypto};
    let config = Config {
        extended_client_integration: true,
        hd_mobile_version: Some("1.2.3-beta.1".into()),
        ..config()
    };
    let mut session = Session::new(&config);
    let client = TestClient::new(&config.secret);
    let tag = (5 << 22) | (2 << 16) | (client_tag::REVISION << 8) | (1 << 4);
    let nonce_key = client_tag::transform(&client.server_public, tag);
    let hello = session.handle(&TestClient::hello()).unwrap().replies.remove(0);
    let challenge = ServerHello::from_bytes(&hello.payload).unwrap().challenge;
    let public = x25519_dalek::x25519(client.secret, x25519_dalek::X25519_BASEPOINT_BYTES);
    let shared = crypto::shared(&client.secret, &client.server_public).unwrap();
    let mut login = challenge.to_vec();
    login.extend_from_slice(&client.nonce);
    login.extend_from_slice(&[0u8; 12]);
    let mut payload = public.to_vec();
    payload.extend(crypto::seal(&shared, &crypto::nonce(&[&public, &nonce_key]), &login));
    let frame = Frame { msg_type: 10101, version: 44182, payload };
    let step = session.handle(&frame).unwrap();
    assert_eq!(step.replies[0].msg_type, LoginOk::TYPE);
    assert!(matches!(session.state, State::Established { .. }));
    let out = Outgoing::new(&StatusNotice::new(10, "Test notice"));
    let notice = StatusNotice::from_bytes(&session.versioned_notice(&out).body).unwrap();
    assert_eq!(
        notice.message.unwrap(),
        concat!("Test notice\nhd-server v", env!("CARGO_PKG_VERSION"), "\nhd-mobile v1.2.3-beta.1\nhd-patcher v0.5.2"),
    );
}

#[test]
fn pinned_patcher_version_admits_only_that_version_in_hd_mobile_mode() {
    use crate::protocol::{client_tag, crypto};
    let tag = |minor: u32| (minor << 22) | (client_tag::REVISION << 8) | (1 << 4);
    let admitted = |config: &Config, tag: u32| {
        let mut session = Session::new(config);
        let client = TestClient::new(&config.secret);
        let nonce_key = client_tag::transform(&client.server_public, tag);
        let hello = session.handle(&TestClient::hello()).unwrap().replies.remove(0);
        let challenge = ServerHello::from_bytes(&hello.payload).unwrap().challenge;
        let public = x25519_dalek::x25519(client.secret, x25519_dalek::X25519_BASEPOINT_BYTES);
        let shared = crypto::shared(&client.secret, &client.server_public).unwrap();
        let mut login = challenge.to_vec();
        login.extend_from_slice(&client.nonce);
        login.extend_from_slice(&[0u8; 12]);
        let mut payload = public.to_vec();
        payload.extend(crypto::seal(&shared, &crypto::nonce(&[&public, &nonce_key]), &login));
        session.handle(&Frame { msg_type: 10101, version: 44182, payload }).is_ok()
    };
    let pinned = Config { hd_mobile: true, pinned_patcher_version: Some((0, 5, 0)), ..config() };
    assert!(admitted(&pinned, tag(5)));
    assert!(!admitted(&pinned, tag(4)));
    // Without hd-mobile the pin is ignored.
    let ignored = Config { hd_mobile: false, ..pinned };
    assert!(admitted(&ignored, tag(4)));
}
