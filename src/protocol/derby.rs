//! Derby requests, board, rankings and server commands.
use super::stream::{Reader, Writer};
use crate::{game::{derby::{Participant, Race, Task}, neighborhood::Neighborhood}, net::session::Outgoing};
use anyhow::Result;

pub(crate) enum Request {
    Board(u64, u64),
    Log(u64, u64),
    Standings(u64),
    Leaders,
    Take { slot: usize, resend: bool, group: u64, player: u64 },
    Trash { slot: usize, group: u64, player: u64, admin: bool },
    Speed { slot: usize, price: u32, group: u64, player: u64 },
    Buy,
    OptOut(u64),
}

impl Request {
    pub(crate) fn with_identity(mut self, presented: u64, stored: u64) -> Self {
        match &mut self {
            Self::Board(player, _) | Self::Log(player, _) | Self::Take { player, .. }
            | Self::Trash { player, .. } | Self::Speed { player, .. } | Self::OptOut(player)
                if *player == presented => *player = stored,
            _ => {}
        }
        self
    }

    pub(crate) fn decode(kind: u16, body: &[u8]) -> Result<Option<Self>> {
        let mut r = Reader::new(body);
        let request = match kind {
            13038 => Self::Board(r.long()?, r.long()?),
            14821 => Self::Log(r.long()?, r.long()?),
            19445 => Self::Standings(if r.bool()? { r.long()? } else { 0 }),
            15840 => {
                if r.bool()? { r.long()?; }
                Self::Leaders
            }
            10141 => Self::Take {
                slot: r.vint()? as usize, resend: r.bool()?, group: r.long()?, player: r.long()?,
            },
            12771 => {
                let slot = r.vint()? as usize;
                r.vint()?;
                let group = r.long()?;
                let player = r.long()?;
                r.bool()?;
                Self::Trash { slot, group, player, admin: false }
            }
            18167 => Self::Trash { group: r.long()?, player: r.long()?, slot: r.vint()? as usize, admin: true },
            12328 => Self::Speed { slot: r.vint()? as usize, price: r.vint()?, group: r.long()?, player: r.long()? },
            11316 => Self::Buy,
            10166 => {
                r.bool()?;
                Self::OptOut(r.long()?)
            }
            _ => return Ok(None),
        };
        r.finish()?;
        Ok(Some(request))
    }
}

fn out(msg_type: u16, body: impl FnOnce(&mut Writer)) -> Outgoing {
    let mut w = Writer::new();
    body(&mut w);
    Outgoing { msg_type, body: w.into_bytes(), corrupt: false }
}

fn command(kind: u32, id: u32, body: impl FnOnce(&mut Writer)) -> Outgoing {
    out(28430, |w| {
        w.vint(kind);
        body(w);
        w.vint(id).vint(0);
    })
}

pub(crate) fn seconds(until: u64, now: u64) -> u32 {
    until.saturating_sub(now).min(i32::MAX as u64) as u32
}

fn task(w: &mut Writer, slot: usize, task: &Task, ends: u64, now: u64) {
    // The client packs the previous row's final bool (false) and
    // this row's presence bool into one byte.
    w.u8(u8::from(task.taker.is_some()) << u32::from(slot > 0));
    if let Some(id) = task.taker { w.long(id); }
    w.vint(task.id).vint(slot as u32).vint(0).vint(task.status).vint(1).vint(task.quantity)
        .vint(task.points).vint(task.limit_minutes(ends, now))
        .vint(if matches!(task.status, 6 | 8) { seconds(task.until, now) } else { 0 })
        .vint(0).u8(0).signed_vint(-1).signed_vint(-1).vint(0);
}

pub(crate) struct Board<'a> {
    pub race: Option<&'a Race>,
    pub previous: Option<&'a Race>,
    pub member: Option<&'a Participant>,
    pub total: u32,
    pub can_participate: bool,
    pub opted_in: bool,
    pub now: u64,
    pub next: u64,
}

pub(crate) fn board(board: Board<'_>) -> Outgoing {
    out(29637, |w| {
        let member = board.member;
        let total = member.map_or(0, |p| board.total + u32::from(p.bought));
        let available = member.map_or(0, |p| total.saturating_sub(p.used));
        w.vint(total).vint(available)
            .vint(if board.race.is_none() { seconds(board.next, board.now) } else { 0 })
            .vint(board.race.map_or(0, |race| seconds(race.ends, board.now)))
            .vint(u32::from(member.is_some_and(|p| !p.bought)));
        let current = board.race.map(|race| race.id);
        let previous = board.previous.map(|race| race.id);
        // Presence for the previous ID shares the byte with the three flags.
        let flags = (u8::from(member.is_some()) << 0)
            | (u8::from(board.opted_in) << 1) | (u8::from(board.can_participate) << 2)
            | (u8::from(previous.is_some()) << 3);
        if let Some(id) = current {
            w.bool(true).long(id).u8(flags);
        } else {
            w.u8(flags << 1);
        }
        if let Some(id) = previous {
            w.long(id);
        }
        let tasks = board.race.map_or(&[] as &[Task], |race| race.tasks.as_slice());
        let ends = board.race.map_or(0, |race| race.ends);
        w.vint(tasks.len() as u32);
        for (index, row) in tasks.iter().enumerate() {
            task(w, index, row, ends, board.now);
        }
        // The last row's final bool has no following row to share a byte with.
        if !tasks.is_empty() { w.bool(false); }
        w.vint(0).vint(member.map_or(0, |member| member.points)).vint(0).vint(0).vint(0).bool(false).vint(0);
    })
}

pub(crate) fn start(race: &Race, id: u32) -> Outgoing {
    command(167, id, |w| {
        w.vint(0).vint(0).bool(true).long(race.id).vint(race.league).vint(race.players.len() as u32);
    })
}

