//! Wire encoders and request decoders for the neighborhood protocol.
use super::stream::{Reader, Writer};
use crate::game::neighborhood::{Entry, Inbox, InboxKind, Neighborhood, Settings, StreamKind};
use crate::net::session::Outgoing;
use anyhow::{Context, Result, ensure};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvatarNeighborhood {
    pub id: u64,
    pub name: String,
    pub role: u32,
    pub badge: [u32; 3],
}
impl AvatarNeighborhood {
    pub fn encode(&self, w: &mut Writer) {
        w.long(self.id).string(&self.name).vint(self.role);
        badge(w, self.badge);
    }
    pub fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let id = r.long()?;
        let name = text(r)?;
        let role = r.vint()?;
        ensure!(
            id != 0 && (1..=4).contains(&role),
            "invalid neighborhood avatar"
        );
        Ok(Self {
            id,
            name,
            role,
            badge: read_badge(r)?,
        })
    }
}
fn badge(w: &mut Writer, values: [u32; 3]) {
    for value in values {
        w.vint(value);
    }
}
fn read_badge(r: &mut Reader<'_>) -> Result<[u32; 3]> {
    Ok([r.vint()?, r.vint()?, r.vint()?])
}
fn text(r: &mut Reader<'_>) -> Result<String> {
    Ok(r.string()?.unwrap_or_default())
}
fn zeroes(w: &mut Writer, count: usize) {
    for _ in 0..count {
        w.vint(0);
    }
}
fn outgoing(msg_type: u16, w: Writer) -> Outgoing {
    Outgoing {
        msg_type,
        body: w.into_bytes(),
        corrupt: false,
    }
}
pub(crate) fn report_result(result: u32) -> Outgoing {
    let mut w = Writer::new();
    w.vint(0).vint(result);
    outgoing(21444, w)
}
pub(crate) fn empty(msg_type: u16) -> Outgoing {
    outgoing(msg_type, Writer::new())
}
pub(crate) fn value(msg_type: u16, value: u32) -> Outgoing {
    let mut w = Writer::new();
    w.vint(value);
    outgoing(msg_type, w)
}

