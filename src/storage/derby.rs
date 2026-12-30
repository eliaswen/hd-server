//! Authoritative Derby schedule, task reservations and score settlement.
use super::{Backend, Store, model::Farm};
use crate::{
    game::{derby::{self, Event, Group, Participant, Race}, home::{DIAMONDS, HomeData, merge_free_diamonds}, neighborhood::Neighborhoods},
    net::session::Outgoing,
    protocol::derby::{self as wire, Request},
    replay::{self, derby as rules},
};
use anyhow::{Context, Result, ensure};
use std::collections::BTreeMap;

type Pushes = Vec<(u64, Outgoing)>;

fn seed(race: u64, group: u64, slot: usize, nonce: u64) -> i32 {
    (race ^ group.rotate_left(11) ^ (slot as u64).wrapping_mul(65537) ^ nonce.rotate_left(3)) as i32
}

fn refill(race: &mut Race, group: u64, slot: usize, level: u32, now: u64) -> Result<()> {
    race.tasks[slot] = rules::choose_task(race.league, level, race.ends.saturating_sub(now) / 60,
        seed(race.id, group, slot, now))?;
    Ok(())
}

fn eligible_level(state: &Neighborhoods, group: u64, race: &Race) -> u32 {
    race.players.keys().filter_map(|id| state.groups[&group].members.get(id).map(|member| member.level))
        .min().unwrap_or(18)
}

fn tick(state: &mut Neighborhoods, now: u64, backend: &dyn Backend, pushes: &mut Pushes, mut command_id: impl FnMut() -> u32) -> Result<()> {
    let (start, end) = derby::cycle(now);
    let groups = &mut state.player_social.derby.groups;
    // Rank all races before moving any of them to the previous slot.
    let mut cohorts = BTreeMap::<(u64, u32, usize), Vec<(u32, u64)>>::new();
    for (&id, group) in groups.iter() {
        if state.groups.contains_key(&id) && let Some(race) = &group.active && now >= race.ends {
            cohorts.entry((race.id, race.league, race.players.len())).or_default().push((race.points(), id));
        }
    }
    for cohort in cohorts.values_mut() {
        cohort.sort_by_key(|&(points, id)| (std::cmp::Reverse(points), id));
        for (index, &(points, id)) in cohort.iter().enumerate() {
            let group = groups.get_mut(&id).unwrap();
            let mut race = group.active.take().unwrap();
            race.rank = index as u32 + 1;
            if cohort.len() >= 4 {
                if points > 0 && index < 3 {
                    group.league = (group.league + 1).min(4);
                } else if index >= cohort.len().saturating_sub(3).max(3) {
                    group.league = group.league.saturating_sub(1);
                }
            }
            group.rating = group.rating.saturating_add(points).min(i32::MAX as u32);
            for &player in race.players.keys().filter(|player| state.groups[&id].members.contains_key(player)) {
                pushes.push((player, wire::score(&race, player, command_id())));
                pushes.push((player, wire::finish(&race, group.league, command_id())));
            }
            group.previous = Some(race);
        }
    }
    for (&id, neighborhood) in &state.groups {
        let group = groups.entry(id).or_default();
        if group.active.is_none() && now >= start && now < end {
            let mut players = BTreeMap::new();
            for (&player, member) in &neighborhood.members {
                if member.level >= 18 && member.joined_at / 1000 <= start
                    && !state.player_social.derby.opted_out.contains(&player)
                {
                    let home = backend.load_home(player)?;
                    let level = home.avatar_stats.get(&1900002).copied().unwrap_or(1);
                    if level >= 18 {
                        let rewards = rules::start_rewards(&home, group.league, start, player)?;
                        players.insert(player, Participant { rewards, ..Default::default() });
                    }
                }
            }
            if !players.is_empty() {
                let level = players.keys().map(|id| neighborhood.members[id].level).min().unwrap();
                let mut tasks = Vec::new();
                for slot in 0..rules::board_size(group.league) {
                    tasks.push(rules::choose_task(group.league, level, (end - now) / 60, seed(start, id, slot, 0))?);
                }
                let race = Race { id: start, ends: end, league: group.league, rank: 0, trashed: 0, tasks, players, intro_seen: Default::default() };
                for &player in race.players.keys() {
                    pushes.push((player, wire::start(&race, command_id())));
                }
                group.active = Some(race);
            }
        }
        if let Some(race) = &mut group.active {
            let level = race.players.keys().filter_map(|id| neighborhood.members.get(id).map(|m| m.level)).min().unwrap_or(18);
            for slot in 0..race.tasks.len() {
                let task = &mut race.tasks[slot];
                if task.until == 0 || now < task.until || task.completed {
                    continue;
                }
                if task.status == 3 {
                    task.status = 5;
                    if let Some(player) = task.taker {
                        for &member in neighborhood.members.keys() {
                            pushes.push((member, wire::trashed(id, player, slot, 1, true, command_id())));
                        }
                    }
                } else if matches!(task.status, 6 | 8) {
                    refill(race, id, slot, level, now)?;
                }
            }
        }
    }
    Ok(())
}

