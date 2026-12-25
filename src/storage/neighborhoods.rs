//! Neighborhood transactions share the account-store mutex. Session delivery
//! is queued only after the backend commits the state.
use super::{Backend, Store};
use crate::{
    game::neighborhood::*,
    net::session::Outgoing,
    protocol::neighborhood::{self as wire, AvatarNeighborhood, Request},
};
use anyhow::{Context, Result, ensure};
use std::{collections::BTreeMap, sync::Arc};
use tokio::sync::mpsc;

const RECENT_ENTRIES: usize = 100;
const MAX_INBOX: usize = 100;

#[derive(Default)]
pub(super) struct Hub {
    next: u64,
    sessions: BTreeMap<u64, BTreeMap<u64, mpsc::Sender<Outgoing>>>,
    farms: BTreeMap<(u64, u64), u64>,
}
impl Hub {
    fn send(&mut self, player: u64, message: Outgoing) {
        if let Some(sessions) = self.sessions.get_mut(&player) {
            // A stalled connection is disconnected when its channel closes.
            sessions.retain(|_, sender| sender.try_send(message.clone()).is_ok());
        }
    }
    pub(super) fn send_farm_owner(&mut self, farm: u64, message: Outgoing) {
        for (&(player, token), &current) in &self.farms {
            if current == farm && player == farm
                && let Some(sessions) = self.sessions.get_mut(&player)
                && let Some(sender) = sessions.get(&token)
                && sender.try_send(message.clone()).is_err()
            {
                sessions.remove(&token);
            }
        }
    }

    pub(super) fn send_to_farm(&mut self, farm: u64, skip_owner: bool, except: u64, message: Outgoing) {
        for (&(player, token), &current) in &self.farms {
            if current == farm && player != except && (!skip_owner || player != farm)
                && let Some(sessions) = self.sessions.get_mut(&player)
                && let Some(sender) = sessions.get(&token)
                && sender.try_send(message.clone()).is_err()
            {
                sessions.remove(&token);
            }
        }
    }

    fn online(&self, player: u64) -> bool {
        self.sessions.get(&player).is_some_and(|s| !s.is_empty())
    }
    fn online_update(&mut self, group: &Neighborhood) {
        let count = group.members.keys().filter(|&&id| self.online(id)).count() as u32;
        for &id in group.members.keys() {
            self.send(id, wire::value(26973, count));
        }
    }
}
pub(crate) struct Subscription {
    store: Arc<Store>,
    player: u64,
    token: u64,
    pub receiver: mpsc::Receiver<Outgoing>,
}
impl Subscription {
    pub(crate) fn watch_farm(&self, farm: Option<u64>) {
        let mut hub = self.store.neighborhood_hub.lock().unwrap();
        let key = (self.player, self.token);
        if let Some(farm) = farm {
            hub.farms.insert(key, farm);
        } else {
            hub.farms.remove(&key);
        }
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.watch_farm(None);
        if let Err(error) = self.store.unsubscribe_neighborhood(self.player, self.token) {
            tracing::warn!(%error, "neighborhood disconnect notification failed");
        }
    }
}

