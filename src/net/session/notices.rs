//! Version information for custom notices sent to the game client.
use std::{borrow::Cow, fmt::Write as _};

use super::*;

impl Session<'_> {
    /// Append the versions for this connection just before sending the notice.
    /// The content update notice carries a manifest and uses its own format.
    pub(super) fn versioned_notice<'a>(&self, out: &'a Outgoing) -> Cow<'a, Outgoing> {
        if out.msg_type == StatusNotice::TYPE
            && let Ok(mut notice) = StatusNotice::from_bytes(&out.body)
            && notice.kind != 7
            && let Some(message) = notice.message.as_mut().filter(|text| !text.is_empty())
        {
            message.push_str(concat!("\nhd-server v", env!("CARGO_PKG_VERSION")));
            if let Some(version) = &self.config.hd_mobile_version {
                write!(message, "\nhd-mobile v{version}").unwrap();
            }
            if self.config.extended_client_integration {
                if let Some((major, minor, patch)) = self.patcher_version {
                    write!(message, "\nhd-patcher v{major}.{minor}.{patch}").unwrap();
                } else {
                    message.push_str("\nhd-patcher v<unknown>");
                }
            }
            Cow::Owned(Outgoing {
                msg_type: out.msg_type,
                body: notice.to_bytes(),
                corrupt: out.corrupt,
            })
        } else {
            Cow::Borrowed(out)
        }
    }
}