fn standings_rows<'a>(state: &'a Neighborhoods, own: &Race) -> Vec<(&'a crate::game::neighborhood::Neighborhood, &'a Race)> {
    let mut rows = Vec::new();
    for (&id, derby) in &state.player_social.derby.groups {
        if let Some(group) = state.groups.get(&id)
            && let Some(race) = derby.active.iter().chain(derby.previous.iter()).find(|race| {
                race.id == own.id && race.league == own.league && race.players.len() == own.players.len()
            })
        {
            rows.push((group, race));
        }
    }
    rows.sort_by_key(|(group, race)| (std::cmp::Reverse(race.points()), group.id));
    rows
}

fn board(state: &Neighborhoods, player: u64, group: u64, now: u64) -> Outgoing {
    let derby = state.player_social.derby.groups.get(&group);
    let race = derby.and_then(|group| group.active.as_ref());
    let previous = derby.and_then(|group| group.previous.as_ref()).filter(|race| race.players.contains_key(&player));
    let (start, end) = derby::cycle(now);
    wire::board(wire::Board {
        race,
        previous,
        member: race.and_then(|race| {
            (state.groups[&group].members[&player].joined_at / 1000 <= race.id)
                .then(|| race.players.get(&player)).flatten()
        }),
        total: rules::task_allowance(derby.map_or(0, |group| group.league)),
        can_participate: state.groups[&group].members[&player].level >= 18,
        opted_in: !state.player_social.derby.opted_out.contains(&player),
        now,
        next: if now < end { start } else { start + derby::WEEK },
    })
}

fn debit(home: &mut HomeData, price: u32) -> bool {
    merge_free_diamonds(&mut home.avatar_stats);
    let held = home.avatar_stats.entry(DIAMONDS).or_default();
    if let Some(next) = held.checked_sub(price) {
        *held = next;
        true
    } else {
        false
    }
}

fn cooldown(race: &mut Race, slot: usize, now: u64, admin: bool) {
    let task = &mut race.tasks[slot];
    task.status = if admin { 8 } else { 6 };
    task.until = now + u64::from(if admin { task.admin_cooldown } else { task.cooldown });
    task.taker = None;
    task.completed = false;
}

pub(super) struct DerbyUpdate {
    pub pushes: Pushes,
    pub group_boards: Vec<u64>,
}

impl Store {
    fn derby_id(&self) -> u32 {
        self.reservations.lock().unwrap().command_id()
    }

    pub(super) fn deliver_derby(&self, state: &Neighborhoods, update: DerbyUpdate, now: u64) {
        let mut hub = self.neighborhood_hub.lock().unwrap();
        for (player, out) in update.pushes {
            hub.send(player, out);
        }
        for group in update.group_boards {
            for &member in state.groups[&group].members.keys() {
                hub.send(member, board(state, member, group, now));
            }
        }
    }

