//! Settings shared by every session.
use super::Outgoing;
use crate::protocol::messages::{EmptyFriendList, HomeSync, LoginOkTail, OwnHomeData, PingReply};

pub struct Config {
    pub secret: [u8; 32],
    pub account_id: u64,
    pub pass_token: String,
    /// Persistent runtime identity; None keeps explicit isolated test configs.
    pub accounts: Option<std::sync::Arc<crate::storage::Store>>,
    /// Use the account's current stored home instead of an explicit experiment list.
    pub account_home: bool,
    pub replay_commands: bool,
    /// End the session when an own-farm turn checksum disagrees.
    pub eject_on_checksum_mismatch: bool,
    pub updates: Option<std::sync::Arc<crate::content_update::ContentUpdate>>,
    pub dev_friends: bool,
    /// Nonpersistent overrides, reapplied whenever a stored home is sent.
    pub progress: crate::game::progression::Overrides,
    /// Replace the LoginOk response. None sends the normal LoginOk;
    /// an empty list suppresses the response entirely.
    pub after_login: Option<Vec<Outgoing>>,
    /// Sent after the client's `PostLoginReady` (10366), in order.
    pub after_ready: Vec<Outgoing>,
    /// How the LoginOk body ends (crash investigation, RECONCILIATION.md T5).
    pub login_ok_tail: LoginOkTail,
    /// Server→client nonce advance per message; the last entry repeats.
    pub s2c_nonce_steps: Vec<u16>,
    /// Delay between receiving 10366 and sending `after_ready`.
    pub after_ready_delay: std::time::Duration,
    /// Request-triggered replies: when the client sends `trigger`, send each
    /// listed message. Each reply TYPE is sent at most once per connection.
    pub replies: Vec<(u16, Vec<Outgoing>)>,
    /// Triggers whose replies are sent on EVERY occurrence (e.g. 13198,
    /// which the client sends at startup and again when visiting Greg).
    pub repeat_triggers: Vec<u16>,
    /// Server policy: re-send on each own-farm mode notification (10366).
    /// : this mode-entry path needs no snapshot; official resend behavior
    /// is unknown. False resumes the retained own world without a new packet.
    pub after_ready_every: bool,
    /// Close a connection after this long without client bytes.
    pub idle: std::time::Duration,
    /// Free-form experiment label written into every transcript line.
    pub scenario: String,
    /// Extended client integration (default on): require a tagged client
    /// (turn untagged ones away) and send login status notices to tagged
    /// clients as kind 9 instead of kind 10. Needs a client patched with
    /// hd-patcher > 0.4.0.
    pub extended_client_integration: bool,
    /// Whether hd-mobile mode is on (every client shares one account). Gates
    /// [`Self::pinned_patcher_version`].
    pub hd_mobile: bool,
    pub hd_mobile_version: Option<String>,
    /// Upper bound of the accepted patcher-version sweep, derived from the
    /// latest hd-patcher release and refreshed at login once its TTL lapses.
    pub patcher_version_bounds: crate::patcher_version::BoundsCache,
    /// Set through `Options` only (no CLI/TOML): accept exactly one patcher version instead of
    /// the whole sweep. Honored only in hd-mobile mode; ignored otherwise.
    pub pinned_patcher_version: Option<(u32, u32, u32)>,
}

impl Config {
    pub(super) fn generated_visitors_disabled(&self) -> bool {
        self.updates.as_ref().is_some_and(|update| update.disable_visitors)
    }

    /// Live-verified minimal farm data, sent after 10366 (verified with a 7 s delay).
    pub fn default_after_ready() -> Vec<Outgoing> {
        vec![Outgoing::new(&OwnHomeData::default())]
    }

    /// HOME_PROTOCOL.md: 19336 is released by 22151; 13447 by 23549, whose
    /// install step needs 22151 first.
    pub fn default_replies() -> Vec<(u16, Vec<Outgoing>)> {
        let ping = Outgoing::new(&PingReply::default());
        vec![
            // : marks the client's friend state received, not a farm visit.
            (19838, vec![Outgoing::new(&EmptyFriendList)]),
            (19336, vec![ping.clone()]),
            (13447, vec![ping, Outgoing::new(&HomeSync::default())]),
        ]
    }
}