fn account_member(backend: &dyn Backend, id: u64, role: u32, now: u64) -> Result<Member> {
    ensure!(backend.account(id)?.is_some(), "unknown neighborhood account");
    let (name, level) = backend.player_identity(id)?;
    Ok(Member {
        name: name.unwrap_or_else(|| "Farmer".into()),
        role,
        level,
        joined_at: now,
    })
}
pub(super) fn avatar(state: &Neighborhoods, player: u64) -> Option<AvatarNeighborhood> {
    let n = state.membership(player)?;
    Some(AvatarNeighborhood {
        id: n.id,
        name: n.settings.name.clone(),
        role: n.members[&player].role,
        badge: n.settings.badge,
    })
}
fn group_for(state: &Neighborhoods, player: u64) -> Result<u64> {
    state
        .membership_id(player)
        .context("player is not a neighborhood member")
}
fn visible_history(n: &Neighborhood, player: u64) -> Outgoing {
    let rows: Vec<_> = n.stream.iter().filter(|e| n.visible(player, e)).collect();
    wire::stream(&rows, player)
}
fn command_id(id: u64) -> u32 {
    (id % i32::MAX as u64) as u32
}
type Deliveries = Vec<(u64, Outgoing)>;
fn notify_group(out: &mut Deliveries, n: &Neighborhood) {
    for &id in n.members.keys() {
        out.push((id, wire::update(n)));
    }
}
fn notify_entry(out: &mut Deliveries, n: &Neighborhood, e: &Entry) {
    for &id in n.members.keys().filter(|&&id| n.visible(id, e)) {
        out.push((id, wire::stream(&[e], id)));
    }
}
fn append_entry(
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
fn event(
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
fn inbox_entry(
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
fn join_error(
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
fn add_member(
    state: &mut Neighborhoods,
    group: u64,
    player: u64,
    actor: Member,
    accepted: Option<(u64, Member)>,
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
    let n = &state.groups[&group];
    out.push((
        player,
        wire::membership_command(group, true, command_id(e.id)),
    ));
    notify_group(out, n);
    // Joining sessions receive the recent history as well as future messages.
    out.push((player, visible_history(n, player)));
    for &id in n.members.keys().filter(|&&id| id != player) {
        out.push((id, wire::stream(&[&e], id)));
    }
    Ok(())
}
fn rank(role: u32) -> u32 {
    match role {
        LEADER => 4,
        COLEADER => 3,
        ELDER => 2,
        _ => 1,
    }
}
fn leave_member(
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
    // Maintain one leader and never leave remaining members without a manager.
    if target_member.role == LEADER {
        if let Some((_, replacement)) = n.members.iter_mut().max_by_key(|(_, m)| rank(m.role)) {
            replacement.role = LEADER;
        }
    }
    out.push((
        target,
        wire::membership_command(group, false, command_id(e.id)),
    ));
    if n.members.is_empty() {
        state.groups.remove(&group);
        for entries in state.inbox.values_mut() {
            entries.retain(|i| i.neighborhood != group || i.kind != InboxKind::Invitation);
        }
    } else {
        notify_group(out, n);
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

impl Store {
    pub(crate) fn refresh_neighborhood_profile(&self, player: u64) -> Result<()> {
        let mut backend = self.lock()?;
        let previous = backend.load_neighborhoods()?;
        let mut state = previous.clone();
        let Some(group) = state.membership_id(player) else {
            return Ok(());
        };
        let profile = account_member(&**backend, player, MEMBER, 0)?;
        let n = state.groups.get_mut(&group).unwrap();
        let m = n.members.get_mut(&player).unwrap();
        if m.name != profile.name || m.level != profile.level {
            m.name = profile.name;
            m.level = profile.level;
            backend.save_neighborhoods(&previous, &state)?;
            let n = &state.groups[&group];
            let mut hub = self.neighborhood_hub.lock().unwrap();
            for &id in n.members.keys() {
                hub.send(id, wire::update(n));
            }
        }
        Ok(())
    }
    pub(crate) fn neighborhood_avatar(&self, id: u64) -> Result<Option<AvatarNeighborhood>> {
        Ok(avatar(&self.lock()?.load_neighborhoods()?, id))
    }
    pub(crate) fn subscribe_neighborhood(
        self: &Arc<Self>,
        player: u64,
        delivered: Option<u64>,
    ) -> Result<Subscription> {
        // Refresh stored member names and level from the authoritative account.
        self.refresh_neighborhood_profile(player)?;
        let backend = self.lock()?;
        let state = backend.load_neighborhoods()?;
        let mut hub = self.neighborhood_hub.lock().unwrap();
        hub.next += 1;
        let token = hub.next;
        let (sender, receiver) = mpsc::channel(256);
        let current = state.membership_id(player);
        if delivered != current {
            if let Some(old) = delivered {
                sender.try_send(wire::membership_command(
                    old,
                    false,
                    command_id(state.next_id),
                ))?;
            }
            if let Some(new) = current {
                sender.try_send(wire::membership_command(
                    new,
                    true,
                    command_id(state.next_id),
                ))?;
            }
        }
        if let Some(n) = state.membership(player) {
            sender.try_send(wire::update(n))?;
            sender.try_send(visible_history(n, player))?;
        }
        if let Some(entries) = state.inbox.get(&player) {
            if !entries.is_empty() {
                sender.try_send(wire::inbox(entries))?;
            }
        }
        hub.sessions
            .entry(player)
            .or_default()
            .insert(token, sender);
        if let Some(n) = state.membership(player) {
            hub.online_update(n);
        }
        Ok(Subscription {
            store: self.clone(),
            player,
            token,
            receiver,
        })
    }
    fn unsubscribe_neighborhood(&self, player: u64, token: u64) -> Result<()> {
        let backend = self.lock()?;
        let state = backend.load_neighborhoods()?;
        let mut hub = self.neighborhood_hub.lock().unwrap();
        if let Some(s) = hub.sessions.get_mut(&player) {
            s.remove(&token);
        }
        if let Some(n) = state.membership(player) {
            hub.online_update(n);
        }
        Ok(())
    }

    pub(crate) fn neighborhood_request(
        &self,
        player: u64,
        request: Request,
    ) -> Result<Vec<Outgoing>> {
        let mut backend = self.lock()?;
        let previous = backend.load_neighborhoods()?;
        let mut state = previous.clone();
        let mut direct = Vec::new();
        let mut deliveries = Vec::new();
        let mut creation = None;
        let now = crate::replay::now_ms();
        let actor = account_member(&**backend, player, MEMBER, now)?;
        let membership = state.membership_id(player);
        let accept_invite = matches!(&request, Request::Accept(_));
        let is_notice = matches!(&request, Request::Notice(_));
        match request {
            Request::Create(settings) => {
                ensure!(settings.valid(), "invalid neighborhood settings");
                ensure!(
                    membership.is_none() && actor.level >= 10,
                    "cannot create neighborhood"
                );
                ensure!(
                    state.next_join_at.get(&player).copied().unwrap_or(0) <= now,
                    "neighborhood join cooldown"
                );
                use super::{Balance, model::Counter};
                let progress = backend.progress(player)?;
                let (from_coins, from_roadside) =
                    crate::game::home::cash_debit(progress.coins, progress.roadside_coins, 500)?;
                let mut changes = vec![(Counter::Balance(Balance::Coins), -i64::from(from_coins))];
                if from_roadside > 0 {
                    changes.push((Counter::Balance(Balance::RoadsideCoins), -i64::from(from_roadside)));
                }
                let group = state.allocate()?;
                let mut leader = actor.clone();
                leader.role = LEADER;
                state.groups.insert(
                    group,
                    Neighborhood {
                        id: group,
                        settings,
                        members: BTreeMap::new(),
                        stream: Vec::new(),
                        requests: BTreeMap::new(),
                    },
                );
                add_member(&mut state, group, player, leader, None, &mut deliveries)?;
                creation = Some(changes);
            }
            Request::Join(group) => {
                if let Some((reason, detail)) =
                    join_error(&state, player, group, actor.level, now, Some(0))
                {
                    direct.push(wire::join(None, reason, detail));
                } else {
                    add_member(
                        &mut state,
                        group,
                        player,
                        actor.clone(),
                        None,
                        &mut deliveries,
                    )?;
                    direct.push(wire::join(Some(&state.groups[&group]), 7, 0));
                }
            }
            Request::RequestJoin(group, text) => {
                ensure!(
                    !text.is_empty() && text.chars().count() <= 500,
                    "invalid join request text"
                );
                if let Some((reason, detail)) =
                    join_error(&state, player, group, actor.level, now, Some(1))
                {
                    direct.push(wire::join_failed(reason, detail));
                } else {
                    let n = &state.groups[&group];
                    if !n.requests.contains_key(&player) {
                        ensure!(n.requests.len() < 100, "neighborhood request queue full");
                        let e = append_entry(
                            &mut state,
                            group,
                            player,
                            &actor,
                            StreamKind::Request(text),
                        )?;
                        let n = state.groups.get_mut(&group).unwrap();
                        n.requests.insert(player, e.id);
                        notify_entry(&mut deliveries, n, &e);
                    }
                    direct.push(wire::empty(24315));
                }
            }
            Request::Respond(target, accept) => {
                let group = group_for(&state, player)?;
                let manager = state.groups[&group].members[&player].clone();
                ensure!(
                    manager.invite(),
                    "no permission to accept neighborhood requests"
                );
                ensure!(
                    state.groups[&group].requests.contains_key(&target),
                    "no pending join request"
                );
                if accept {
                    let target_member = account_member(&**backend, target, MEMBER, now)?;
                    ensure!(
                        join_error(&state, target, group, target_member.level, now, Some(1))
                            .is_none(),
                        "requester no longer eligible"
                    );
                    add_member(
                        &mut state,
                        group,
                        target,
                        target_member,
                        Some((player, manager.clone())),
                        &mut deliveries,
                    )?;
                    inbox_entry(
                        &mut state,
                        group,
                        player,
                        &manager,
                        InboxKind::Accepted,
                        target,
                        &mut deliveries,
                    )?;
                } else {
                    let n = state.groups.get_mut(&group).unwrap();
                    if let Some(id) = n.requests.remove(&target) {
                        n.stream.retain(|e| e.id != id);
                    }
                }
            }
            Request::Invite(target) => {
                let group = group_for(&state, player)?;
                let manager = state.groups[&group].members[&player].clone();
                ensure!(manager.invite(), "no permission to invite");
                let target_member = account_member(&**backend, target, MEMBER, now)?;
                if let Some((reason, _)) =
                    join_error(&state, target, group, target_member.level, now, None)
                {
                    direct.push(wire::value(20360, reason));
                } else {
                    let already = state.inbox.get(&target).is_some_and(|v| {
                        v.iter()
                            .any(|e| e.neighborhood == group && e.kind == InboxKind::Invitation)
                    });
                    if !already {
                        inbox_entry(
                            &mut state,
                            group,
                            player,
                            &manager,
                            InboxKind::Invitation,
                            target,
                            &mut deliveries,
                        )?;
                    }
                    direct.push(wire::empty(28630));
                }
            }
            Request::Accept(entry_id) | Request::Decline(entry_id) => {
                let accept = accept_invite;
                let invitation = state
                    .inbox
                    .get(&player)
                    .and_then(|v| {
                        v.iter()
                            .find(|e| e.id == entry_id && e.kind == InboxKind::Invitation)
                    })
                    .cloned()
                    .context("unknown invitation")?;
                if accept {
                    ensure!(
                        join_error(
                            &state,
                            player,
                            invitation.neighborhood,
                            actor.level,
                            now,
                            None
                        )
                        .is_none(),
                        "invitee no longer eligible"
                    );
                    add_member(
                        &mut state,
                        invitation.neighborhood,
                        player,
                        actor.clone(),
                        None,
                        &mut deliveries,
                    )?;
                } else {
                    state
                        .inbox
                        .get_mut(&player)
                        .unwrap()
                        .retain(|e| e.id != entry_id);
                }
            }
            Request::Edit(mut settings) => {
                let group = group_for(&state, player)?;
                settings.name = state.groups[&group].settings.name.clone();
                ensure!(settings.valid(), "invalid neighborhood settings");
                let manager = state.groups[&group].members[&player].clone();
                ensure!(manager.manage(), "no permission to edit");
                let n = state.groups.get_mut(&group).unwrap();
                n.settings = settings;
                notify_group(&mut deliveries, n);
                direct.push(wire::value(21876, 0));
                let members: Vec<_> = n
                    .members
                    .keys()
                    .copied()
                    .filter(|&id| id != player)
                    .collect();
                for id in members {
                    inbox_entry(
                        &mut state,
                        group,
                        player,
                        &manager,
                        InboxKind::Settings,
                        id,
                        &mut deliveries,
                    )?;
                }
            }
            Request::Role(role, target) => {
                let group = group_for(&state, player)?;
                let n = &state.groups[&group];
                let manager = n.members[&player].clone();
                let target_member = n
                    .members
                    .get(&target)
                    .context("target not in neighborhood")?
                    .clone();
                ensure!(
                    manager.manage() && player != target && (1..=4).contains(&role),
                    "invalid role change"
                );
                ensure!(
                    rank(manager.role) > rank(target_member.role)
                        && (manager.role == LEADER || rank(role) < rank(manager.role)),
                    "role change not permitted"
                );
                if role != target_member.role {
                    let n = state.groups.get_mut(&group).unwrap();
                    if role == LEADER {
                        n.members.get_mut(&player).unwrap().role = COLEADER;
                    }
                    n.members.get_mut(&target).unwrap().role = role;
                    let kind = if rank(role) > rank(target_member.role) {
                        5
                    } else {
                        6
                    };
                    let e = event(
                        &mut state,
                        group,
                        target,
                        &target_member,
                        kind,
                        player,
                        manager.name.clone(),
                    )?;
                    let transfer = if role == LEADER {
                        Some(event(
                            &mut state,
                            group,
                            player,
                            &manager,
                            6,
                            target,
                            target_member.name.clone(),
                        )?)
                    } else {
                        None
                    };
                    let n = &state.groups[&group];
                    notify_group(&mut deliveries, n);
                    notify_entry(&mut deliveries, n, &e);
                    if let Some(e) = transfer {
                        notify_entry(&mut deliveries, n, &e);
                    }
                }
            }
            Request::Leave => {
                let group = group_for(&state, player)?;
                leave_member(&mut state, group, player, None, now, &mut deliveries)?;
            }
            Request::Kick(target) => {
                let group = group_for(&state, player)?;
                let n = &state.groups[&group];
                let manager = n.members[&player].clone();
                let victim = n
                    .members
                    .get(&target)
                    .context("target not in neighborhood")?;
                ensure!(
                    manager.manage() && rank(manager.role) > rank(victim.role),
                    "kick not permitted"
                );
                leave_member(
                    &mut state,
                    group,
                    target,
                    Some((player, manager)),
                    now,
                    &mut deliveries,
                )?;
            }
            Request::Search(query) => {
                let query = query.to_lowercase();
                let groups: Vec<_> = state
                    .groups
                    .values()
                    .filter(|n| n.settings.name.to_lowercase().contains(&query))
                    .take(100)
                    .collect();
                direct.push(wire::search(&groups, false));
            }
            Request::DefaultSearch(friends, language) => {
                let language = language.to_lowercase();
                let friends: std::collections::BTreeSet<_> = friends.into_iter().collect();
                let mut groups: Vec<_> = state
                    .groups
                    .values()
                    .filter(|n| {
                        language.is_empty()
                            || n.settings.language.to_lowercase() == language
                            || n.members.keys().any(|id| friends.contains(id))
                    })
                    .collect();
                // Local recommendation policy: prefer neighborhoods containing
                // known friends, then a matching preferred language.
                groups.sort_by_key(|n| {
                    (
                        !n.members.keys().any(|id| friends.contains(id)),
                        n.settings.language.to_lowercase() != language,
                        n.id,
                    )
                });
                groups.truncate(100);
                direct.push(wire::search(&groups, true));
            }
            Request::Chat(text) | Request::Notice(text) => {
                let notice = is_notice;
                let group = group_for(&state, player)?;
                let n = &state.groups[&group];
                let sender = n.members[&player].clone();
                ensure!(
                    !text.trim().is_empty() && text.chars().count() <= 500,
                    "invalid chat text"
                );
                if notice {
                    ensure!(sender.manage(), "no permission to post a notice");
                    if n.stream
                        .iter()
                        .filter(|e| matches!(e.kind, StreamKind::Notice(_)))
                        .count()
                        >= 5
                    {
                        direct.push(wire::post_result(None, player));
                    } else {
                        let e = append_entry(
                            &mut state,
                            group,
                            player,
                            &sender,
                            StreamKind::Notice(text),
                        )?;
                        direct.push(wire::post_result(Some(&e), player));
                        notify_entry(&mut deliveries, &state.groups[&group], &e);
                    }
                } else {
                    let e =
                        append_entry(&mut state, group, player, &sender, StreamKind::Chat(text))?;
                    notify_entry(&mut deliveries, &state.groups[&group], &e);
                }
            }
            Request::Delete(entry) => {
                let group = group_for(&state, player)?;
                let n = state.groups.get_mut(&group).unwrap();
                ensure!(
                    n.members[&player].manage(),
                    "no permission to delete notices"
                );
                n.stream
                    .retain(|e| e.id != entry || !matches!(e.kind, StreamKind::Notice(_)));
            }
            Request::Seen(ids) => {
                let group = group_for(&state, player)?;
                let n = state.groups.get_mut(&group).unwrap();
                let can_see_requests = n.members[&player].invite();
                for entry in &mut n.stream {
                    if ids.contains(&entry.id)
                        && (can_see_requests || !matches!(entry.kind, StreamKind::Request(_)))
                    {
                        entry.seen.insert(player);
                    }
                }
            }
            Request::Report(target, entry, reason) => {
                let group = group_for(&state, player)?;
                let n = &state.groups[&group];
                ensure!(
                    target != player
                        && (reason == 1 && n.members.contains_key(&target)
                            || reason == 2
                                && n.stream.iter().any(|e| e.id == entry
                                    && e.author == target
                                    && matches!(e.kind, StreamKind::Notice(_)))),
                    "invalid neighborhood report"
                );
                let report = Report {
                    reporter: player,
                    target,
                    entry,
                    reason,
                };
                let duplicate = state.reports.contains(&report);
                if !duplicate {
                    state.reports.push(report);
                }
                direct.push(wire::report_result(match (reason, duplicate) {
                    (1, false) => 1,
                    (1, true) => 3,
                    (2, false) => 4,
                    _ => 5,
                }));
            }
            Request::Refresh => {
                if let Some(n) = state.membership(player) {
                    direct.push(wire::update(n));
                }
            }
            Request::Board | Request::Donate => {
                if matches!(request, Request::Donate) {
                    tracing::debug!(
                        player,
                        "neighborhood donation settlement remains unidentified"
                    );
                }
                ensure!(
                    membership.is_some() && actor.level >= 12,
                    "request board locked"
                );
                // Post/collect command semantics are unresolved. Empty list is
                // the known valid reply; never debit goods for an unknown order.
                direct.push(wire::value(29318, 0));
            }
            Request::TradingStats => {
                tracing::debug!(
                    player,
                    "neighborhood trading statistics reply remains unidentified"
                );
            }
        }
        if let Some(changes) = creation {
            backend.save_neighborhood_creation(&previous, &state, player, &changes)?;
        } else if state != previous {
            backend.save_neighborhoods(&previous, &state)?;
        }
        let mut hub = self.neighborhood_hub.lock().unwrap();
        for (target, message) in deliveries {
            hub.send(target, message);
        }
        // Membership changes also update each affected group's online count.
        for n in state.groups.values() {
            if previous
                .groups
                .get(&n.id)
                .is_none_or(|old| old.members != n.members)
            {
                hub.online_update(n);
            }
        }
        Ok(direct)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{game::home::HomeData, protocol::stream::Writer};

    fn player(store: &Store, id: u64, level: u32, cash: u32) {
        let mut w = Writer::new();
        w.long(id).string("test-token");
        store.login(&w.into_bytes()).unwrap();
        let mut home = store.home(id).unwrap();
        home.farm_name = Some(format!("Farmer {id}"));
        home.avatar_stats
            .extend([(1900000, cash), (1900002, level)]);
        store.replace_home(id, home).unwrap();
    }
    fn settings(kind: u32) -> Settings {
        Settings {
            name: "Farm Club".into(),
            motto: "Welcome".into(),
            description: "Friendly".into(),
            badge: [1, 2, 3],
            kind,
            min_level: 10,
            flag: false,
            language: "EN".into(),
        }
    }
    fn drain(s: &mut Subscription) -> Vec<Outgoing> {
        let mut out = Vec::new();
        while let Ok(message) = s.receiver.try_recv() {
            out.push(message);
        }
        out
    }
    #[test]
    fn membership_creation_chat_roles_kick_and_persistence() {
        let (store, dir) = crate::storage::test_store("neighborhood");
        store.set_account_recovery(true);
        player(&store, 1, 10, 600);
        player(&store, 2, 10, 100);
        player(&store, 3, 9, 100);
        let mut first = store.subscribe_neighborhood(1, None).unwrap();
        let mut second = store.subscribe_neighborhood(2, None).unwrap();
        store
            .neighborhood_request(1, Request::Create(settings(0)))
            .unwrap();
        let id = store.neighborhood_avatar(1).unwrap().unwrap().id;
        assert_eq!(store.home(1).unwrap().avatar_stats[&1900000], 100);
        assert!(
            store
                .neighborhood_request(1, Request::Create(settings(0)))
                .is_err()
        );
        assert_eq!(
            drain(&mut first)
                .iter()
                .map(|o| o.msg_type)
                .collect::<Vec<_>>(),
            [28430, 26968, 27171, 26973]
        );
        let fail = store.neighborhood_request(3, Request::Join(id)).unwrap();
        assert_eq!(fail[0].body, [0, 4, 0]);
        let ok = store.neighborhood_request(2, Request::Join(id)).unwrap();
        assert_eq!(ok[0].msg_type, 28057);
        assert_eq!(ok[0].body[0], 1);
        assert_eq!(store.neighborhood_avatar(2).unwrap().unwrap().role, MEMBER);
        assert!(drain(&mut second).iter().any(|o| o.msg_type == 28430));
        drain(&mut first);
        store
            .neighborhood_request(2, Request::Chat("hello".into()))
            .unwrap();
        assert_eq!(drain(&mut first)[0].msg_type, 27171);
        assert_eq!(drain(&mut second)[0].msg_type, 27171);
        let state = store.lock().unwrap().load_neighborhoods().unwrap();
        let chat = state.groups[&id].stream.last().unwrap().id;
        store
            .neighborhood_request(1, Request::Seen(vec![chat]))
            .unwrap();
        assert!(
            store.lock().unwrap().load_neighborhoods().unwrap().groups[&id]
                .stream
                .last()
                .unwrap()
                .seen
                .contains(&1)
        );
        assert!(store.neighborhood_request(2, Request::Kick(1)).is_err());
        store
            .neighborhood_request(1, Request::Role(LEADER, 2))
            .unwrap();
        assert_eq!(store.neighborhood_avatar(2).unwrap().unwrap().role, LEADER);
        assert_eq!(
            store.neighborhood_avatar(1).unwrap().unwrap().role,
            COLEADER
        );
        drain(&mut first);
        drain(&mut second);
        store.neighborhood_request(2, Request::Kick(1)).unwrap();
        assert!(store.neighborhood_avatar(1).unwrap().is_none());
        let messages = drain(&mut first);
        assert!(messages.iter().any(|o| o.msg_type == 28430));
        assert!(messages.iter().any(|o| o.msg_type == 23698));
        assert!(
            store
                .neighborhood_request(1, Request::Chat("unauthorized".into()))
                .is_err()
        );
        drop(first);
        drop(second);
        drop(store);
        let store =
            crate::storage::open_file(dir.join("accounts.json"), HomeData::default()).unwrap();
        assert_eq!(store.neighborhood_avatar(2).unwrap().unwrap().id, id);
        assert_eq!(store.home(1).unwrap().avatar_stats[&1900000], 100);
        let state = store.lock().unwrap().load_neighborhoods().unwrap();
        assert!(
            state.groups[&id]
                .stream
                .iter()
                .any(|e| e.id == chat && e.seen.contains(&1))
        );
        assert_eq!(state.inbox[&1].last().unwrap().kind, InboxKind::Kick);
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn requests_invites_and_board_are_permission_checked() {
        let (store, dir) = crate::storage::test_store("neighborhood-requests");
        store.set_account_recovery(true);
        for id in 1..=4 {
            player(&store, id, 12, 1000);
        }
        store
            .neighborhood_request(1, Request::Create(settings(1)))
            .unwrap();
        let id = store.neighborhood_avatar(1).unwrap().unwrap().id;
        assert_eq!(
            store.neighborhood_request(2, Request::Join(id)).unwrap()[0].body,
            [0, 2, 0]
        );
        assert_eq!(
            store
                .neighborhood_request(2, Request::RequestJoin(id, "please".into()))
                .unwrap()[0]
                .msg_type,
            24315
        );
        assert!(
            store
                .neighborhood_request(3, Request::Respond(2, true))
                .is_err()
        );
        store
            .neighborhood_request(1, Request::Respond(2, true))
            .unwrap();
        assert!(store.neighborhood_avatar(2).unwrap().is_some());
        assert!(store.neighborhood_request(2, Request::Invite(3)).is_err());
        store
            .neighborhood_request(1, Request::Role(ELDER, 2))
            .unwrap();
        assert_eq!(
            store.neighborhood_request(2, Request::Invite(3)).unwrap()[0].msg_type,
            28630
        );
        let invitation = store.lock().unwrap().load_neighborhoods().unwrap().inbox[&3][0].id;
        assert!(
            store
                .neighborhood_request(4, Request::Accept(invitation))
                .is_err()
        );
        store
            .neighborhood_request(3, Request::Accept(invitation))
            .unwrap();
        assert_eq!(store.neighborhood_avatar(3).unwrap().unwrap().id, id);
        let before = store.home(3).unwrap();
        assert_eq!(
            store.neighborhood_request(3, Request::Board).unwrap()[0].body,
            [0]
        );
        assert_eq!(
            store.neighborhood_request(3, Request::Donate).unwrap()[0].msg_type,
            29318
        );
        assert_eq!(store.home(3).unwrap(), before);
        store.neighborhood_request(1, Request::Leave).unwrap();
        assert_eq!(store.neighborhood_avatar(2).unwrap().unwrap().role, LEADER);
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