    pub(crate) fn derby_request(&self, player: u64, request: Request) -> Result<Vec<Outgoing>> {
        let mut backend = self.lock()?;
        let previous = backend.load_neighborhoods()?;
        let mut next = previous.clone();
        let now = replay::now_ms() / 1000;
        let mut pushes = Vec::new();
        tick(&mut next, now, &**backend, &mut pushes, || self.derby_id())?;
        let group_id = next.membership_id(player).context("not in a neighborhood")?;
        let group = &next.groups[&group_id];
        let league = next.player_social.derby.groups.get(&group_id).map_or(0, |g| g.league);
        let active = next.player_social.derby.groups.get(&group_id).and_then(|g| g.active.as_ref());
        let level = active.map_or(18, |race| eligible_level(&next, group_id, race));
        let mut replies = Vec::new();
        let mut update_board = false;
        let mut payment = None;
        match request {
            Request::Board(avatar, nbh) | Request::Log(avatar, nbh) => {
                ensure!(avatar == player && nbh == group_id, "wrong Derby context");
                replies.push(if matches!(request, Request::Board(..)) {
                    board(&next, player, group_id, now)
                } else {
                    wire::log(group, active, rules::task_allowance(league))
                });
            }
            Request::Standings(id) => {
                let groups = &next.player_social.derby.groups;
                let find = |group: &Group| {
                    group.active.iter().chain(group.previous.iter()).find(|race| {
                        race.id == id
                    }).cloned()
                };
                let own = groups.get(&group_id).and_then(find);
                let rows = own.as_ref().map_or_else(Vec::new, |race| standings_rows(&next, race));
                replies.push(wire::standings(own.as_ref(), &rows, now));
            }
            Request::Leaders => {
                let mut rows: Vec<_> = next.player_social.derby.groups.iter().filter_map(|(&id, state)| {
                    Some((next.groups.get(&id)?, state.rating))
                }).collect();
                rows.sort_by_key(|(group, points)| (std::cmp::Reverse(*points), group.id));
                replies.push(wire::leaders(&rows));
            }
            Request::OptOut(member) => {
                ensure!(group.members[&player].role == crate::game::neighborhood::LEADER
                    && group.members.contains_key(&member), "only the leader can opt out a member");
                next.player_social.derby.opted_out.insert(member);
                let [own, members] = wire::opt(group_id, member, player, self.derby_id());
                pushes.push((member, own));
                pushes.extend(group.members.keys().map(|&id| (id, members.clone())));
            }
            Request::Take { slot, resend, group: nbh, player: actor } => {
                ensure!(actor == player && nbh == group_id, "wrong Derby context");
                let race = next.player_social.derby.groups.get_mut(&group_id).and_then(|group| group.active.as_mut());
                let mut result = 2;
                let joined = group.members[&player].joined_at / 1000;
                let mut task = None;
                let ends = race.as_ref().map_or(0, |race| race.ends);
                if let Some(race) = race {
                    let member = (joined <= race.id).then(|| race.players.get_mut(&player)).flatten();
                    task = race.tasks.get_mut(slot);
                    result = match (member, task.as_deref_mut()) {
                        (None, _) => if next.player_social.derby.opted_out.contains(&player) { 8 } else { 7 },
                        (Some(member), Some(_)) if resend && member.task == Some(slot) => 1,
                        (Some(member), _) if member.task.is_some() => 3,
                        (_, Some(task)) if task.status == 3 => 4,
                        (_, Some(task)) if matches!(task.status, 6 | 8) => 5,
                        (Some(member), Some(task)) if member.seen.contains(&task.id) => 9,
                        (Some(member), Some(task)) if task.status == 1 && member.used < rules::task_allowance(league) + u32::from(member.bought) => {
                            member.used += 1;
                            member.task = Some(slot);
                            member.seen.insert(task.id);
                            task.taker = Some(player);
                            task.until = task.deadline(race.ends, now);
                            task.status = 3;
                            1
                        }
                        _ => 2,
                    };
                }
                let minutes = task.as_deref().map_or(0, |task| task.limit_minutes(ends, now));
                let out = wire::taken(group_id, player, slot, task.as_deref(), minutes, result, self.derby_id());
                replies.push(out.clone());
                if result == 1 && !resend {
                    pushes.extend(group.members.keys().filter(|&&id| id != player).map(|&id| (id, out.clone())));
                }
                update_board = result == 1;
            }
            Request::Trash { slot, group: nbh, player: actor, admin } => {
                ensure!(actor == player && nbh == group_id, "wrong Derby context");
                let race = next.player_social.derby.groups.get_mut(&group_id).and_then(|g| g.active.as_mut());
                let mut code = 2;
                if let Some(race) = race && let Some(task) = race.tasks.get(slot) {
                    code = match (admin, task.status, task.taker) {
                        (_, 6 | 8, _) => 3,
                        (true, 3, _) => 4,
                        (true, 1, _) if group.members[&player].invite() => 1,
                        (false, 3 | 5, Some(id)) if id == player && !task.completed => 1,
                        _ => 2,
                    };
                    if code == 1 {
                        if let Some(member) = race.players.get_mut(&player) && member.task == Some(slot) {
                            member.task = None;
                        }
                        race.trashed += 1;
                        cooldown(race, slot, now, admin);
                    }
                }
                let out = wire::trashed(group_id, player, slot, code, false, self.derby_id());
                replies.push(out.clone());
                if code == 1 {
                    pushes.extend(group.members.keys().filter(|&&id| id != player).map(|&id| (id, out.clone())));
                    update_board = true;
                }
            }
            Request::Speed { slot, price, group: nbh, player: actor } => {
                ensure!(actor == player && nbh == group_id, "wrong Derby context");
                let race = next.player_social.derby.groups.get_mut(&group_id).and_then(|g| g.active.as_mut());
                let mut code = 2;
                if let Some(race) = race && let Some(task) = race.tasks.get(slot) {
                    code = if !race.players.contains_key(&player) { 6 }
                        else if task.status == 3 { 3 }
                        else if task.status == 1 { 4 }
                        else if matches!(task.status, 6 | 8) && price == task.speedup {
                            let mut home = backend.load_home(player)?;
                            if debit(&mut home, price) {
                                refill(race, group_id, slot, level, now)?;
                                payment = Some(home);
                                update_board = true;
                                1
                            } else { 5 }
                        } else { 2 };
                }
                replies.push(wire::sped(group_id, player, slot, if code == 1 { price } else { 0 }, code));
            }
            Request::Buy => {
                let member = next.player_social.derby.groups.get_mut(&group_id)
                    .and_then(|group| group.active.as_mut()).and_then(|race| race.players.get_mut(&player));
                let code = if let Some(member) = member {
                    if member.bought {
                        2
                    } else {
                        let mut home = backend.load_home(player)?;
                        if debit(&mut home, 10) {
                            member.bought = true;
                            payment = Some(home);
                            update_board = true;
                            1
                        } else { 3 }
                    }
                } else { 4 };
                replies.push(wire::bought(code, if code == 1 { 10 } else { 0 }));
            }
        }
        if let Some(home) = payment {
            backend.save_farm_and_social(player, &Farm::from_home(home)?, (&previous, &next))?;
        } else if previous != next {
            backend.save_neighborhoods(&previous, &next)?;
        }
        self.deliver_derby(&next, DerbyUpdate {
            pushes,
            group_boards: if update_board { vec![group_id] } else { Vec::new() },
        }, now);
        Ok(replies)
    }

