//! Client patch tag recovered from the Login nonce.
//!
//! hd-patcher embeds the server public key three times in the game library:
//! two copies feed the X25519 curve (Login encryption and first-response
//! decryption) and one feeds only the BLAKE2b nonce derivation. The patcher
//! writes a derived value into that nonce copy, so the login nonce the client
//! computes identifies which patch produced it, while the curve path and an
//! untagged (tag 0) client are unaffected.
//!
//! The server derives every nonce key a current patcher could embed and tries
//! each when a client logs in; the one that authenticates reveals the tag. The
//! patcher version rides bits 16-31, so the server sweeps a bounded version
//! window (see [`candidates`]); versions outside it cannot authenticate.
//!
//! Keep `REVISION`, the bit layout and [`transform`] in sync with hd-patcher's
//! `src/native/tag.rs`.

/// Tag scheme revision (bits 8-15 of the tag). Bump in lockstep with the
/// patcher when the layout or transform changes.
pub const REVISION: u32 = 1;

/// Inclusive upper bounds of the patcher-version sweep (bits 16-31). The sweep
/// always starts at 0.0.0; a client built by a patcher above these bounds (or,
/// in pinned mode, a different version) cannot authenticate. [`Default`] is the
/// conservative fallback used when the latest release cannot be looked up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VersionBounds {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

impl Default for VersionBounds {
    fn default() -> Self {
        Self { major: 1, minor: 15, patch: 15 }
    }
}

/// The nonce-copy value for a server public key and tag. Tag 0 is the
/// identity, i.e. an untagged client embeds the real key unchanged.
pub fn transform(public: &[u8; 32], tag: u32) -> [u8; 32] {
    let mut out = *public;
    let mask = tag.to_le_bytes();
    for i in 0..4 {
        out[i] ^= mask[i];
    }
    out
}

fn push_version(public: &[u8; 32], major: u32, minor: u32, patch: u32, out: &mut Vec<(u32, [u8; 32])>) {
    let version = ((major & 0xf) << 28) | ((minor & 0x3f) << 22) | ((patch & 0x3f) << 16);
    for abi in 0..3u32 {
        for flags in 0..16u32 {
            let tag = version | (REVISION << 8) | (abi << 4) | flags;
            out.push((tag, transform(public, tag)));
        }
    }
}

/// Every `(tag, nonce_key)` a current patcher could emit for this server key:
/// the untagged identity first (so a stock client still authenticates and can
/// then be handled), then the patcher versions to accept, each crossed with
/// ABI and the redirection flags. Bits 0-3 flags, 4-5 ABI, 8-15 revision,
/// 16-31 patcher version.
///
/// `pinned` (hd-mobile only, lib-configured) restricts the sweep to a single
/// version; otherwise every version from 0.0.0 up to `bounds` is swept.
pub fn candidates(
    public: &[u8; 32],
    pinned: Option<(u32, u32, u32)>,
    bounds: VersionBounds,
) -> Vec<(u32, [u8; 32])> {
    let mut out = vec![(0u32, *public)];
    match pinned {
        Some((major, minor, patch)) => push_version(public, major, minor, patch, &mut out),
        None => {
            for major in 0..=bounds.major {
                for minor in 0..=bounds.minor {
                    for patch in 0..=bounds.patch {
                        push_version(public, major, minor, patch, &mut out);
                    }
                }
            }
        }
    }
    out
}

/// A decoded tag, for logging which patch produced a client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Decoded {
    pub revision: u32,
    /// Patcher version (major, minor, patch).
    pub version: (u32, u32, u32),
    pub abi: &'static str,
    pub allow_local_ranges: bool,
    pub bootstrap_url: bool,
    pub side_by_side: bool,
    pub keep_login_on_kick: bool,
}

/// `None` for the untagged identity (tag 0).
pub fn decode(tag: u32) -> Option<Decoded> {
    if tag == 0 {
        return None;
    }
    Some(Decoded {
        revision: (tag >> 8) & 0xff,
        version: ((tag >> 28) & 0xf, (tag >> 22) & 0x3f, (tag >> 16) & 0x3f),
        abi: match (tag >> 4) & 0b11 {
            0 => "x86",
            1 => "arm64-v8a",
            2 => "armeabi-v7a",
            _ => "unknown",
        },
        allow_local_ranges: tag & 1 != 0,
        bootstrap_url: tag & 2 != 0,
        side_by_side: tag & 4 != 0,
        keep_login_on_kick: tag & 8 != 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tag_zero_is_the_untagged_identity() {
        let key = [0x33; 32];
        assert_eq!(transform(&key, 0), key);
        assert_eq!(candidates(&key, None, VersionBounds::default())[0], (0, key));
        assert_eq!(decode(0), None);
    }

    #[test]
    fn candidates_are_distinct_and_decode_round_trips() {
        let key = [0x33; 32];
        let bounds = VersionBounds::default();
        let cands = candidates(&key, None, bounds);
        let versions = (bounds.major + 1) * (bounds.minor + 1) * (bounds.patch + 1);
        assert_eq!(cands.len() as u32, 1 + versions * 3 * 16);
        let keys: std::collections::HashSet<_> = cands.iter().map(|(_, k)| *k).collect();
        assert_eq!(keys.len(), cands.len(), "nonce keys must be distinct");
        // revision 1, version 0.3.0, arm64, local-ranges + side-by-side.
        let tag = (3 << 22) | (REVISION << 8) | (1 << 4) | 0b0101;
        let d = decode(tag).unwrap();
        assert_eq!(d.abi, "arm64-v8a");
        assert!(d.allow_local_ranges && d.side_by_side && !d.bootstrap_url);
        assert!(!d.keep_login_on_kick);
        assert_eq!(d.revision, REVISION);
        assert_eq!(d.version, (0, 3, 0));
        // The 0.3.0 arm64 tag is actually in the swept candidate set.
        assert!(cands.iter().any(|(t, _)| *t == tag));
    }

    #[test]
    fn pinned_version_sweeps_only_that_version() {
        let key = [0x33; 32];
        let cands = candidates(&key, Some((0, 4, 2)), VersionBounds::default());
        // Identity + exactly one version crossed with 3 ABIs * 16 flags.
        assert_eq!(cands.len(), 1 + 3 * 16);
        let want = (4u32 << 22) | (2 << 16);
        assert!(cands[1..].iter().all(|(t, _)| t & 0xffff_0000 == want));
    }

    #[test]
    fn narrow_bounds_cover_up_to_the_ceiling() {
        let key = [0x33; 32];
        let bounds = VersionBounds { major: 0, minor: 4, patch: 3 };
        let cands = candidates(&key, None, bounds);
        assert_eq!(cands.len(), 1 + (1 * 5 * 4) * 3 * 16);
        // 0.4.3 (a client three patch releases above 0.4.0) is covered.
        let tag = (4 << 22) | (3 << 16) | (REVISION << 8);
        assert!(cands.iter().any(|(t, _)| *t == tag));
    }
}
