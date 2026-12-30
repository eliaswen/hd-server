//! Visits to other players' farms (18485).
use super::*;
use crate::{
    game::home::HomeData,
    protocol::messages::{OtherHomeData, VisitPlayer},
};

/// What a visit request led to.
pub(super) enum VisitOutcome {
    /// A farm was sent; nothing is left to do.
    Answered,
    /// The target has no farm to show; send the own farm again.
    ReturnHome,
    /// Only the mode changes; configured replies may still apply.
    ModeOnly,
}

impl Session<'_> {
    pub(super) fn visit_player(&mut self, body: &[u8], step: &mut Step) -> Result<VisitOutcome> {
        let visit = VisitPlayer::from_bytes(body)?;
        let target = visit.target_account_id;
        tracing::info!(
            selector = visit.selector,
            target_account_id = target,
            "client requested a player-farm visit"
        );
        if self.config.dev_friends
            && let Some(action) = crate::game::dev_friends::action(target)
        {
            self.development_action(action, step)?;
            return Ok(VisitOutcome::Answered);
        }
        if self.config.account_home
            && !self.has_reply_rule(18485)
            && let Some((store, account_id)) = self.signed_in()
        {
            if target != account_id && store.contains(target)? {
                let home = store.home_for_delivery(target)?;
                if home.c.as_object().is_some_and(|farm| !farm.is_empty()) {
                    self.send_visited_farm(store, account_id, target, home, step)?;
                    return Ok(VisitOutcome::Answered);
                }
            }
            return Ok(VisitOutcome::ReturnHome);
        }
        Ok(VisitOutcome::ModeOnly)
    }

    /// Visiting a development friend changes the own farm and reloads it.
    fn development_action(
        &mut self,
        action: crate::game::dev_friends::Action,
        step: &mut Step,
    ) -> Result<()> {
        let (store, account_id) = self
            .signed_in()
            .context("development friends require a signed-in persistent account")?;
        store.development_action(account_id, action)?;
        let home = store.home_for_delivery(account_id)?;
        // Development actions refresh the authoritative
        // home immediately using this connection's cipher.
        let message = self.own_home_message(store, account_id, home.message())?;
        self.replay = if home.command_replay || self.config.replay_commands {
            Some(self.own_replay(&home, account_id)?)
        } else {
            None
        };
        self.away_replay = None;
        self.greg_replay = None;
        self.player_visit = None;
        self.own_world_replaced = false;
        self.pending_purchases.clear();
        self.pending_help.clear();
        self.mode = Some(1);
        if let State::Established { ready_handled, .. } = &mut self.state {
            *ready_handled = true;
        }
        step.clear_deferred = true;
        step.account_home_delivered = self.config.account_home;
        log_home_delivery(account_id, &home, &message, self.replay.is_some(), false);
        self.reply(step, &Outgoing::new(&message))
    }

    /// The town uses the farm avatar codecs but never its map or replay. The
    /// own town comes with the replay that saves what the player does there.
    pub(super) fn town_snapshot(&self, target: Option<u64>) -> Result<Option<(Outgoing, Option<Replay>)>> {
        use super::outgoing::AreaSnapshot;
        use serde_json::json;
        if !self.config.account_home { return Ok(None); }
        let Some((store, id)) = self.signed_in() else { return Ok(None); };
        if target == Some(id) { return Ok(None); }
        let Some(home) = store.town_for_delivery(target.unwrap_or(id), target.is_none())? else {
            return Ok(None);
        };
        let town = home.a.pointer("/AvatarDataObjects/Town").cloned().unwrap_or_else(|| json!([]));
        let common = home.a.pointer("/AvatarDataObjects/Common").cloned().unwrap_or_else(|| json!({}));
        let map = home.replay_state[crate::replay::town::DOCUMENT].clone();
        let mut replay = None;
        let (kind, body) = if let Some(target) = target {
            let player = store.home_for_delivery(id)?;
            let visitor_common = player.a.pointer("/AvatarDataObjects/Common").cloned().unwrap_or_else(|| json!({}));
            let visit = OtherHomeData {
                owner: visit_owner(store, target, &home)?,
                visitor: self.visiting_avatar(store, id, player.message())?,
                blobs: [json!({"AvatarDataObjects":{"Town":town,"Common":visitor_common}}),
                        json!({"AvatarDataObjects":{"Common":common}}), map],
            };
            (AreaSnapshot::OtherTown, visit.to_bytes())
        } else {
            replay = Some(Replay::new_town(&home)?.for_account(self.client_account_id(id)));
            let mut player = self.visiting_avatar(store, id, home.message())?;
            player.blobs = [json!({"AvatarDataObjects":{"Town":town,"Common":common}}), json!({}), map];
            (AreaSnapshot::OwnTown, player.to_bytes())
        };
        Ok(Some((Outgoing { msg_type: kind as u16, body, corrupt: false }, replay)))
    }

    fn send_visited_farm(
        &mut self,
        store: &Store,
        account_id: u64,
        target: u64,
        mut home: HomeData,
        step: &mut Step,
    ) -> Result<()> {
        let player_home = store.home_for_delivery(account_id)?;
        let owner = visit_owner(store, target, &home)?;
        let visitor = self.visiting_avatar(store, account_id, player_home.message())?;

        let (a, b) = visit_avatar_blobs(&home, &player_home);
        home.avatar_stats = visitor.avatar_stats.clone();
        let replay = Replay::for_player_visit(&home)?.for_account(self.client_account_id(account_id));
        let message = OtherHomeData {
            blobs: [a, b, home.c.clone()],
            owner,
            visitor,
        };
        self.pending_purchases.clear();
        self.pending_help.clear();
        self.player_visit = Some((target, home, replay));
        self.own_world_replaced = true;
        self.replay = None;
        self.away_replay = None;
        self.greg_replay = None;
        self.mode = Some(2);
        if let Some(social) = &self.social { social.watch_farm(Some(target)); }
        step.clear_deferred = true;
        self.reply(step, &Outgoing::new(&message))
    }
}

