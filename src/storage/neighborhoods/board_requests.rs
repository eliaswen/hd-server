//! Neighborhood search, chat, notices, reports and the request board.
use super::{membership::*, requests::Transaction};
use crate::{game::neighborhood::*, protocol::neighborhood as wire};
use anyhow::{Result, ensure};

impl Transaction<'_> {
    pub(super) fn search(&mut self, query: String, filters: wire::SearchFilters) -> Result<()> {
        let query = query.to_lowercase();
        let groups: Vec<_> = self.state
            .groups
            .values()
            .filter(|n| {
                let s = &n.settings;
                s.name.to_lowercase().contains(&query)
                    && (filters.kind == -1 || filters.kind == s.kind as i32)
                    && filters.league == -1 // Groups have no modeled derby league.
                    && (filters.language == -1 || filters.language == crate::replay::neighborhood_language(&s.language))
                    && s.tags & filters.tags == filters.tags
            })
            .take(100)
            .collect();
        self.direct.push(wire::search(&groups, false));
        Ok(())
    }

    pub(super) fn recommend(&mut self, friends: Vec<u64>, language: String) -> Result<()> {
        let language = language.to_lowercase();
        let friends: std::collections::BTreeSet<_> = friends.into_iter().collect();
        let mut groups: Vec<_> = self.state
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
        self.direct.push(wire::search(&groups, true));
        Ok(())
    }

    pub(super) fn post(&mut self, text: String, notice: bool) -> Result<()> {
        let group = group_for(&self.state, self.player)?;
        let n = &self.state.groups[&group];
        let sender = n.members[&self.player].clone();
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
                self.direct.push(wire::post_result(None, self.player));
            } else {
                let e = append_entry(
                    &mut self.state,
                    group,
                    self.player,
                    &sender,
                    StreamKind::Notice(text),
                )?;
                self.direct.push(wire::post_result(Some(&e), self.player));
                notify_entry(&mut self.deliveries, &self.state.groups[&group], &e);
            }
        } else {
            let e =
                append_entry(&mut self.state, group, self.player, &sender, StreamKind::Chat(text))?;
            notify_entry(&mut self.deliveries, &self.state.groups[&group], &e);
        }
        Ok(())
    }

    pub(super) fn delete_notice(&mut self, entry: u64) -> Result<()> {
        let group = group_for(&self.state, self.player)?;
        let n = self.state.groups.get_mut(&group).unwrap();
        ensure!(
            n.members[&self.player].manage(),
            "no permission to delete notices"
        );
        n.stream
            .retain(|e| e.id != entry || !matches!(e.kind, StreamKind::Notice(_)));
        Ok(())
    }

    pub(super) fn mark_seen(&mut self, ids: Vec<u64>) -> Result<()> {
        let group = group_for(&self.state, self.player)?;
        let n = self.state.groups.get_mut(&group).unwrap();
        let can_see_requests = n.members[&self.player].invite();
        for entry in &mut n.stream {
            if ids.contains(&entry.id)
                && (can_see_requests || !matches!(entry.kind, StreamKind::Request(_)))
            {
                entry.seen.insert(self.player);
            }
        }
        Ok(())
    }

    pub(super) fn report(&mut self, target: u64, entry: u64, reason: u32) -> Result<()> {
        let group = group_for(&self.state, self.player)?;
        let n = &self.state.groups[&group];
        ensure!(
            target != self.player
                && (reason == 1 && n.members.contains_key(&target)
                    || reason == 2
                        && n.stream.iter().any(|e| e.id == entry
                            && e.author == target
                            && matches!(e.kind, StreamKind::Notice(_)))),
            "invalid neighborhood report"
        );
        let report = Report {
            reporter: self.player,
            target,
            entry: if reason == 1 { 0 } else { entry },
            reason,
        };
        let duplicate = self.state.reports.iter().any(|old| {
            old.reporter == self.player && old.target == target && old.reason == reason
                && (reason == 1 || old.entry == entry)
        });
        if !duplicate {
            const DAILY_LIMIT: u32 = 10;
            let day = self.now / 86_400_000;
            self.state.player_social.report_limits.retain(|_, (date, _)| *date == day);
            let (_, count) = self.state.player_social.report_limits.entry(self.player).or_insert((day, 0));
            if *count >= DAILY_LIMIT {
                self.direct.push(wire::report_result(2));
                return Ok(());
            }
            *count += 1;
            self.state.reports.push(report);
        }
        self.direct.push(wire::report_result(match (reason, duplicate) {
            (1, false) => 1,
            (1, true) => 3,
            (2, false) => 4,
            _ => 5,
        }));
        Ok(())
    }

    pub(super) fn request_board(&mut self, donate: bool) -> Result<()> {
        if donate {
            tracing::debug!(
                player = self.player,
                "neighborhood donation settlement remains unidentified"
            );
        }
        ensure!(
            self.membership.is_some() && self.actor.level >= 12,
            "request board locked"
        );
        // Post/collect command semantics are unresolved. Empty list is
        // the known valid reply; never debit goods for an unknown order.
        self.direct.push(wire::value(29318, 0));
        Ok(())
    }
}