    pub(super) fn derby_turn(
        &self,
        backend: &dyn Backend,
        state: &mut Neighborhoods,
        player: u64,
        home: &mut HomeData,
        events: Vec<Event>,
        claims: Vec<rules::Claim>,
        now: u64,
    ) -> Result<DerbyUpdate> {
        let mut pushes = Vec::new();
        let mut group_boards = Vec::new();
        tick(state, now, backend, &mut pushes, || self.derby_id())?;
        let Some(group_id) = state.membership_id(player) else {
            return Ok(DerbyUpdate { pushes, group_boards });
        };
        let joined = state.groups[&group_id].members[&player].joined_at / 1000;
        let derby = state.player_social.derby.groups.get_mut(&group_id).unwrap();
        for event in events {
            if let Event::OptIn(opted_in) = event {
                if opted_in {
                    state.player_social.derby.opted_out.remove(&player);
                } else {
                    state.player_social.derby.opted_out.insert(player);
                }
                continue;
            }
            let Some(race) = derby.active.as_mut() else { continue };
            if let Event::StartIntroSeen = event {
                race.intro_seen.insert(player);
                continue;
            }
            if joined > race.id { continue; }
            let Some(member) = race.players.get_mut(&player) else { continue };
            let Some(slot) = member.task else { continue };
            let task = &mut race.tasks[slot];
            match event {
                Event::Progress { kind, item, count } if task.status == 3 && !task.completed
                    && task.kind == kind && task.item.is_none_or(|want| item == Some(want)) =>
                {
                    task.progress = task.progress.saturating_add(count);
                    if task.progress >= task.goal() {
                        task.completed = true;
                        member.done += 1;
                        member.points += task.points;
                        let stats = &mut home.avatar_stats;
                        *stats.entry(1900148).or_default() += task.points;
                        *stats.entry(1900149).or_default() += 1;
                        for &id in race.players.keys() {
                            pushes.push((id, wire::score(race, id, self.derby_id())));
                        }
                        group_boards.push(group_id);
                    }
                }
                Event::Acknowledge { slot: reported, id, mode: 2 }
                    if task.completed && slot == reported && task.id == id =>
                {
                    member.task = None;
                    cooldown(race, slot, now, false);
                    group_boards.push(group_id);
                }
                Event::ClearExpired if task.status == 5 => {
                    member.task = None;
                    cooldown(race, slot, now, false);
                    group_boards.push(group_id);
                }
                _ => {}
            }
        }
        if let Some(race) = derby.previous.as_mut() {
            let points = race.points();
            let members = race.players.len();
            if let Some(member) = race.players.get_mut(&player) {
                for claim in claims {
                    if let Err(error) = rules::claim(home, race.league, race.rank, members, points, member, claim) {
                        tracing::debug!(player, %error, "Derby reward command rejected");
                    }
                }
            }
        }
        group_boards.sort_unstable();
        group_boards.dedup();
        if group_boards.contains(&group_id)
            && let Some(race) = state.player_social.derby.groups[&group_id].active.as_ref()
        {
            let peers = standings_rows(state, race);
            if let Some(index) = peers.iter().position(|(group, _)| group.id == group_id) {
                let out = wire::standing_update(peers.len(), index, peers[index].0, race);
                for (group, _) in peers {
                    pushes.extend(group.members.keys().map(|&id| (id, out.clone())));
                }
            }
        }
        Ok(DerbyUpdate { pushes, group_boards })
    }
}