pub(crate) fn finish(race: &Race, next_league: u32, id: u32) -> Outgoing {
    command(168, id, |w| {
        w.vint(race.rank).vint(race.league).vint(race.players.len() as u32).vint(next_league)
            .bool(true).long(race.id).bool(false);
    })
}

pub(crate) fn score(race: &Race, player: u64, id: u32) -> Outgoing {
    command(174, id, |w| {
        w.vint(race.players.get(&player).map_or(0, |p| p.points)).vint(race.points())
            .vint(0).vint(0).bool(true).long(race.id);
    })
}

pub(crate) fn taken(group: u64, player: u64, slot: usize, task: Option<&Task>, minutes: u32, result: u32, cmd: u32) -> Outgoing {
    command(170, cmd, |w| {
        w.long(group).long(player).vint(slot as u32).vint(task.map_or(0, |t| t.id));
        if let Some(task) = task {
            w.vint(1).vint(task.quantity).vint(minutes).vint(task.points);
        } else {
            w.vint(0).vint(0).vint(0);
        }
        w.vint(result).u8(0).signed_vint(-1).signed_vint(-1);
    })
}

pub(crate) fn trashed(group: u64, player: u64, slot: usize, result: u32, expired: bool, cmd: u32) -> Outgoing {
    command(171, cmd, |w| {
        w.long(group).long(player).vint(slot as u32).vint(result).bool(expired).vint(0).bool(expired);
    })
}

pub(crate) fn bought(code: u32, price: u32) -> Outgoing {
    out(27466, |w| { w.vint(code).vint(price); })
}

pub(crate) fn sped(group: u64, player: u64, slot: usize, price: u32, code: u32) -> Outgoing {
    out(29506, |w| { w.long(group).long(player).vint(slot as u32).vint(price).vint(code); })
}

pub(crate) fn help(group: u64, player: u64, id: u32) -> Outgoing {
    command(179, id, |w| { w.long(group).long(player).vint(1); })
}

pub(crate) fn opt(group: u64, member: u64, actor: u64, cmd: u32) -> [Outgoing; 2] {
    [
        command(211, cmd, |w| { w.long(group).long(actor).bool(false); }),
        out(24285, |w| { w.bool(false).long(member).long(actor); }),
    ]
}

pub(crate) fn standings(race: Option<&Race>, rows: &[(&Neighborhood, &Race)], now: u64) -> Outgoing {
    out(25491, |w| {
        w.vint(race.map_or(0, |race| seconds(race.ends, now)))
            .vint(race.map_or(0, |race| race.league)).vint(rows.len() as u32).vint(rows.len() as u32);
        for (index, &(group, race)) in rows.iter().enumerate() {
            standing_row(w, index, group, race);
        }
    })
}

fn standing_row(w: &mut Writer, index: usize, group: &Neighborhood, race: &Race) {
    for badge in group.settings.badge { w.vint(badge); }
    w.long(race.id).long(0).long(group.id).string(&group.settings.name)
        .vint(index as u32 + 1).vint(race.points());
    for _ in 0..25 { w.vint(0); }
    w.bool(false);
}

pub(crate) fn standing_update(participants: usize, index: usize, group: &Neighborhood, race: &Race) -> Outgoing {
    out(27996, |w| {
        w.vint(race.league).vint(participants as u32).vint(1);
        standing_row(w, index, group, race);
    })
}

pub(crate) fn leaders(rows: &[(&Neighborhood, u32)]) -> Outgoing {
    out(28708, |w| {
        w.vint(rows.len() as u32);
        for (index, &(group, rating)) in rows.iter().enumerate() {
            w.vint(index as u32 + 1).vint(rating).signed_vint(-1)
                .long(group.id).string(&group.settings.name);
            for badge in group.settings.badge { w.vint(badge); }
            w.vint(0);
        }
    })
}

pub(crate) fn log(group: &Neighborhood, race: Option<&Race>, total: u32) -> Outgoing {
    out(23594, |w| {
        let rows: Vec<_> = race.into_iter().flat_map(|race| &race.players)
            .filter_map(|(&id, data)| Some((id, group.members.get(&id)?, data))).collect();
        w.vint(rows.len() as u32);
        for (id, member, data) in rows {
            w.long(id).string(&member.name).vint(member.level)
                .vint(data.done).vint(data.points).vint(total + u32::from(data.bought));
        }
        w.vint(0).vint(race.map_or(0, |race| race.league)).vint(race.map_or(0, |race| race.trashed));
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_rows_share_a_byte_between_neighbouring_bools() {
        let row = |taker| Task {
            id: 1, kind: 9, item: None, quantity: 2, progress: 0, points: 3,
            minutes: 0, cooldown: 30, admin_cooldown: 30, speedup: 5,
            taker, until: 0, status: 1, completed: false,
        };
        let bytes = |slot, taker| {
            let mut w = Writer::new();
            task(&mut w, slot, &row(taker), 600, 0);
            w.into_bytes()
        };
        let fields = |slot| [1, slot, 0, 1, 1, 2, 3, 10, 0, 0, 0, 0x7f, 0x7f, 0];
        assert_eq!(bytes(0, None), [&[0][..], &fields(0)].concat());
        assert_eq!(bytes(0, Some(7)), [&[1, 0, 0, 0, 0, 0, 0, 0, 7][..], &fields(0)].concat());
        // Bit 0 now belongs to the previous row's last bool.
        assert_eq!(bytes(1, None), [&[0][..], &fields(1)].concat());
        assert_eq!(bytes(1, Some(7)), [&[2, 0, 0, 0, 0, 0, 0, 0, 7][..], &fields(1)].concat());
    }
}