fn visit_owner(store: &Store, target: u64, home: &HomeData) -> Result<OwnHomeData> {
    let mut owner = home.message();
    if owner.farm_name.as_deref().is_none_or(str::is_empty) {
        owner.farm_name = Some("Farmer".into());
    }
    owner.account_id = target;
    owner.letters.clear();
    owner.second_id = target;
    owner.neighborhood = store.neighborhood_avatar(target)?;
    Ok(owner)
}

/// The first two blobs of a visit: the owner's data with the visitor's
/// `Common` avatar objects, and the owner's own `Common` objects.
fn visit_avatar_blobs(home: &HomeData, player_home: &HomeData) -> (serde_json::Value, serde_json::Value) {
    let mut a = home.a.clone();
    let mut b = serde_json::Value::Null;
    if let Some(common) = home.a.pointer("/AvatarDataObjects/Common") {
        b = serde_json::json!({"AvatarDataObjects":{"Common":common}});
    }
    if let Some(common) = player_home.a.pointer("/AvatarDataObjects/Common") {
        if !a["AvatarDataObjects"].is_object() {
            a["AvatarDataObjects"] = serde_json::json!({});
        }
        a["AvatarDataObjects"]["Common"] = common.clone();
    } else if let Some(data) = a["AvatarDataObjects"].as_object_mut() {
        data.remove("Common");
    }
    if a.as_object().is_some_and(|object| object.is_empty()) {
        a = serde_json::Value::Null;
    }
    (a, b)
}

pub(super) fn update_visit_stand(home: &mut crate::game::home::HomeData, out: &Outgoing) {
    if out.msg_type == RoadsideStandRefill::TYPE
        && let Ok(update) = RoadsideStandRefill::from_bytes(&out.body)
        && let Ok(index) = usize::try_from(update.stand)
        && index < 500
    {
        if index >= home.roadside_stands.len() {
            home.roadside_stands.resize(index + 1, Default::default());
        }
        home.roadside_stands[index] = crate::protocol::messages::RoadsideStand {
            item: update.item, quantity: update.quantity, price: update.price, ..Default::default()
        };
    } else if out.msg_type == RoadsideStandSold::TYPE
        && let Ok(update) = RoadsideStandSold::from_bytes(&out.body)
        && let Some(stand) = home.roadside_stands.get_mut(update.stand as usize)
    {
        stand.buyer = Some(update.buyer);
    }
}
