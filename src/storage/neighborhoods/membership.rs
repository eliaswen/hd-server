//! Changes to neighborhood members, stream entries and inboxes.
use crate::{
    game::neighborhood::*,
    net::session::Outgoing,
    protocol::neighborhood::{self as wire, AvatarNeighborhood},
    storage::Backend,
};
use anyhow::{Context, Result, ensure};

const RECENT_ENTRIES: usize = 100;

const MAX_INBOX: usize = 100;

pub(super) fn account_member(backend: &dyn Backend, id: u64, role: u32, now: u64) -> Result<Member> {
    ensure!(backend.account(id)?.is_some(), "unknown neighborhood account");
    let (name, level) = backend.player_identity(id)?;
    Ok(Member {
        name: name.filter(|name| !name.is_empty()).unwrap_or_else(|| "Farmer".into()),
        role,
        level,
        joined_at: now,
    })
}

pub(in crate::storage) fn avatar(state: &Neighborhoods, player: u64) -> Option<AvatarNeighborhood> {
    let n = state.membership(player)?;
    Some(AvatarNeighborhood {
        id: n.id,
        name: n.settings.name.clone(),
        role: n.members[&player].role,
        badge: n.settings.badge,
    })
}

pub(super) fn group_for(state: &Neighborhoods, player: u64) -> Result<u64> {
    state
        .membership_id(player)
        .context("player is not a neighborhood member")
}

pub(super) fn visible_history(n: &Neighborhood, player: u64) -> impl Iterator<Item = Outgoing> {
    let (notices, chat): (Vec<_>, Vec<_>) = n.stream.iter()
        .filter(|e| n.visible(player, e))
        .partition(|e| matches!(e.kind, StreamKind::Notice(_)));
    [(chat, false), (notices, true)].into_iter()
        .filter(|(rows, _)| !rows.is_empty())
        .map(move |(rows, notices)| wire::stream(&rows, player, notices))
}

pub(super) fn command_id(id: u64) -> u32 {
    (id % i32::MAX as u64) as u32
}

pub(super) type Deliveries = Vec<(u64, Outgoing)>;

pub(super) fn notify_group(out: &mut Deliveries, n: &Neighborhood, derby: &crate::game::derby::State) {
    for &id in n.members.keys() {
        out.push((id, wire::update(n, derby)));
    }
}

pub(super) fn notify_entry(out: &mut Deliveries, n: &Neighborhood, e: &Entry) {
    for &id in n.members.keys().filter(|&&id| n.visible(id, e)) {
        out.push((id, wire::stream(&[e], id, matches!(e.kind, StreamKind::Notice(_)))));
    }
}

pub(super) fn append_entry(
    state: &mut Neighborhoods,
    group: u64,
    player: u64,
    actor: &Member,
    kind: StreamKind,
) -> Result<Entry> {
    let id = state.allocate()?;
    let e = Entry {
        id,
        author: player,
        name: actor.name.clone(),
        role: actor.role,
        level: actor.level,
        created_at: crate::replay::now_ms(),
        kind,
        seen: [player].into_iter().collect(),
    };
    let n = state
        .groups
        .get_mut(&group)
        .context("neighborhood missing")?;
    n.stream.push(e.clone());
    // Retain pending requests and public notices independently of recent chat.
    while n
        .stream
        .iter()
        .filter(|e| matches!(e.kind, StreamKind::Chat(_) | StreamKind::Event { .. }))
        .count()
        > RECENT_ENTRIES
    {
        if let Some(index) = n
            .stream
            .iter()
            .position(|e| matches!(e.kind, StreamKind::Chat(_) | StreamKind::Event { .. }))
        {
            n.stream.remove(index);
        }
    }
    Ok(e)
}

pub(super) fn event(
    state: &mut Neighborhoods,
    group: u64,
    player: u64,
    actor: &Member,
    kind: u32,
    other_id: u64,
    other_name: String,
) -> Result<Entry> {
    append_entry(
        state,
        group,
        player,
        actor,
        StreamKind::Event {
            kind,
            other_id,
            other_name,
        },
    )
}

pub(super) fn inbox_entry(
    state: &mut Neighborhoods,
    group: u64,
    actor_id: u64,
    actor: &Member,
    kind: InboxKind,
    target: u64,
    out: &mut Deliveries,
) -> Result<()> {
    let id = state.allocate()?;
    let n = state.groups.get(&group).context("neighborhood missing")?;
    let entry = Inbox {
        id,
        neighborhood: group,
        name: n.settings.name.clone(),
        badge: n.settings.badge,
        actor: actor_id,
        actor_name: actor.name.clone(),
        kind,
    };
    let entries = state.inbox.entry(target).or_default();
    if entries.len() >= MAX_INBOX {
        entries.remove(0);
    }
    entries.push(entry.clone());
    out.push((target, wire::inbox_added(&entry)));
    Ok(())
}

