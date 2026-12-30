use super::{handshake::BAD_CREDENTIALS_TEXT, handshake::EXTENDED_REQUIRED_TEXT, handshake::HD_MOBILE_REPATCH_TEXT, replies::prepare_own_home, turns::{CHECKSUM_MISMATCH_TEXT, IN_GAME_MISMATCH_TEXT}, *};
use crate::protocol::messages::{
    HomeSync, LoginOkTail, PingReply, RoadsidePurchaseResult, SessionReady,
};

mod delivery;
mod handshake;
mod replies;
mod social;
mod town;
mod turns;
mod visits;

/// Plays the client side of the handshake against a session, returning
/// the client's (rx, tx) ciphers: rx decrypts server frames.
pub(crate) struct TestClient {
    pub secret: [u8; 32],
    pub server_public: [u8; 32],
    pub nonce: [u8; 24],
}

impl TestClient {
    pub fn new(server_secret: &[u8; 32]) -> Self {
        Self {
            secret: [7; 32],
            server_public: x25519_dalek::x25519(
                *server_secret,
                x25519_dalek::X25519_BASEPOINT_BYTES,
            ),
            nonce: [11; 24],
        }
    }
    pub fn hello() -> Frame {
        Frame {
            msg_type: 10100,
            version: 0,
            payload: ClientHello {
                protocol: 3,
                key_version: 14,
                major: 1,
                minor: 43,
                build: 150,
                fingerprint: "synthetic-test-fingerprint".into(),
                unknown: [2, 2],
            }
            .to_bytes(),
        }
    }
    pub fn login(&self, server_hello: &Frame) -> Frame {
        self.login_body(server_hello, &[0; 12])
    }
    pub(crate) fn login_body(&self, server_hello: &Frame, body: &[u8]) -> Frame {
        let challenge = ServerHello::from_bytes(&server_hello.payload)
            .unwrap()
            .challenge;
        let public = x25519_dalek::x25519(self.secret, x25519_dalek::X25519_BASEPOINT_BYTES);
        let shared = crypto::shared(&self.secret, &self.server_public).unwrap();
        let mut login = challenge.to_vec();
        login.extend_from_slice(&self.nonce);
        login.extend_from_slice(body);
        let mut payload = public.to_vec();
        payload.extend(crypto::seal(
            &shared,
            &crypto::nonce(&[&public, &self.server_public]),
            &login,
        ));
        Frame {
            msg_type: 10101,
            version: 44182,
            payload,
        }
    }
    /// Decrypts LoginOk; returns (body, rx cipher, tx cipher).
    pub fn login_ok(&self, ok: &Frame) -> (LoginOk, ClientCiphers) {
        let (body, ciphers) = self.login_response(ok);
        (LoginOk::from_bytes(&body).unwrap(), ciphers)
    }

    fn login_response(&self, response: &Frame) -> (Vec<u8>, ClientCiphers) {
        let public = x25519_dalek::x25519(self.secret, x25519_dalek::X25519_BASEPOINT_BYTES);
        let shared = crypto::shared(&self.secret, &self.server_public).unwrap();
        let plain = crypto::open(
            &shared,
            &crypto::nonce(&[&self.nonce, &public, &self.server_public]),
            &response.payload,
        )
        .unwrap();
        let key: [u8; 32] = plain[24..56].try_into().unwrap();
        (
            plain[56..].to_vec(),
            ClientCiphers {
                rx: Cipher::new(key, plain[..24].try_into().unwrap(), vec![2]),
                tx: Cipher::new(key, self.nonce, vec![2]),
            },
        )
    }
}

pub(crate) struct ClientCiphers {
    rx: Cipher,
    tx: Cipher,
}

impl ClientCiphers {
    pub fn send(&mut self, msg_type: u16, body: &[u8]) -> Frame {
        Frame {
            msg_type,
            version: 44182,
            payload: self.tx.seal(body),
        }
    }
    pub fn receive(&mut self, frame: &Frame) -> Vec<u8> {
        self.rx.open(&frame.payload).unwrap()
    }
    /// Like the real client for 29997: check without consuming a nonce.
    pub fn peek(&self, frame: &Frame) -> Vec<u8> {
        crypto::open(&self.rx.key, &self.rx.nonce, &frame.payload).unwrap()
    }
}

pub(crate) fn config() -> Config {
    Config {
        secret: [1; 32],
        account_id: 1,
        pass_token: "token".into(),
        accounts: None,
        account_home: false,
        replay_commands: false,
        eject_on_checksum_mismatch: false,
        updates: None,
        dev_friends: false,
        progress: crate::game::progression::Overrides::default(),
        after_login: None,
        after_ready: vec![Outgoing::new(&SessionReady::default())],
        after_ready_delay: std::time::Duration::ZERO,
        replies: Config::default_replies(),
        repeat_triggers: Vec::new(),
        after_ready_every: false,
        login_ok_tail: LoginOkTail::Legacy,
        s2c_nonce_steps: vec![2],
        idle: std::time::Duration::from_secs(300),
        scenario: "test".into(),
        extended_client_integration: false,
        hd_mobile: false,
        hd_mobile_version: None,
        patcher_version_bounds: crate::patcher_version::BoundsCache::fixed(
            crate::protocol::client_tag::VersionBounds::default(),
        ),
        pinned_patcher_version: None,
    }
}

fn at_clock_of(sent: &OwnHomeData, mut expected: OwnHomeData) -> OwnHomeData {
    assert!(crate::replay::now_ms() / 1000 - u64::from(sent.clock) < 60);
    expected.clock = sent.clock;
    expected.account_id = sent.account_id;
    expected.second_id = sent.second_id;
    if let (Some(expected_left), Some(&sent_left)) = (expected.avatar_stats.get_mut(&1900070), sent.avatar_stats.get(&1900070)) {
        *expected_left = sent_left;
    }
    expected
}
