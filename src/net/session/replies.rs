//! Configured request/reply rules, including Greg's farm.
use super::*;
use crate::protocol::messages::{AiHomeData, AiTownData};

impl Session<'_> {
    pub(super) fn has_reply_rule(&self, trigger: u16) -> bool {
        self.config.replies.iter().any(|(kind, _)| *kind == trigger)
    }

    pub(super) fn configured_replies(&mut self, trigger: u16, step: &mut Step) -> Result<()> {
        let config = self.config;
        let repeat = config.repeat_triggers.contains(&trigger);
        for out in config.replies.iter().filter(|(kind, _)| *kind == trigger).flat_map(|(_, outs)| outs) {
            let State::Established { replied_types, .. } = &mut self.state else {
                bail!("configured reply before login");
            };
            if replied_types.insert(out.msg_type) || repeat {
                tracing::debug!(trigger=%catalogue::label(trigger),response=%catalogue::label(out.msg_type),repeat,"configured request/reply rule matched");
                if out.msg_type == AiHomeData::TYPE {
                    let visit = self.greg_visit(out)?;
                    self.reply(step, &visit)?;
                } else if out.msg_type == AiTownData::TYPE {
                    let visit = self.greg_town_visit(out)?;
                    // The town takes the farm's place on the client, so the
                    // return home has to load the farm again.
                    self.own_world_replaced = true;
                    step.clear_deferred = true;
                    self.reply(step, &visit)?;
                } else {
                    self.reply(step, out)?;
                }
            } else {
                tracing::debug!(trigger=%catalogue::label(trigger),response=%catalogue::label(out.msg_type),"once-only reply already sent; suppressing duplicate response");
            }
        }
        Ok(())
    }

    /// Greg's configured farm with the visiting player's current avatar.
    fn greg_visit(&mut self, out: &Outgoing) -> Result<Outgoing> {
        let mut visit = AiHomeData::from_bytes(&out.body)?;
        let player = if !self.config.account_home {
            self.configured_player()?
        } else if let Some((store, account_id)) = self.signed_in() {
            Some(self.greg_visitor(store, account_id, &visit.home.blobs[2])?)
        } else {
            None
        };
        if let Some(mut player) = player {
            player.blobs = visit.home.blobs;
            visit.home = player;
        }
        let mut reply = Outgoing::new(&visit);
        reply.corrupt = out.corrupt;
        Ok(reply)
    }

    /// Greg's town with the visiting player's current avatar.
    fn greg_town_visit(&mut self, out: &Outgoing) -> Result<Outgoing> {
        let mut visit = AiTownData::from_bytes(&out.body)?;
        let player = if !self.config.account_home {
            self.configured_player()?
        } else if let Some((store, account_id)) = self.signed_in() {
            let home = prepare_own_home(store.home_for_delivery(account_id)?)?;
            Some(self.visiting_avatar(store, account_id, home.message())?)
        } else {
            None
        };
        if let Some(mut player) = player {
            player.blobs = visit.home.blobs;
            visit.home = player;
        }
        let mut reply = Outgoing::new(&visit);
        reply.corrupt = out.corrupt;
        Ok(reply)
    }

    /// The configured own-farm avatar, used without account farms.
    fn configured_player(&self) -> Result<Option<OwnHomeData>> {
        self.config
            .after_ready
            .iter()
            .find(|reply| reply.msg_type == OwnHomeData::TYPE)
            .map(|reply| OwnHomeData::from_bytes(&reply.body))
            .transpose()
    }

    /// `home` as the avatar of the player who visits another area.
    pub(super) fn visiting_avatar(&self, store: &Store, account_id: u64, home: OwnHomeData) -> Result<OwnHomeData> {
        let mut player = self.config.progress.apply(home)?;
        player.account_id = self.client_account_id(account_id);
        player.second_id = player.account_id;
        player.neighborhood = store.neighborhood_avatar(account_id)?;
        Ok(player)
    }

    /// The account's avatar for a Greg visit; also starts replaying his shop.
    fn greg_visitor(&mut self, store: &Store, account_id: u64, farm: &serde_json::Value) -> Result<OwnHomeData> {
        let home = prepare_own_home(store.greg_visit_home(account_id, crate::replay::now_ms())?)?;
        let original = home.message();
        let player = self.visiting_avatar(store, account_id, original.clone())?;
        if (home.command_replay || self.config.replay_commands)
            && player.avatar_stats == original.avatar_stats
            && player.unlocked == original.unlocked
            && player.fields_unlocked == original.fields_unlocked
        {
            match Replay::for_greg(&player, farm.clone()) {
                Ok(replay) => self.greg_replay = Some(replay),
                Err(error) => tracing::warn!(%error, "Greg stock reconstruction unavailable; visit purchases will only be captured"),
            }
        }
        Ok(player)
    }
}

pub(super) fn prepare_own_home(home: crate::game::home::HomeData) -> Result<crate::game::home::HomeData> {
    crate::replay::orders::prepare(crate::replay::elapsed_home(home, crate::replay::now_ms()))
}