pub(super) fn join_error(
    state: &Neighborhoods,
    player: u64,
    group: u64,
    level: u32,
    now: u64,
    required_kind: Option<u32>,
) -> Option<(u32, u32)> {
    let Some(n) = state.groups.get(&group) else {
        return Some((2, 0));
    };
    if state.membership(player).is_some() {
        return Some((3, 0));
    }
    if n.members.len() >= MAX_MEMBERS {
        return Some((1, 0));
    }
    if required_kind.is_some_and(|k| n.settings.kind != k) {
        return Some((2, 0));
    }
    if level < 10 || level < n.settings.min_level {
        return Some((4, 0));
    }
    let until = state.next_join_at.get(&player).copied().unwrap_or(0);
    if until > now {
        return Some((6, ((until - now + 999) / 1000).min(u32::MAX as u64) as u32));
    }
    None
}

pub(super) fn add_member(
    state: &mut Neighborhoods,
    group: u64,
    player: u64,
    actor: Member,
    accepted: Option<(u64, Member)>,
    created: bool,
    out: &mut Deliveries,
) -> Result<()> {
    for other in state.groups.values_mut() {
        if let Some(id) = other.requests.remove(&player) {
            other.stream.retain(|e| e.id != id);
        }
    }
    if let Some(inbox) = state.inbox.get_mut(&player) {
        inbox.retain(|e| e.kind != InboxKind::Invitation);
    }
    state
        .groups
        .get_mut(&group)
        .context("neighborhood missing")?
        .members
        .insert(player, actor.clone());
    let e = if let Some((id, other)) = accepted {
        event(state, group, player, &actor, 2, id, other.name)?
    } else {
        event(state, group, player, &actor, 3, 0, String::new())?
    };
    let membership = avatar(state, player).context("new member has no avatar")?;
    out.push((player, wire::join_command(&membership, created, command_id(e.id))));
    let initial_role = if created { LEADER } else { MEMBER };
    if membership.role != initial_role {
        out.push((player, wire::role_command(&membership, command_id(state.allocate()?))));
    }
    let n = &state.groups[&group];
    notify_group(out, n, &state.player_social.derby);
    // Joining sessions receive the recent history as well as future messages.
    out.extend(visible_history(n, player).map(|message| (player, message)));
    for &id in n.members.keys().filter(|&&id| id != player) {
        out.push((id, wire::stream(&[&e], id, false)));
    }
    Ok(())
}

pub(super) fn rank(role: u32) -> u32 {
    match role {
        LEADER => 4,
        COLEADER => 3,
        ELDER => 2,
        _ => 1,
    }
}

pub(super) fn leave_member(
    state: &mut Neighborhoods,
    group: u64,
    target: u64,
    kicker: Option<(u64, Member)>,
    now: u64,
    out: &mut Deliveries,
) -> Result<()> {
    let target_member = state.groups[&group]
        .members
        .get(&target)
        .context("target not a member")?
        .clone();
    if let Some((actor_id, actor)) = &kicker {
        inbox_entry(state, group, *actor_id, actor, InboxKind::Kick, target, out)?;
    }
    let (kind, other_id, other_name) =
        kicker
            .map(|(id, m)| (1, id, m.name))
            .unwrap_or((4, 0, String::new()));
    let e = event(
        state,
        group,
        target,
        &target_member,
        kind,
        other_id,
        other_name,
    )?;
    let n = state.groups.get_mut(&group).unwrap();
    n.members.remove(&target);
    if let Some(board) = state.player_social.boards.get_mut(&group) {
        board.entries.remove(&target);
    }
    // Maintain one leader and never leave remaining members without a manager.
    if target_member.role == LEADER {
        if let Some((_, replacement)) = n.members.iter_mut().max_by_key(|(_, m)| rank(m.role)) {
            replacement.role = LEADER;
        }
    }
    out.push((
        target,
        wire::leave_command(group, command_id(e.id)),
    ));
    if n.members.is_empty() {
        state.groups.remove(&group);
        for entries in state.inbox.values_mut() {
            entries.retain(|i| i.neighborhood != group || i.kind != InboxKind::Invitation);
        }
    } else {
        notify_group(out, n, &state.player_social.derby);
        notify_entry(out, n, &e);
    }
    // Local policy: repeated short stays escalate through the documented delay
    // table. A stay of four hours resets the escalation.
    let old = state
        .join_delay_level
        .get(&target)
        .copied()
        .unwrap_or(1)
        .clamp(1, 8);
    let (_, stay_minutes) = crate::replay::neighborhood_join_delay(old)?;
    let level =
        if old > 1 && now.saturating_sub(target_member.joined_at) >= stay_minutes * 60 * 1000 {
            1
        } else {
            old
        };
    let (minutes, _) = crate::replay::neighborhood_join_delay(level)?;
    state.join_delay_level.insert(target, (level + 1).min(8));
    state.next_join_at.insert(target, now + minutes * 60 * 1000);
    Ok(())
}
