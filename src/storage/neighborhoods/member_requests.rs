//! Requests that create or change neighborhoods and their membership.
use super::{membership::*, requests::Transaction};
use crate::{game::neighborhood::*, protocol::neighborhood as wire, storage::{Balance, model::Counter}};
use anyhow::{Context, Result, ensure};
use std::collections::BTreeMap;

impl Transaction<'_> {
    pub(super) fn create(&mut self, settings: Settings) -> Result<()> {
        ensure!(settings.valid(), "invalid neighborhood settings");
        ensure!(
            crate::replay::valid_neighborhood_badge(settings.badge),
            "invalid neighborhood badge"
        );
        ensure!(
            self.membership.is_none() && self.actor.level >= 10,
            "cannot create neighborhood"
        );
        ensure!(
            self.state.next_join_at.get(&self.player).copied().unwrap_or(0) <= self.now,
            "neighborhood join cooldown"
        );
        let progress = self.backend.progress(self.player)?;
        crate::game::home::cash_debit(progress.coins, 500)?;
        let changes = vec![(Counter::Balance(Balance::Coins), -500)];
        let group = self.state.allocate()?;
        let mut leader = self.actor.clone();
        leader.role = LEADER;
        self.state.groups.insert(
            group,
            Neighborhood {
                id: group,
                settings,
                members: BTreeMap::new(),
                stream: Vec::new(),
                requests: BTreeMap::new(),
            },
        );
        add_member(&mut self.state, group, self.player, leader, None, true, &mut self.deliveries)?;
        self.creation = Some(changes);
        Ok(())
    }

    pub(super) fn join(&mut self, group: u64) -> Result<()> {
        if let Some((reason, detail)) =
            join_error(&self.state, self.player, group, self.actor.level, self.now, Some(0))
        {
            self.direct.push(wire::join(None, &self.state.player_social.derby, reason, detail));
        } else {
            add_member(
                &mut self.state,
                group,
                self.player,
                self.actor.clone(),
                None,
                false,
                &mut self.deliveries,
            )?;
            self.direct.push(wire::join(Some(&self.state.groups[&group]), &self.state.player_social.derby, 7, 0));
        }
        Ok(())
    }

    pub(super) fn request_join(&mut self, group: u64, text: String) -> Result<()> {
        ensure!(
            !text.is_empty() && text.chars().count() <= 500,
            "invalid join request text"
        );
        if let Some((reason, detail)) =
            join_error(&self.state, self.player, group, self.actor.level, self.now, Some(1))
        {
            self.direct.push(wire::join_failed(reason, detail));
        } else {
            let n = &self.state.groups[&group];
            if !n.requests.contains_key(&self.player) {
                ensure!(n.requests.len() < 100, "neighborhood request queue full");
                let e = append_entry(
                    &mut self.state,
                    group,
                    self.player,
                    &self.actor,
                    StreamKind::Request(text),
                )?;
                let n = self.state.groups.get_mut(&group).unwrap();
                n.requests.insert(self.player, e.id);
                notify_entry(&mut self.deliveries, n, &e);
            }
            self.direct.push(wire::empty(24315));
        }
        Ok(())
    }

    /// Answers a pending join request, named by its chat entry.
    pub(super) fn respond(&mut self, entry: u64, accept: bool) -> Result<()> {
        let group = group_for(&self.state, self.player)?;
        let manager = self.state.groups[&group].members[&self.player].clone();
        ensure!(
            manager.invite(),
            "no permission to accept neighborhood requests"
        );
        let target = self.state.groups[&group].requests.iter()
            .find_map(|(&player, &id)| (id == entry).then_some(player))
            .context("no pending join request")?;
        if accept {
            let target_member = account_member(self.backend, target, MEMBER, self.now)?;
            ensure!(
                join_error(&self.state, target, group, target_member.level, self.now, Some(1))
                    .is_none(),
                "requester no longer eligible"
            );
            add_member(
                &mut self.state,
                group,
                target,
                target_member,
                Some((self.player, manager.clone())),
                false,
                &mut self.deliveries,
            )?;
            inbox_entry(
                &mut self.state,
                group,
                self.player,
                &manager,
                InboxKind::Accepted,
                target,
                &mut self.deliveries,
            )?;
        } else {
            let n = self.state.groups.get_mut(&group).unwrap();
            if let Some(id) = n.requests.remove(&target) {
                n.stream.retain(|e| e.id != id);
            }
        }
        Ok(())
    }

    pub(super) fn invite(&mut self, target: u64) -> Result<()> {
        let group = group_for(&self.state, self.player)?;
        let manager = self.state.groups[&group].members[&self.player].clone();
        ensure!(manager.invite(), "no permission to invite");
        let target_member = account_member(self.backend, target, MEMBER, self.now)?;
        if let Some((reason, _)) =
            join_error(&self.state, target, group, target_member.level, self.now, None)
        {
            self.direct.push(wire::value(20360, reason));
        } else {
            let already = self.state.inbox.get(&target).is_some_and(|v| {
                v.iter()
                    .any(|e| e.neighborhood == group && e.kind == InboxKind::Invitation)
            });
            if !already {
                inbox_entry(
                    &mut self.state,
                    group,
                    self.player,
                    &manager,
                    InboxKind::Invitation,
                    target,
                    &mut self.deliveries,
                )?;
            }
            self.direct.push(wire::empty(28630));
        }
        Ok(())
    }

    pub(super) fn answer_invitation(&mut self, entry_id: u64, accept: bool) -> Result<()> {
        let invitation = self.state
            .inbox
            .get(&self.player)
            .and_then(|v| {
                v.iter()
                    .find(|e| e.id == entry_id && e.kind == InboxKind::Invitation)
            })
            .cloned()
            .context("unknown invitation")?;
        if accept {
            ensure!(
                join_error(
                    &self.state,
                    self.player,
                    invitation.neighborhood,
                    self.actor.level,
                    self.now,
                    None
                )
                .is_none(),
                "invitee no longer eligible"
            );
            add_member(
                &mut self.state,
                invitation.neighborhood,
                self.player,
                self.actor.clone(),
                None,
                false,
                &mut self.deliveries,
            )?;
        } else {
            self.state
                .inbox
                .get_mut(&self.player)
                .unwrap()
                .retain(|e| e.id != entry_id);
        }
        Ok(())
    }

    pub(super) fn edit(&mut self, mut settings: Settings) -> Result<()> {
        let group = group_for(&self.state, self.player)?;
        settings.name = self.state.groups[&group].settings.name.clone();
        ensure!(settings.valid(), "invalid neighborhood settings");
        ensure!(
            crate::replay::valid_neighborhood_badge(settings.badge),
            "invalid neighborhood badge"
        );
        let manager = self.state.groups[&group].members[&self.player].clone();
        ensure!(manager.manage(), "no permission to edit");
        let n = self.state.groups.get_mut(&group).unwrap();
        n.settings = settings;
        notify_group(&mut self.deliveries, n, &self.state.player_social.derby);
        self.direct.push(wire::value(21876, 0));
        let members: Vec<_> = n
            .members
            .keys()
            .copied()
            .filter(|&id| id != self.player)
            .collect();
        for id in members {
            inbox_entry(
                &mut self.state,
                group,
                self.player,
                &manager,
                InboxKind::Settings,
                id,
                &mut self.deliveries,
            )?;
        }
        Ok(())
    }

    pub(super) fn change_role(&mut self, role: u32, target: u64) -> Result<()> {
        let group = group_for(&self.state, self.player)?;
        let n = &self.state.groups[&group];
        let manager = n.members[&self.player].clone();
        let target_member = n
            .members
            .get(&target)
            .context("target not in neighborhood")?
            .clone();
        ensure!(
            manager.manage() && self.player != target && (1..=4).contains(&role),
            "invalid role change"
        );
        ensure!(
            rank(manager.role) > rank(target_member.role)
                && (manager.role == LEADER || rank(role) < rank(manager.role)),
            "role change not permitted"
        );
        if role != target_member.role {
            let n = self.state.groups.get_mut(&group).unwrap();
            if role == LEADER {
                n.members.get_mut(&self.player).unwrap().role = COLEADER;
            }
            n.members.get_mut(&target).unwrap().role = role;
            let kind = if rank(role) > rank(target_member.role) {
                5
            } else {
                6
            };
            let e = event(
                &mut self.state,
                group,
                target,
                &target_member,
                kind,
                self.player,
                manager.name.clone(),
            )?;
            let transfer = if role == LEADER {
                Some(event(
                    &mut self.state,
                    group,
                    self.player,
                    &manager,
                    6,
                    target,
                    target_member.name.clone(),
                )?)
            } else {
                None
            };
            let n = &self.state.groups[&group];
            notify_group(&mut self.deliveries, n, &self.state.player_social.derby);
            notify_entry(&mut self.deliveries, n, &e);
            if let Some(e) = transfer {
                notify_entry(&mut self.deliveries, n, &e);
            }
        }
        Ok(())
    }

    pub(super) fn leave(&mut self) -> Result<()> {
        let group = group_for(&self.state, self.player)?;
        leave_member(&mut self.state, group, self.player, None, self.now, &mut self.deliveries)?;
        Ok(())
    }

    pub(super) fn kick(&mut self, target: u64) -> Result<()> {
        let group = group_for(&self.state, self.player)?;
        let n = &self.state.groups[&group];
        let manager = n.members[&self.player].clone();
        let victim = n
            .members
            .get(&target)
            .context("target not in neighborhood")?;
        ensure!(
            manager.manage() && rank(manager.role) > rank(victim.role),
            "kick not permitted"
        );
        leave_member(
            &mut self.state,
            group,
            target,
            Some((self.player, manager)),
            self.now,
            &mut self.deliveries,
        )?;
        Ok(())
    }
}