fn header(w: &mut Writer, n: &Neighborhood) {
    let s = &n.settings;
    w.vint(s.kind)
        .vint(n.members.len() as u32)
        .vint(s.min_level)
        .bool(s.flag)
        .string(&s.name)
        .long(n.id);
    badge(w, s.badge);
    w.string(&s.description)
        .vint(0)
        .long(n.leader())
        .bool(false);
    zeroes(w, 3 + 18 + 3);
    w.bool(false)
        .vint(0)
        .bool(false)
        .vint(0)
        .bytes(&[])
        .vint(0)
        .vint(0)
        .u8(0);
}
fn full(w: &mut Writer, n: &Neighborhood) {
    w.string(&n.settings.name);
    header(w, n);
    w.vint(n.members.len() as u32);
    for (&id, member) in &n.members {
        w.long(id).string(&member.name);
        zeroes(w, 5);
        w.u8(0).vint(member.role);
    }
    w.vint(0);
}
pub(crate) fn update(n: &Neighborhood) -> Outgoing {
    let mut w = Writer::new();
    full(&mut w, n);
    outgoing(26968, w)
}
pub(crate) fn join(n: Option<&Neighborhood>, reason: u32, detail: u32) -> Outgoing {
    let mut w = Writer::new();
    w.bool(n.is_some());
    if let Some(n) = n {
        full(&mut w, n);
    }
    w.vint(reason).vint(detail);
    outgoing(28057, w)
}
pub(crate) fn join_failed(reason: u32, detail: u32) -> Outgoing {
    let mut w = Writer::new();
    w.vint(detail).vint(reason);
    outgoing(20162, w)
}
pub(crate) fn search(groups: &[&Neighborhood], default: bool) -> Outgoing {
    let mut w = Writer::new();
    w.vint(groups.len() as u32);
    for n in groups {
        header(&mut w, n);
    }
    if !default {
        w.string("");
    }
    outgoing(if default { 21895 } else { 23933 }, w)
}
fn entry(w: &mut Writer, e: &Entry, viewer: u64) {
    let subtype = match e.kind {
        StreamKind::Chat(_) => 2,
        StreamKind::Request(_) => 3,
        StreamKind::Event { .. } => 4,
        StreamKind::Notice(_) => 8,
    };
    w.vint(subtype)
        .vint(0)
        .vint(0)
        .u8(u8::from(e.author != viewer && !e.seen.contains(&viewer)))
        .long(e.id)
        .long(e.author)
        .string(&e.name)
        .vint(0)
        .vint(e.role)
        .vint(0);
    match &e.kind {
        StreamKind::Chat(text) => {
            w.string(text);
        }
        StreamKind::Request(text) => {
            w.string(&e.name).string(text).vint(0);
        }
        StreamKind::Event {
            kind,
            other_id,
            other_name,
        } => {
            w.vint(*kind).long(*other_id).string(other_name).vint(0);
        }
        StreamKind::Notice(text) => {
            w.string(&e.name).string(text);
            zeroes(w, 3);
        }
    }
}
pub(crate) fn stream(entries: &[&Entry], viewer: u64) -> Outgoing {
    let mut w = Writer::new();
    w.vint(entries.len() as u32);
    for e in entries {
        entry(&mut w, e, viewer);
    }
    outgoing(27171, w)
}
pub(crate) fn post_result(e: Option<&Entry>, viewer: u64) -> Outgoing {
    let mut w = Writer::new();
    w.vint(if e.is_some() { 0 } else { 1 }).bool(e.is_some());
    if let Some(e) = e {
        entry(&mut w, e, viewer);
    }
    outgoing(25733, w)
}
fn inbox_entry(w: &mut Writer, e: &Inbox) {
    let kind = match e.kind {
        InboxKind::Accepted => 3,
        InboxKind::Invitation => 4,
        InboxKind::Kick => 5,
        InboxKind::Settings => 6,
    };
    w.vint(kind)
        .long(e.id)
        .long(e.actor)
        .string(&e.actor_name)
        .vint(0)
        .vint(0)
        .u8(1);
    match e.kind {
        InboxKind::Invitation => {
            w.long(e.neighborhood).string(&e.name);
            badge(w, e.badge);
            w.bool(false);
        }
        InboxKind::Accepted => {
            w.long(e.neighborhood).string(&e.name).string("");
            badge(w, e.badge);
        }
        InboxKind::Kick => {
            w.string(&e.name).long(e.neighborhood).string("");
            badge(w, e.badge);
        }
        InboxKind::Settings => {
            w.string(&e.name).long(e.neighborhood).string("").vint(0);
            badge(w, e.badge);
        }
    }
}
pub(crate) fn inbox(entries: &[Inbox]) -> Outgoing {
    let mut w = Writer::new();
    w.vint(entries.len() as u32);
    for e in entries {
        inbox_entry(&mut w, e);
    }
    outgoing(26279, w)
}
pub(crate) fn inbox_added(e: &Inbox) -> Outgoing {
    let mut w = Writer::new();
    inbox_entry(&mut w, e);
    outgoing(23698, w)
}
pub(crate) fn membership_command(id: u64, join: bool, command_id: u32) -> Outgoing {
    let mut w = Writer::new();
    w.vint(if join { 134 } else { 135 }).long(id);
    if join {
        w.string("").bool(false);
        zeroes(&mut w, 5);
        w.bool(false);
    }
    w.vint(command_id).vint(0);
    outgoing(28430, w)
}

