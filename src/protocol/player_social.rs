//! Friend Book, follow, likes and boat leaderboard wire messages.
use super::{messages::FriendEntry, stream::{Reader, Writer}};
use crate::net::session::Outgoing;
use anyhow::{Result, ensure};

pub(crate) enum Request {
    Book,
    Search(u64),
    Send(u64),
    Accept(u64),
    Remove(u64),
    Block(u64),
    Unblock(u64),
    Hide(u64, bool),
    SetAccepts(u64, bool),
    Following,
    Followers,
    Follow(u64),
    Unfollow(u64),
    RemoveFollower(u64),
    FollowerCount(u64),
    LikeStatus(u64, u64),
    Like(u64),
    LikeCount(u64),
    Names(Vec<u64>),
    BoatLeaderboard { friends: bool },
}

impl Request {
    pub(crate) fn decode(kind: u16, body: &[u8]) -> Result<Option<Self>> {
        let mut r = Reader::new(body);
        let request = match kind {
            17263 => Self::Book,
            19471 => Self::Search(r.long()?),
            13974 => Self::Send(r.long()?),
            11747 => Self::Accept(r.long()?),
            15568 => Self::Remove(r.long()?),
            17920 => Self::Block(r.long()?),
            16026 => Self::Unblock(r.long()?),
            12453 | 19543 => Self::Hide(r.long()?, kind == 12453),
            19249 => Self::SetAccepts(r.long()?, r.bool()?),
            19838 => Self::Following,
            12867 => Self::Followers,
            16389 => Self::Follow(r.long()?),
            16858 => Self::Unfollow(r.long()?),
            10066 => Self::RemoveFollower(r.long()?),
            14497 => Self::FollowerCount(r.long()?),
            10993 => Self::LikeStatus(r.long()?, r.long()?),
            16487 => Self::Like(r.long()?),
            17970 => Self::LikeCount(r.long()?),
            14635 => {
                let count = r.vint()?;
                ensure!(count <= 10_000, "too many requested farm names");
                Self::Names((0..count).map(|_| r.long()).collect::<Result<_>>()?)
            }
            17887 => {
                let count = usize::try_from(r.vint()?)?;
                r.raw(count.checked_mul(8).ok_or_else(|| anyhow::anyhow!("leaderboard list overflow"))?)?;
                if r.bool()? || !r.is_empty() {
                    r.long()?;
                }
                Self::BoatLeaderboard { friends: true }
            }
            16063 => {
                if !r.is_empty() && r.bool()? {
                    r.long()?;
                }
                Self::BoatLeaderboard { friends: false }
            }
            _ => return Ok(None),
        };
        r.finish()?;
        Ok(Some(request))
    }
}

fn outgoing(msg_type: u16, encode: impl FnOnce(&mut Writer)) -> Outgoing {
    let mut w = Writer::new();
    encode(&mut w);
    Outgoing { msg_type, body: w.into_bytes(), corrupt: false }
}

fn list(w: &mut Writer, entries: &[FriendEntry]) {
    w.vint(entries.len() as u32);
    for entry in entries {
        entry.encode(w);
    }
}

pub(crate) fn book(entries: &[FriendEntry]) -> Outgoing {
    outgoing(20890, |w| {
        w.vint(3);
        list(w, entries);
    })
}

pub(crate) fn search(entry: Option<&FriendEntry>) -> Outgoing {
    outgoing(25067, |w| {
        w.bool(entry.is_some());
        if let Some(entry) = entry {
            entry.encode(w);
        }
    })
}

pub(crate) fn update(entry: &FriendEntry) -> Outgoing {
    outgoing(29281, |w| entry.encode(w))
}

pub(crate) fn result(kind: u16, id: u64, code: u32) -> Outgoing {
    outgoing(kind, |w| {
        w.long(id).vint(code);
    })
}

pub(crate) fn accepts(value: bool) -> Outgoing {
    outgoing(20227, |w| {
        w.bool(value).vint(0);
    })
}

pub(crate) fn follow_result(result: u32, op: u32, entry: &FriendEntry) -> Outgoing {
    outgoing(28885, |w| {
        w.vint(result).vint(op).bool(true);
        entry.encode(w);
    })
}

pub(crate) fn followers(more: bool, entries: &[FriendEntry]) -> Outgoing {
    outgoing(22011, |w| {
        w.bool(more);
        list(w, entries);
    })
}

pub(crate) fn like_status(farm: u64, own: u64, liked: bool) -> Outgoing {
    outgoing(20316, |w| {
        w.long(farm).long(own).bool(liked);
    })
}

pub(crate) fn names(entries: &[FriendEntry]) -> Outgoing {
    outgoing(21136, |w| {
        w.vint(entries.len() as u32);
        for entry in entries {
            w.long(entry.id).int(u32::MAX).string(&entry.name).int(u32::MAX);
        }
    })
}

pub(crate) fn boat_leaderboard(friends: bool, rows: &[(FriendEntry, u32)]) -> Outgoing {
    outgoing(if friends { 23917 } else { 25886 }, |w| {
        w.vint(rows.len() as u32);
        for (index, (farm, points)) in rows.iter().enumerate() {
            w.vint(index as u32 + 1).vint(*points).signed_vint(-1)
                .long(farm.id).string(&farm.name).vint(farm.values[0]).long(farm.id);
        }
    })
}
