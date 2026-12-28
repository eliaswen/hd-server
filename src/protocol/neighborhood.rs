//! Wire encoders and request decoders for the neighborhood protocol.
use super::stream::{Reader, Writer};
use crate::game::neighborhood::{Entry, Inbox, InboxKind, LEADER, MEMBER, Neighborhood, Settings, StreamKind};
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
#[derive(Clone, Copy, Debug)]
pub(crate) struct DonationRequest {
    pub item: u32,
    pub qty: u32,
    pub group: u64,
    pub donor: u64,
    pub requester: u64,
}

fn request_entry(w: &mut Writer, entry: &crate::game::request_board::Entry) {
    w.long(entry.requester).vint(entry.item).vint(entry.donated).vint(entry.requested)
        .vint(entry.id).vint(0).bool(false);
}

pub(crate) fn donation_board<'a>(entries: impl Iterator<Item = &'a crate::game::request_board::Entry>) -> Outgoing {
    let entries: Vec<_> = entries.collect();
    let mut w = Writer::new();
    w.vint(entries.len() as u32);
    for entry in entries {
        request_entry(&mut w, entry);
    }
    outgoing(29318, w)
}

pub(crate) fn donation_command(kind: u32, request: DonationRequest, entry: &crate::game::request_board::Entry, cmd_id: u32) -> Outgoing {
    let mut w = Writer::new();
    w.vint(kind).long(request.group);
    if kind == 197 {
        w.long(request.donor).long(request.requester);
    } else {
        w.long(request.requester).long(request.donor);
    }
    w.vint(request.qty).bool(true);
    request_entry(&mut w, entry);
    if kind == 198 {
        w.vint(0);
    }
    w.vint(cmd_id).vint(0);
    outgoing(28430, w)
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

fn header(w: &mut Writer, n: &Neighborhood, league: i32) {
    let s = &n.settings;
    w.vint(s.kind)
        .vint(n.members.len() as u32)
        .vint(s.min_level)
        .bool(s.flag)
        .string(&s.name)
        .long(n.id);
    badge(w, s.badge);
    w.string(&s.motto)
        .signed_vint(crate::replay::neighborhood_language(&s.language))
        .long(s.tags)
        .bool(false);
    zeroes(w, 3 + 18);
    w.signed_vint(league);
    zeroes(w, 2);
    w.bool(false)
        .vint(0)
        .bool(false)
        .vint(0)
        .bytes(&[])
        .vint(0)
        .vint(0)
        .u8(0);
}
fn full(w: &mut Writer, n: &Neighborhood, derby: &crate::game::derby::State) {
    w.string(&n.settings.description);
    let status = derby.groups.get(&n.id);
    header(w, n, status.map_or(-1, |group| group.league as i32));
    w.vint(n.members.len() as u32);
    for (&id, member) in &n.members {
        w.long(id).string(&member.name);
        w.vint(member.role).vint(member.level);
        zeroes(w, 3);
        let racing = status.and_then(|group| group.active.as_ref())
            .is_some_and(|race| race.players.contains_key(&id) && member.joined_at / 1000 <= race.id);
        let opted_in = member.level >= 18 && !derby.opted_out.contains(&id);
        w.u8((u8::from(racing) << 2) | (u8::from(opted_in) << 3)).vint(0);
    }
    w.vint(0);
}
pub(crate) fn update(n: &Neighborhood, derby: &crate::game::derby::State) -> Outgoing {
    let mut w = Writer::new();
    full(&mut w, n, derby);
    outgoing(26968, w)
}
pub(crate) fn join(n: Option<&Neighborhood>, derby: &crate::game::derby::State, reason: u32, detail: u32) -> Outgoing {
    let mut w = Writer::new();
    w.bool(n.is_some());
    if let Some(n) = n {
        full(&mut w, n, derby);
    }
    w.vint(reason).vint(detail);
    outgoing(28057, w)
}
pub(crate) fn join_failed(reason: u32, detail: u32) -> Outgoing {
    let mut w = Writer::new();
    w.vint(detail).vint(reason);
    outgoing(20162, w)
}
pub(crate) fn search(groups: &[&Neighborhood], derby: &crate::game::derby::State, default: bool) -> Outgoing {
    let mut w = Writer::new();
    w.vint(groups.len() as u32);
    for n in groups {
        header(&mut w, n, derby.groups.get(&n.id).map_or(-1, |group| group.league as i32));
    }
    if !default {
        w.string("");
    }
    outgoing(if default { 21895 } else { 23933 }, w)
}
fn entry(w: &mut Writer, e: &Entry, viewer: u64, now: u64) {
    let subtype = match e.kind {
        StreamKind::Chat(_) => 2,
        StreamKind::Request(_) => 3,
        StreamKind::Event { .. } => 4,
        StreamKind::Notice(_) => 8,
    };
    let age = if e.created_at == 0 { 0 } else { now.saturating_sub(e.created_at) / 1000 };
    w.vint(subtype)
        .vint(0)
        .vint(age.min(i32::MAX as u64) as u32)
        .u8(u8::from(e.author != viewer && !e.seen.contains(&viewer)))
        .long(e.id)
        .long(e.author)
        .string(&e.name)
        .vint(e.level)
        .vint(e.role)
        .vint(0);
    match &e.kind {
        StreamKind::Chat(text) => {
            w.string(text);
        }
        StreamKind::Request(text) => {
            w.string(text).string("").vint(1);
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
pub(crate) fn stream(entries: &[&Entry], viewer: u64, notices: bool) -> Outgoing {
    let now = crate::replay::now_ms();
    let mut w = Writer::new();
    w.vint(entries.len() as u32);
    for e in entries {
        entry(&mut w, e, viewer, now);
    }
    outgoing(if notices { 27171 } else { 27554 }, w)
}
pub(crate) fn post_result(e: Option<&Entry>, viewer: u64) -> Outgoing {
    let mut w = Writer::new();
    w.vint(if e.is_some() { 0 } else { 1 }).bool(e.is_some());
    if let Some(e) = e {
        entry(&mut w, e, viewer, crate::replay::now_ms());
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
        // Two packed bools: not seen yet, and shown in the list.
        .u8(2);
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
pub(crate) fn join_command(n: &AvatarNeighborhood, created: bool, command_id: u32) -> Outgoing {
    let mut w = Writer::new();
    w.vint(134).long(n.id).string(&n.name).bool(created);
    badge(&mut w, n.badge);
    zeroes(&mut w, 2);
    w.bool(false).vint(command_id).vint(0);
    outgoing(28430, w)
}

pub(crate) fn leave_command(id: u64, command_id: u32) -> Outgoing {
    let mut w = Writer::new();
    w.vint(135).long(id).vint(command_id).vint(0);
    outgoing(28430, w)
}

pub(crate) fn badge_command(n: &AvatarNeighborhood, command_id: u32) -> Outgoing {
    let mut w = Writer::new();
    w.vint(136).long(n.id);
    badge(&mut w, n.badge);
    w.vint(command_id).vint(0);
    outgoing(28430, w)
}

pub(crate) fn role_command(n: &AvatarNeighborhood, command_id: u32) -> Outgoing {
    let mut w = Writer::new();
    w.vint(137).long(n.id).vint(n.role).vint(command_id).vint(0);
    outgoing(28430, w)
}

/// Track the avatar fields the client has applied to its current world.
pub(crate) fn apply_avatar_echo(avatar: &mut Option<AvatarNeighborhood>, raw: &[u8]) -> Result<()> {
    let mut r = Reader::new(raw);
    let kind = r.vint()?;
    let id = r.long()?;
    match kind {
        134 => {
            let name = text(&mut r)?;
            let role = if r.bool()? { LEADER } else { MEMBER };
            let badge = read_badge(&mut r)?;
            *avatar = Some(AvatarNeighborhood { id, name, role, badge });
        }
        135..=137 => {
            if let Some(n) = avatar.as_mut().filter(|n| n.id == id) {
                match kind {
                    135 => *avatar = None,
                    136 => n.badge = read_badge(&mut r)?,
                    137 => n.role = r.vint()?,
                    _ => unreachable!(),
                }
            }
        }
        _ => {}
    }
    Ok(())
}

#[derive(Debug)]
pub(crate) struct SearchFilters {
    pub kind: i32,
    pub league: i32,
    pub language: i32,
    pub tags: u64,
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
    Search(String, SearchFilters),
    DefaultSearch(Vec<u64>, String),
    Chat(String),
    Notice(String),
    Delete(u64),
    Seen(Vec<u64>),
    Report(u64, u64, u32),
    Refresh(u64),
    Board,
    Donate(DonationRequest),
    TradingStats,
}
impl Request {
    pub fn decode(kind: u16, body: &[u8]) -> Result<Option<Self>> {
        let mut r = Reader::new(body);
        let result = match kind {
            12793 | 11362 => {
                let badge = read_badge(&mut r)?;
                let (name, motto, description, kind_value, min_level, flag, language) =
                    if kind == 12793 {
                        let name = text(&mut r)?;
                        let motto = text(&mut r)?;
                        let description = text(&mut r)?;
                        let kind_value = r.vint()?;
                        let min_level = r.vint()?;
                        let flag = r.bool()?;
                        let language = text(&mut r)?;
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
                    tags: r.long()?,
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
                let kind = r.int()? as i32;
                let league = r.int()? as i32;
                let language = r.int()? as i32;
                let tags = if r.is_empty() { 0 } else { r.long()? };
                Self::Search(query, SearchFilters { kind, league, language, tags })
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
                Self::Refresh(r.long()?)
            }
            11415 => {
                Self::Refresh(r.long()?)
            }
            14275 => {
                r.long()?;
                r.long()?;
                Self::Board
            }
            12886 => Self::Donate(DonationRequest {
                item: r.vint()?, qty: r.vint()?, group: r.long()?, donor: r.long()?, requester: r.long()?,
            }),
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

    #[test]
    fn inbox_entries_are_unseen_and_shown() {
        let entry = Inbox {
            id: 3, neighborhood: 1, name: "Owls".into(), badge: [0; 3],
            actor: 1, actor_name: "Ann".into(), kind: InboxKind::Invitation,
        };
        let body = inbox_added(&entry).body;
        // Subtype, two IDs, the actor's name and two zero VInts come first.
        assert_eq!(body[1 + 8 + 8 + 4 + 3 + 2], 0b10);
    }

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
            level: 12,
            created_at: 0,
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
            .vint(12)
            .vint(0)
            .vint(0)
            .string("hi");
        assert_eq!(stream(&[&e], 1, false).body, expected.into_bytes());
        let avatar = AvatarNeighborhood {
            id: 1, name: "Farm Club".into(), role: LEADER, badge: [1, 2, 3],
        };
        let cmd = join_command(&avatar, true, 7);
        let mut expected = Writer::new();
        expected.vint(134).long(1).string("Farm Club").bool(true)
            .vint(1).vint(2).vint(3).vint(0).vint(0);
        expected.bool(false).vint(7).vint(0);
        assert_eq!(cmd.body, expected.into_bytes());
        let mut turn = Writer::new();
        turn.vint(0)
            .vint(0)
            .vint(4)
            .raw(&cmd.body)
            .raw(&badge_command(&avatar, 8).body)
            .raw(&role_command(&avatar, 9).body)
            .raw(&leave_command(1, 10).body);
        let turn = EndClientTurn::parse(&turn.into_bytes()).unwrap();
        assert_eq!(turn.decoded.iter().map(|c| c.command_type()).collect::<Vec<_>>(), [134, 136, 137, 135]);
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
        assert_eq!(s.tags, 42);
        for target in [None, Some(42)] {
            let mut w = Writer::new();
            w.string("Club").int(0).int(0).int(0);
            if let Some(target) = target {
                w.long(target);
            }
            assert!(matches!(
                Request::decode(12392, &w.into_bytes()).unwrap(),
                Some(Request::Search(..))
            ));
        }
        let group = Neighborhood {
            id: 42,
            settings: Settings {
                name: "Club".into(),
                motto: "Description".into(),
                description: "Extra info".into(),
                badge: [1, 2, 3],
                kind: 0,
                min_level: 10,
                flag: false,
                language: "EN".into(),
                tags: 0x208,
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
        assert_eq!(search(&[], &Default::default(), false).body, vec![0; 5]);
        assert_eq!(search(&[], &Default::default(), true).body, vec![0]);
        let full = update(&group, &Default::default());
        let mut header_bytes = Writer::new();
        header(&mut header_bytes, &group, -1);
        let header_bytes = header_bytes.into_bytes();
        let mut header_reader = Reader::new(&header_bytes);
        for expected in [0, 1, 10] {
            assert_eq!(header_reader.vint().unwrap(), expected);
        }
        assert!(!header_reader.bool().unwrap());
        assert_eq!(text(&mut header_reader).unwrap(), "Club");
        assert_eq!(header_reader.long().unwrap(), 42);
        assert_eq!(read_badge(&mut header_reader).unwrap(), [1, 2, 3]);
        assert_eq!(text(&mut header_reader).unwrap(), "Description");
        assert_eq!(header_reader.signed_vint().unwrap(), 0);
        assert_eq!(header_reader.long().unwrap(), 0x208);

        let mut full_reader = Reader::new(&full.body);
        assert_eq!(text(&mut full_reader).unwrap(), "Extra info");
        assert_eq!(full_reader.raw(header_bytes.len()).unwrap(), header_bytes);
        assert_eq!(full_reader.vint().unwrap(), 1);
        assert_eq!(full_reader.long().unwrap(), 1);
        assert_eq!(text(&mut full_reader).unwrap(), "Farmer");
        assert_eq!(full_reader.vint().unwrap(), MEMBER);
        assert_eq!(full_reader.vint().unwrap(), 10);
        let reply = join(Some(&group), &Default::default(), 7, 0);
        assert_eq!(&reply.body[1..reply.body.len() - 2], &full.body);
    }
}
