//! Caches the client-tag version-sweep bounds, derived from the latest
//! hd-patcher release and refreshed at most once per TTL.
//!
//! The client tag carries the patcher version (see `protocol::client_tag`), and
//! the server must reproduce it to authenticate a login, so it sweeps every
//! version from 0.0.0 up to a ceiling. That ceiling is the latest published
//! hd-patcher release plus [`HEADROOM`] on both the minor and patch components,
//! so clients built with a somewhat newer patcher than the server still
//! connect (e.g. latest 0.3.0 accepts up to 0.6.3).
//!
//! The lookup is lazy: [`BoundsCache::refresh_if_stale`] is called when a client
//! logs in and re-fetches only if the cached value is older than the TTL (one
//! hour), which stays well under GitHub's unauthenticated rate limit. On any
//! failure the previous bounds are kept (initially [`VersionBounds::default`]).

use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::protocol::client_tag::VersionBounds;

/// GitHub release API for the patcher. A wrong or unreachable URL simply means
/// the bounds stay at their previous (initially default) value.
const LATEST_RELEASE_URL: &str =
    "https://api.github.com/repos/eliaswen/hd-patcher/releases/latest";

/// Versions of headroom accepted above the latest release, on both the minor
/// and patch components (latest 0.3.0 -> accept up to 0.6.3).
const HEADROOM: u32 = 3;

/// How long a looked-up ceiling is trusted before the next login re-fetches it.
pub const DEFAULT_TTL: Duration = Duration::from_secs(60 * 60);

struct Inner {
    bounds: VersionBounds,
    /// When the ceiling was last (re)fetched; `None` means never.
    last_fetch: Option<Instant>,
}

/// Shared, lazily-refreshed version-sweep ceiling.
pub struct BoundsCache {
    inner: Mutex<Inner>,
    /// `None` disables network lookups entirely (tests and fixed deployments).
    ttl: Option<Duration>,
}

impl BoundsCache {
    /// A cache that never hits the network and always returns `bounds`.
    #[cfg(test)]
    pub fn fixed(bounds: VersionBounds) -> Self {
        Self {
            inner: Mutex::new(Inner { bounds, last_fetch: Some(Instant::now()) }),
            ttl: None,
        }
    }

    /// A cache that re-fetches the latest release at most once per `ttl`.
    /// Starts at [`VersionBounds::default`] until the first refresh.
    pub fn fetching(ttl: Duration) -> Self {
        Self {
            inner: Mutex::new(Inner { bounds: VersionBounds::default(), last_fetch: None }),
            ttl: Some(ttl),
        }
    }

    /// The currently cached sweep ceiling.
    pub fn get(&self) -> VersionBounds {
        self.inner.lock().unwrap().bounds
    }

    /// Re-fetch the latest release if the cached ceiling is older than the TTL.
    /// A no-op for a [`Self::fixed`] cache. The TTL slot is reserved before the
    /// network call, so concurrent logins and repeated failures stay within one
    /// request per TTL.
    pub async fn refresh_if_stale(&self) {
        let Some(ttl) = self.ttl else {
            return;
        };
        {
            let mut inner = self.inner.lock().unwrap();
            let stale = inner.last_fetch.is_none_or(|at| at.elapsed() >= ttl);
            if !stale {
                return;
            }
            // Reserve this TTL window even if the fetch below fails, so a flaky
            // lookup cannot be retried on every login.
            inner.last_fetch = Some(Instant::now());
        }
        match fetch_latest().await {
            Ok((major, minor, patch)) => {
                let bounds = ceiling(major, minor, patch);
                self.inner.lock().unwrap().bounds = bounds;
                tracing::info!(
                    latest = %format_args!("{major}.{minor}.{patch}"),
                    sweep_ceiling = %format_args!("{}.{}.{}", bounds.major, bounds.minor, bounds.patch),
                    "refreshed client-tag version sweep from the latest hd-patcher release"
                );
            }
            Err(error) => tracing::warn!(
                error = format_args!("{error:#}"),
                "could not look up the latest hd-patcher release; keeping the current version-sweep bounds"
            ),
        }
    }
}

/// The inclusive sweep ceiling for a release: minor and patch each gain
/// [`HEADROOM`], clamped to the tag's field widths (minor/patch 6 bits).
fn ceiling(major: u32, minor: u32, patch: u32) -> VersionBounds {
    VersionBounds {
        major: major & 0xf,
        minor: (minor + HEADROOM).min(0x3f),
        patch: (patch + HEADROOM).min(0x3f),
    }
}

/// Fetch and parse `tag_name` (e.g. `v0.4.1` or `0.4.1`) into (major, minor, patch).
async fn fetch_latest() -> anyhow::Result<(u32, u32, u32)> {
    use anyhow::Context;
    let client = reqwest::Client::builder()
        .tls_backend_preconfigured(crate::tls::client_config()?)
        .user_agent(concat!("hd-server/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(5))
        .build()?;
    let body: serde_json::Value = client
        .get(LATEST_RELEASE_URL)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let tag = body
        .get("tag_name")
        .and_then(serde_json::Value::as_str)
        .context("release has no tag_name")?;
    parse_version(tag)
}

fn parse_version(tag: &str) -> anyhow::Result<(u32, u32, u32)> {
    use anyhow::Context;
    // Accept a leading 'v' and ignore any pre-release/build suffix.
    let core = tag.trim().trim_start_matches('v');
    let core = core.split(['-', '+']).next().unwrap_or(core);
    let mut parts = core.split('.');
    let major = parts.next().context("empty version")?.parse()?;
    let minor = parts.next().unwrap_or("0").parse()?;
    let patch = parts.next().unwrap_or("0").parse()?;
    Ok((major, minor, patch))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tag_forms() {
        assert_eq!(parse_version("v0.4.1").unwrap(), (0, 4, 1));
        assert_eq!(parse_version("1.2.3").unwrap(), (1, 2, 3));
        assert_eq!(parse_version("0.4").unwrap(), (0, 4, 0));
        assert_eq!(parse_version("v2").unwrap(), (2, 0, 0));
        assert_eq!(parse_version("0.4.1-rc.2").unwrap(), (0, 4, 1));
        assert!(parse_version("nightly").is_err());
    }

    #[test]
    fn ceiling_adds_headroom_to_minor_and_patch() {
        // 0.3.0 latest -> accept everything up to 0.6.3.
        assert_eq!(ceiling(0, 3, 0), VersionBounds { major: 0, minor: 6, patch: 3 });
        // Clamps to the 6-bit field widths.
        assert_eq!(ceiling(1, 62, 62).minor, 0x3f);
        assert_eq!(ceiling(1, 62, 62).patch, 0x3f);
    }

    #[test]
    fn fixed_cache_never_reports_stale_bounds() {
        let cache = BoundsCache::fixed(VersionBounds { major: 0, minor: 9, patch: 9 });
        assert_eq!(cache.get(), VersionBounds { major: 0, minor: 9, patch: 9 });
    }

    #[tokio::test]
    #[ignore = "needs network access to GitHub"]
    async fn looks_up_the_latest_release_over_https() {
        fetch_latest().await.unwrap();
    }

    #[tokio::test]
    async fn fixed_cache_refresh_is_a_noop() {
        let cache = BoundsCache::fixed(VersionBounds::default());
        cache.refresh_if_stale().await; // must not touch the network
        assert_eq!(cache.get(), VersionBounds::default());
    }
}