impl Store {
    pub(crate) fn derby_home(&self, player: u64, message: &mut crate::protocol::messages::OwnHomeData) -> Result<()> {
        self.derby_home_at(player, message, replay::now_ms() / 1000)
    }

    fn derby_home_at(&self, player: u64, message: &mut crate::protocol::messages::OwnHomeData, now: u64) -> Result<()> {
        use crate::protocol::messages::DerbyAvatar;
        use serde_json::{Value, json};

        let mut backend = self.lock()?;
        let previous = backend.load_neighborhoods()?;
        let Some(group) = previous.membership_id(player) else {
            if message.avatar_stats.get(&1900002).copied().unwrap_or(1) >= 18 {
                message.derby = Some(DerbyAvatar::new(-1));
            }
            return Ok(());
        };
        let mut state = previous.clone();
        let mut pushes = Vec::new();
        tick(&mut state, now, &**backend, &mut pushes, || self.derby_id())?;
        if state != previous {
            backend.save_neighborhoods(&previous, &state)?;
        }
        self.deliver_derby(&state, DerbyUpdate { pushes, group_boards: Vec::new() }, now);
        let derby = &state.player_social.derby.groups[&group];
        // The client creates a missing Derby building with StartIntroSeen=false.
        // Supply it on delivery, not in the farm replay's object list.
        let seen = derby.active.as_ref().is_some_and(|race| race.intro_seen.contains(&player));
        if let Some(objects) = message.blobs[2]["Objects"].as_array_mut() {
            if let Some(building) = objects.iter_mut().find(|o| o["ID"] == 16300000) {
                building["StartIntroSeen"] = json!(seen);
            } else if seen {
                let mut building = json!({"ID": 16300000, "StartIntroSeen": true});
                crate::game::special_objects::normalize(&mut building);
                objects.push(building);
            }
        }
        let current = derby.active.as_ref().and_then(|race| Some((race, race.players.get(&player)?)));
        let last = derby.previous.as_ref().and_then(|race| Some((race, race.players.get(&player)?)));
        let mut avatar = DerbyAvatar::new(derby.league as i32);
        if let Some((race, member)) = current {
            avatar.current = Some(race.id);
            avatar.values[2] = member.points as i32;
            avatar.values[3] = race.points() as i32;
            avatar.values[9] = race.league as i32;
            avatar.values[10] = race.players.len() as i32;
            if let Some(task) = member.task.and_then(|slot| race.tasks.get(slot)) {
                let slot = member.task.unwrap();
                if !message.blobs[0]["AvatarDataObjects"]["Common"].is_object() {
                    message.blobs[0]["AvatarDataObjects"]["Common"] = json!({});
                }
                message.blobs[0]["AvatarDataObjects"]["Common"]["DerbyManager"] = json!({
                    "Timer": {"StartSeconds": task.limit_minutes(race.ends, now) * 60, "TicksLeft": wire::seconds(task.until, now) * 1000 / 66},
                    "Quantity": task.progress,
                    "RequiredQuantity": task.goal(),
                    "NeighborhoodTaskID": task.id,
                    "TaskBoardIndex": slot,
                    "Points": task.points,
                    "TaskCompletedNotified": task.completed,
                    "GainedPointsLeaderboard": task.completed,
                    "HotPotatoTaskDataGlobalId": -1,
                    "HotPotatoTaskIndex": -1,
                    "LeagueInstanceIdHigh": (race.id >> 32) as i32,
                    "LeagueInstanceIdLow": race.id as i32,
                });
            }
        }
        if let Some((race, member)) = last {
            avatar.previous = Some(race.id);
            if !member.rewards.thresholds_claimed {
                avatar.values[4] = member.points as i32;
                avatar.values[5] = race.points() as i32;
            }
            avatar.values[6] = if member.rewards.placement_claimed { 0 } else { race.rank as i32 };
            avatar.values[11] = race.league as i32;
            avatar.values[12] = race.players.len() as i32;
        }
        if let Some((race, member)) = last.filter(|(_, p)| !p.rewards.thresholds_claimed || !p.rewards.placement_claimed).or(current)
            && let Some(building) = message.blobs[2]["Objects"].as_array_mut().into_iter().flatten()
                .find(|obj| obj["ID"] == 16300000)
        {
            let rewards = &member.rewards;
            let ids = |data: &[(u32, u32)]| data.iter().map(|&(item, _)| item).collect::<Vec<_>>();
            let amounts = |data: &[(u32, u32)]| data.iter().map(|&(_, qty)| qty).collect::<Vec<_>>();
            let threshold: Vec<_> = rewards.thresholds.iter().flatten().copied().collect();
            let by_rank: Vec<_> = rewards.placement.iter().map(|options| {
                json!({"Rewards": ids(options), "Amounts": amounts(options)})
            }).collect();
            let mut fields = json!({
                "RandomSeed": rewards.seed,
                "LeagueRewardsHigh": (race.id >> 32) as i32,
                "LeagueRewardsLow": race.id as i32,
                "LeagueRewardsByRank": by_rank,
            });
            if (1..=3).contains(&race.rank) && !rewards.placement_claimed {
                let placement = rewards.placement[race.rank as usize - 1];
                fields["LeagueRewards"] = json!(ids(&placement));
                fields["LeagueRewardAmounts"] = json!(amounts(&placement));
            }
            if !rewards.thresholds_claimed {
                let Value::Object(ref mut map) = fields else { unreachable!() };
                map.extend(json!({
                    "ThresholdRewardsHigh": (race.id >> 32) as i32,
                    "ThresholdRewardsLow": race.id as i32,
                    "ThresholdRewards": ids(&threshold),
                    "ThresholdRewardAmounts": amounts(&threshold),
                    "ThresholdCount": rewards.thresholds.len(),
                    "ThresholdPoints": rules::threshold_points(race.league, race.players.len())?,
                }).as_object().unwrap().clone());
            }
            building.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
        }
        message.derby = Some(avatar);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{game::derby::Task, protocol::{Message, messages::OwnHomeData}};

    #[test]
    fn derby_completes_only_matching_events_and_pays_selected_tiers_once() {
        let (store, root) = crate::storage::test_store("weekly-derby");
        let a = store.login(&[0; 12]).unwrap().id;
        let b = store.login(&[0; 12]).unwrap().id;
        super::super::player_social::tests::group(&store, a, b, 18);
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.insert(1900002, 18);
        store.replace_home(a, home.clone()).unwrap();
        store.replace_home(b, home.clone()).unwrap();
        let now = derby::cycle(replay::now_ms() / 1000).0 + 1000;
        let backend = store.lock().unwrap();
        let mut state = backend.load_neighborhoods().unwrap();
        let mut pushes = Vec::new();
        tick(&mut state, now, &**backend, &mut pushes, || 1).unwrap();
        let race = state.player_social.derby.groups.get_mut(&1).unwrap().active.as_mut().unwrap();
        let mut task = Task {
            id: 16200000, kind: 0, item: Some(400001), quantity: 2, progress: 0, points: 550,
            minutes: 5, cooldown: 30, admin_cooldown: 30, speedup: 5,
            taker: Some(a), until: now + 300, status: 3, completed: false,
        };
        race.tasks[0] = task.clone();
        let player = race.players.get_mut(&a).unwrap();
        player.task = Some(0);
        player.used = 1;
        let progress = |item, count| Event::Progress { kind: 0, item: Some(item), count };
        let update = store.derby_turn(&**backend, &mut state, a, &mut home,
            vec![progress(400002, 2), progress(400001, 3), progress(400001, 3)], vec![], now + 2).unwrap();
        assert_eq!(update.group_boards, [1]);
        let active = state.player_social.derby.groups[&1].active.as_ref().unwrap();
        task.progress = 3;
        task.completed = true;
        assert_eq!(active.tasks[0], task);
        assert_eq!(active.players[&a].points, 550);
        assert_eq!(home.avatar_stats[&1900149], 1);
        let mut fishing = Task { kind: 2, item: None, quantity: 16, ..task.clone() };
        assert_eq!((task.goal(), fishing.goal()), (2, 16_000));
        fishing.kind = 0;
        assert_eq!(fishing.goal(), 16);
        let ends = active.ends;
        store.derby_turn(&**backend, &mut state, a, &mut home, vec![], vec![], ends).unwrap();
        let before = home.avatar_stats.clone();
        store.derby_turn(&**backend, &mut state, a, &mut home, vec![],
            vec![rules::Claim::Placement, rules::Claim::Select(vec![0])], ends).unwrap();
        let after = home.avatar_stats.clone();
        assert_ne!(before, after);
        store.derby_turn(&**backend, &mut state, a, &mut home, vec![],
            vec![rules::Claim::Placement, rules::Claim::Select(vec![0])], ends).unwrap();
        assert_eq!(home.avatar_stats, after);
        drop(backend);
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn derby_intro_is_seen_once_per_player_per_race() {
        let (store, root) = crate::storage::test_store("derby-intro");
        let a = store.login(&[0; 12]).unwrap().id;
        let b = store.login(&[0; 12]).unwrap().id;
        super::super::player_social::tests::group(&store, a, b, 18);
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.insert(1900002, 18);
        home.c["Objects"].as_array_mut().unwrap().retain(|o| o["ID"] != 16300000);
        store.replace_home(a, home.clone()).unwrap();
        store.replace_home(b, home.clone()).unwrap();
        let now = derby::cycle(replay::now_ms() / 1000).0 + 1000;
        let seen = |player, at| {
            let mut message = store.home(player).unwrap().message();
            store.derby_home_at(player, &mut message, at).unwrap();
            let sent = OwnHomeData::from_bytes(&message.to_bytes()).unwrap();
            let mut buildings = sent.blobs[2]["Objects"].as_array().unwrap().iter().filter(|o| o["ID"] == 16300000);
            let seen = buildings.next().is_some_and(|o| o["StartIntroSeen"] == true);
            assert!(buildings.next().is_none());
            seen
        };
        assert!(!seen(a, now));
        let mut replay = replay::Replay::new(&home).unwrap();
        // Opening the board with no task: empty list, intro flag, tick.
        let body = replay::tests::turn(224, &[vec![176, 0, 1, 223]]);
        let turn = crate::protocol::messages::EndClientTurn::parse(&body).unwrap();
        replay.apply(&mut home, &turn, &body);
        {
            let mut backend = store.lock().unwrap();
            let previous = backend.load_neighborhoods().unwrap();
            let mut next = previous.clone();
            store.derby_turn(&**backend, &mut next, a, &mut home, replay.derby_events, vec![], now).unwrap();
            backend.save_neighborhoods(&previous, &next).unwrap();
        }
        assert!(seen(a, now));
        assert!(!seen(b, now));
        assert!(seen(a, now + 60));
        assert!(!seen(a, now + derby::WEEK));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn current_and_previous_derby_ids_round_trip_in_own_home() {
        let mut avatar = crate::protocol::messages::DerbyAvatar::new(4);
        avatar.current = Some(0x102030405);
        avatar.previous = Some(0x506070809);
        avatar.values[3] = 900;
        let mut message = OwnHomeData { derby: Some(avatar), ..Default::default() };
        assert_eq!(OwnHomeData::from_bytes(&message.to_bytes()).unwrap(), message);
        message.derby.as_mut().unwrap().current = None;
        assert_eq!(OwnHomeData::from_bytes(&message.to_bytes()).unwrap(), message);
    }
}

const HELP_QUEUE: &str = "DerbyHelpCommands";

#[derive(serde::Serialize, serde::Deserialize)]
struct HelpCredit {
    race: u64,
    body: Vec<u8>,
}

fn read_help(home: &HomeData) -> Result<Vec<HelpCredit>> {
    if home.replay_state[HELP_QUEUE].is_null() {
        return Ok(Vec::new());
    }
    Ok(serde_json::from_value(home.replay_state[HELP_QUEUE].clone())?)
}

impl Store {
    pub(super) fn queue_derby_help(&self, state: &Neighborhoods, home: &mut HomeData, player: u64) -> Result<Option<Outgoing>> {
        let Some(group) = state.membership_id(player) else { return Ok(None) };
        let Some(race) = state.player_social.derby.groups.get(&group).and_then(|g| g.active.as_ref()) else { return Ok(None) };
        let task = race.players.get(&player).and_then(|member| member.task).and_then(|slot| race.tasks.get(slot));
        if !task.is_some_and(|task| task.kind == 9 && task.status == 3 && !task.completed) {
            return Ok(None);
        }
        let out = wire::help(group, player, self.derby_id());
        let mut queued = read_help(home)?;
        queued.retain(|pending| pending.race == race.id);
        queued.push(HelpCredit { race: race.id, body: out.body.clone() });
        home.replay_state[HELP_QUEUE] = serde_json::to_value(queued)?;
        Ok(Some(out))
    }

    pub(crate) fn pending_derby_help(&self, player: u64) -> Result<Vec<Outgoing>> {
        let backend = self.lock()?;
        let state = backend.load_neighborhoods()?;
        let Some(race) = state.membership_id(player)
            .and_then(|group| state.player_social.derby.groups.get(&group))
            .and_then(|group| group.active.as_ref()) else { return Ok(Vec::new()) };
        let home = backend.load_home(player)?;
        Ok(read_help(&home)?.into_iter().filter(|credit| credit.race == race.id)
            .map(|credit| Outgoing { msg_type: 28430, body: credit.body, corrupt: false }).collect())
    }

    pub(crate) fn settle_derby_help(&self, player: u64, raw: &[u8]) -> Result<()> {
        let mut backend = self.lock()?;
        let mut home = backend.load_home(player)?;
        let mut queued = read_help(&home)?;
        let Some(index) = queued.iter().position(|credit| crate::game::commands::same_command(&credit.body, raw)) else { return Ok(()) };
        let credit = queued.remove(index);
        home.replay_state[HELP_QUEUE] = serde_json::to_value(queued)?;
        let previous = backend.load_neighborhoods()?;
        let mut next = previous.clone();
        let same_race = previous.membership_id(player).and_then(|group| previous.player_social.derby.groups.get(&group))
            .and_then(|group| group.active.as_ref()).is_some_and(|race| race.id == credit.race);
        let now = replay::now_ms() / 1000;
        let update = if same_race {
            Some(self.derby_turn(&**backend, &mut next, player, &mut home,
                vec![Event::Progress { kind: 9, item: None, count: 1 }], Vec::new(), now)?)
        } else {
            None
        };
        backend.save_farm_and_social(player, &Farm::from_home(home)?, (&previous, &next))?;
        if let Some(update) = update {
            self.deliver_derby(&next, update, now);
        }
        Ok(())
    }
}