#[derive(Debug)]
pub(crate) enum Request {
    Create(Settings),
    Edit(Settings),
    Join(u64),
    RequestJoin(u64, String),
    Respond(u64, bool),
    Invite(u64),
    Accept(u64),
    Decline(u64),
    Role(u32, u64),
    Leave,
    Kick(u64),
    Search(String),
    DefaultSearch(Vec<u64>, String),
    Chat(String),
    Notice(String),
    Delete(u64),
    Seen(Vec<u64>),
    Report(u64, u64, u32),
    Refresh,
    Board,
    Donate,
    TradingStats,
}
impl Request {
    pub fn decode(kind: u16, body: &[u8]) -> Result<Option<Self>> {
        let mut r = Reader::new(body);
        let result = match kind {
            12793 | 11362 => {
                let badge = read_badge(&mut r)?;
                // The settings encoder writes kind/level/flag before the strings.
                let (name, motto, description, kind_value, min_level, flag, language) =
                    if kind == 12793 {
                        let name = text(&mut r)?;
                        let motto = text(&mut r)?;
                        let description = text(&mut r)?;
                        let kind_value = r.vint()?;
                        let min_level = r.vint()?;
                        let flag = r.bool()?;
                        let language = text(&mut r)?;
                        ensure!(r.long()? == 0, "create contains existing neighborhood ID");
                        (
                            name,
                            motto,
                            description,
                            kind_value,
                            min_level,
                            flag,
                            language,
                        )
                    } else {
                        let kind_value = r.vint()?;
                        let min_level = r.vint()?;
                        let flag = r.bool()?;
                        let motto = text(&mut r)?;
                        let description = text(&mut r)?;
                        let language = text(&mut r)?;
                        // 0x6539a0 is the constructor for the two-word object; 0x6bb7f0 reads two BE32 values.
                        r.int()?;
                        r.int()?;
                        (
                            String::new(),
                            motto,
                            description,
                            kind_value,
                            min_level,
                            flag,
                            language,
                        )
                    };
                let s = Settings {
                    name,
                    motto,
                    description,
                    badge,
                    kind: kind_value,
                    min_level,
                    flag,
                    language,
                };
                if kind == 12793 {
                    Self::Create(s)
                } else {
                    Self::Edit(s)
                }
            }
            13902 => Self::Join(r.long()?),
            18132 => Self::RequestJoin(r.long()?, text(&mut r)?),
            15174 => Self::Respond(r.long()?, r.bool()?),
            12651 => Self::Invite(r.long()?),
            10556 => Self::Accept(r.long()?),
            14543 => Self::Decline(r.long()?),
            13765 => Self::Role(r.vint()?, r.long()?),
            17096 => Self::Leave,
            11023 => Self::Chat(text(&mut r)?),
            12857 => Self::Notice(text(&mut r)?),
            10860 => Self::Delete(r.long()?),
            13568 => {
                let count = r.signed_vint()?;
                ensure!((-1..=100).contains(&count), "invalid seen entry count");
                Self::Seen((0..count.max(0)).map(|_| r.long()).collect::<Result<_>>()?)
            }
            10520 => Self::Report(r.long()?, r.long()?, r.vint()?),
            12392 => {
                let query = text(&mut r)?;
                // 0x5f2da0 checks end-of-stream. The final LogicLong is optional.
                // Advanced filter meanings are still provisional.
                let _filters = [r.int()?, r.int()?, r.int()?];
                if !r.is_empty() {
                    r.long()?;
                }
                Self::Search(query)
            }
            14690 => {
                let count = r.signed_vint()?;
                ensure!((-1..=50000).contains(&count), "invalid friend count");
                let friends = (0..count.max(0))
                    .map(|_| r.long())
                    .collect::<Result<Vec<_>>>()?;
                Self::DefaultSearch(friends, text(&mut r)?)
            }
            14821 => {
                r.long()?;
                r.long()?;
                Self::Refresh
            }
            11415 => {
                r.long()?;
                Self::Refresh
            }
            14275 => {
                r.long()?;
                r.long()?;
                Self::Board
            }
            12886 => {
                r.vint()?;
                r.vint()?;
                r.long()?;
                r.long()?;
                r.long()?;
                Self::Donate
            }
            12688 => {
                r.long()?;
                r.long()?;
                Self::TradingStats
            }
            _ => return Ok(None),
        };
        r.finish().context("trailing neighborhood request fields")?;
        Ok(Some(result))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::neighborhood::{MEMBER, Member};
    use crate::protocol::{
        Message,
        messages::{AiHomeData, EndClientTurn, OwnHomeData},
    };
    use std::collections::{BTreeMap, BTreeSet};

    #[test]
    fn neighborhood_avatar_follows_the_roadside_stands() {
        let baseline = OwnHomeData::default();
        let mut home = baseline.clone();
        let avatar = AvatarNeighborhood {
            id: 42,
            name: "Farm Club".into(),
            role: 2,
            badge: [1, 2, 3],
        };
        home.neighborhood = Some(avatar.clone());
        let bytes = home.to_bytes();
        let original = baseline.to_bytes();
        assert_eq!(&bytes[..369], &original[..369]);
        let mut expected = Writer::new();
        expected
            .bool(true)
            .long(42)
            .string("Farm Club")
            .vint(2)
            .vint(1)
            .vint(2)
            .vint(3);
        let expected = expected.into_bytes();
        assert_eq!(&bytes[369..369 + expected.len()], &expected);
        assert_eq!(&bytes[369 + expected.len()..], &original[370..]);
        assert_eq!(OwnHomeData::from_bytes(&bytes).unwrap(), home);
        assert_eq!(
            AiHomeData::from_bytes(&AiHomeData { home: home.clone() }.to_bytes())
                .unwrap()
                .home,
            home
        );
    }

    #[test]
    fn stream_and_membership_commands_match_wire_layouts() {
        let e = Entry {
            id: 1,
            author: 42,
            name: String::new(),
            role: 0,
            kind: StreamKind::Chat("hi".into()),
            seen: BTreeSet::new(),
        };
        let mut expected = Writer::new();
        expected
            .vint(1)
            .vint(2)
            .vint(0)
            .vint(0)
            .u8(1)
            .long(1)
            .long(42)
            .string("")
            .vint(0)
            .vint(0)
            .vint(0)
            .string("hi");
        assert_eq!(stream(&[&e], 1).body, expected.into_bytes());
        let cmd = membership_command(1, true, 7);
        let mut expected = Writer::new();
        expected.vint(134).long(1).string("").bool(false);
        for _ in 0..5 {
            expected.vint(0);
        }
        expected.bool(false).vint(7).vint(0);
        assert_eq!(cmd.body, expected.into_bytes());
        let mut turn = Writer::new();
        turn.vint(0)
            .vint(0)
            .vint(2)
            .raw(&cmd.body)
            .raw(&membership_command(1, false, 8).body);
        let turn = EndClientTurn::parse(&turn.into_bytes()).unwrap();
        assert_eq!(turn.decoded.len(), 2);
        assert_eq!(turn.decoded[0].command_type(), 134);
        assert_eq!(turn.decoded[1].command_type(), 135);
        assert!(turn.raw_remainder.is_empty());
    }
    #[test]
    fn settings_and_search_decode_complete_wire_messages() {
        let mut w = Writer::new();
        w.vint(1)
            .vint(2)
            .vint(3)
            .vint(1)
            .vint(12)
            .bool(false)
            .string("Motto")
            .string("Description")
            .string("EN")
            .int(0)
            .int(42);
        let Some(Request::Edit(s)) = Request::decode(11362, &w.into_bytes()).unwrap() else {
            panic!("expected settings")
        };
        assert_eq!(s.motto, "Motto");
        assert_eq!(s.language, "EN");
        assert_eq!(s.min_level, 12);
        for target in [None, Some(42)] {
            let mut w = Writer::new();
            w.string("Club").int(0).int(0).int(0);
            if let Some(target) = target {
                w.long(target);
            }
            assert!(matches!(
                Request::decode(12392, &w.into_bytes()).unwrap(),
                Some(Request::Search(_))
            ));
        }
        let group = Neighborhood {
            id: 42,
            settings: Settings {
                name: "Club".into(),
                motto: "".into(),
                description: "".into(),
                badge: [1, 2, 3],
                kind: 0,
                min_level: 10,
                flag: false,
                language: "EN".into(),
            },
            members: BTreeMap::from([(
                1,
                Member {
                    name: "Farmer".into(),
                    role: MEMBER,
                    level: 10,
                    joined_at: 0,
                },
            )]),
            stream: vec![],
            requests: BTreeMap::new(),
        };
        assert_eq!(search(&[], false).body, vec![0; 5]);
        assert_eq!(search(&[], true).body, vec![0]);
        let full = update(&group);
        let reply = join(Some(&group), 7, 0);
        assert_eq!(&reply.body[1..reply.body.len() - 2], &full.body);
    }
}
