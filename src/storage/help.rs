use super::{Store, model::Farm};
use crate::{
    game::home::{DIAMONDS, FREE_CASH},
    net::session::Outgoing,
    protocol::stream::{Reader, Writer},
    replay::{self, help},
};
use anyhow::Result;
use std::sync::{Arc, Weak};

pub(crate) struct BoatRequest {
    diamonds: bool,
    item: u32,
    amount: u32,
    index: usize,
}

impl BoatRequest {
    pub(crate) fn decode(body: &[u8]) -> Result<Self> {
        let mut r = Reader::new(body);
        let request = Self {
            diamonds: r.bool()?, item: r.vint()?, amount: r.vint()?, index: r.vint()? as usize,
        };
        r.finish()?;
        Ok(request)
    }
}

enum Fill {
    Boat { request: BoatRequest, seed: serde_json::Value, rewards: help::BoatRewards, price: u32 },
    Truck { slot: usize, hid: i32, goods: Vec<(u32, u32)>, rewards: Vec<(u32, u32)> },
}

pub(crate) struct FarmHelp {
    helper: u64,
    owner: u64,
    key: (u64, u32, i64),
    fill: Fill,
    pub(crate) command: Outgoing,
}

fn outgoing(kind: u16, writer: Writer) -> Outgoing {
    Outgoing { msg_type: kind, body: writer.into_bytes(), corrupt: false }
}

fn boat_response(request: &BoatRequest, owner: u64, helper: u64, code: u32, rewards: Option<help::BoatRewards>, price: u32) -> Outgoing {
    let mut w = Writer::new();
    if helper == 0 { w.u8(2); } else { w.bool(true).long(helper).bool(true); }
    w.long(owner).vint(request.item).vint(request.amount).vint(request.index as u32)
        .vint(rewards.map_or(0, |r| r.coins)).vint(rewards.map_or(0, |r| r.xp)).vint(price)
        .vint(rewards.map_or(0, |r| r.coin_bonus)).vint(rewards.map_or(0, |r| r.xp_bonus))
        .vint(0).vint(0).vint(code);
    outgoing(28004, w)
}

fn truck_command(kind: u32, owner: u64, helper: u64, hid: i32, goods: &[(u32, u32)], rewards: &[(u32, u32)], id: u32) -> Outgoing {
    let mut w = Writer::new();
    w.vint(kind).long(owner).long(helper).signed_vint(hid);
    for list in [goods, rewards] {
        w.vint(list.len() as u32);
        for &(item, count) in list { w.vint(item).vint(count); }
    }
    w.vint(id).vint(0);
    outgoing(28430, w)
}

impl Store {
    pub(crate) fn request_boat_help(&self, helper: u64, owner: u64, request: BoatRequest) -> Result<(Option<Arc<FarmHelp>>, Option<Outgoing>)> {
        let backend = self.lock()?;
        let owner_home = backend.load_home(owner)?;
        let mut helper_home = backend.load_home(helper)?;
        let fail = |code, who| boat_response(&request, owner, who, code, None, 0);
        let key = (owner, 304, request.index as i64);
        let mut reservations = self.reservations.lock().unwrap();
        reservations.help.retain(|_, entry| entry.strong_count() > 0);
        if let Some(held) = reservations.help.get(&key).and_then(Weak::upgrade) {
            return Ok((None, (held.helper != helper).then(|| fail(3, held.helper))));
        }
        let Some(record) = help::boat_record(&owner_home, request.index) else {
            return Ok((None, Some(fail(1, 0))));
        };
        let Some(boat) = help::object(&owner_home, 5800000) else {
            return Ok((None, Some(fail(1, 0))));
        };
        let crate_ = &boat["boat_order"]["crate_array"][request.index];
        if let Some(who) = record.get(2).and_then(help::account_id) {
            return Ok((None, Some(fail(3, who))));
        }
        let groups = backend.load_neighborhoods()?;
        let same_group = groups.membership_id(owner).is_some_and(|group| groups.membership_id(helper) == Some(group));
        if owner == helper || boat["State"] != 4 || crate_["completed"] == true
            || request.item == 0 || request.amount == 0
            || crate_["data_global_id"] != request.item || crate_["amount"] != request.amount
            || (record[1] == 2 && !same_group)
            || replay::market::item_unlocked(&helper_home, request.item).is_err()
        {
            return Ok((None, Some(fail(1, 0))));
        }
        let (coins, xp, unit) = help::boat_price(request.item, request.amount)?;
        let rewards = help::boat_rewards(&owner_home, coins, xp)?;
        let held = helper_home.avatar_stats.get(&request.item).copied().unwrap_or(0);
        let price = request.amount.saturating_sub(held).saturating_mul(unit);
        if price > 0 && !request.diamonds {
            return Ok((None, Some(fail(1, 0))));
        }
        if price > helper_home.avatar_stats.get(&DIAMONDS).copied().unwrap_or(0) {
            return Ok((None, Some(fail(4, helper))));
        }
        if help::pay_boat(&mut helper_home, request.item, request.amount, rewards, request.diamonds.then_some(price)).is_err() {
            return Ok((None, Some(fail(2, 0))));
        }
        let mut w = Writer::new();
        w.vint(304).bool(true).long(helper).bool(true).long(owner)
            .vint(request.item).vint(request.amount).vint(request.index as u32)
            .vint(coins).vint(xp).vint(price).vint(rewards.coin_bonus).vint(rewards.xp_bonus).vint(0)
            .bool(request.diamonds).vint(reservations.command_id()).vint(0);
        let response = boat_response(&request, owner, helper, 0, Some(rewards), price);
        let seed = boat["boat_order"]["RandomSeed"].clone();
        let pending = Arc::new(FarmHelp {
            helper, owner, key, command: outgoing(28430, w),
            fill: Fill::Boat { request, seed, rewards, price },
        });
        reservations.help.insert(key, Arc::downgrade(&pending));
        Ok((Some(pending), Some(response)))
    }

    pub(crate) fn request_truck_help(&self, helper: u64, owner: u64, slot: usize, hid: i32) -> Result<(Option<Arc<FarmHelp>>, Option<Outgoing>)> {
        let backend = self.lock()?;
        let owner_home = backend.load_home(owner)?;
        let mut helper_home = backend.load_home(helper)?;
        let order = help::truck_records(&owner_home).find(|(index, order)| *index == slot && order["HID"] == hid);
        let groups = backend.load_neighborhoods()?;
        let same_group = groups.membership_id(owner).is_some_and(|group| groups.membership_id(helper) == Some(group));
        let key = (owner, 262, i64::from(hid));
        let mut reservations = self.reservations.lock().unwrap();
        reservations.help.retain(|_, entry| entry.strong_count() > 0);
        if let Some(pending) = reservations.help.get(&key).and_then(Weak::upgrade)
            && pending.helper == helper
        {
            return Ok((None, None));
        }
        if let Some((_, order)) = order
            && helper != owner && !reservations.help.contains_key(&key)
            && help::account_id(&order["ReviverAvatarId"]).is_none()
            && (order["HRD"] == 1 || (order["HRD"] == 2 && same_group))
        {
            let goods = help::order_goods(order)?;
            let amount = |key| order[key].as_u64().unwrap_or(0) as u32;
            let order_rewards = help::boat_rewards(&owner_home, amount("Cash"), amount("Exp"))?;
            let mut rewards = vec![
                (FREE_CASH, order_rewards.coins.saturating_add(order_rewards.coin_bonus)),
                (1900003, order_rewards.xp.saturating_add(order_rewards.xp_bonus)),
            ];
            if let Some(voucher) = replay::orders::voucher_item(amount("Voucher")) { rewards.push((voucher, 1)); }
            if order["BonusRewardEnabled"] == true { rewards.push((amount("BonusGlobalID"), amount("BonusCount"))); }
            rewards.retain(|&(item, count)| item > 0 && count > 0);
            if goods.iter().all(|&(item, _)| replay::market::item_unlocked(&helper_home, item).is_ok())
                && help::pay_truck(&mut helper_home, &goods, &rewards).is_ok()
            {
                let pending = Arc::new(FarmHelp {
                    helper, owner, key,
                    command: truck_command(262, owner, helper, hid, &goods, &rewards, reservations.command_id()),
                    fill: Fill::Truck { slot, hid, goods, rewards },
                });
                reservations.help.insert(key, Arc::downgrade(&pending));
                return Ok((Some(pending), None));
            }
        }
        let response = help::truck_publish(owner, &owner_home, reservations.command_id());
        Ok((None, Some(outgoing(28430, response))))
    }

    pub(crate) fn complete_help(&self, pending: &Arc<FarmHelp>) -> Result<()> {
        let mut backend = self.lock()?;
        let mut reservations = self.reservations.lock().unwrap();
        let current = reservations.help.get(&pending.key).and_then(Weak::upgrade);
        if !current.is_some_and(|current| Arc::ptr_eq(&current, pending)) {
            return Ok(());
        }
        let mut helper = backend.load_home(pending.helper)?;
        let mut owner = backend.load_home(pending.owner)?;
        let notifications = match &pending.fill {
            Fill::Boat { request, seed, rewards, price } => {
                let scope = if help::object(&owner, 5800000).is_some_and(|boat| boat["boat_order"]["RandomSeed"] == *seed) {
                    help::boat_fill(&mut owner, request.index, request.item, request.amount, pending.helper)
                } else { None };
                help::pay_boat(&mut helper, request.item, request.amount, *rewards, request.diamonds.then_some(*price))?;
                scope.map(|scope| {
                    let mut own = Writer::new();
                    own.vint(scope).vint(request.index as u32).long(pending.owner).long(pending.helper);
                    let mut visit = Writer::new();
                    visit.vint(scope).vint(request.index as u32).long(pending.helper).long(pending.owner);
                    (outgoing(22666, own), outgoing(27491, visit), 0)
                })
            }
            Fill::Truck { slot, hid, goods, rewards } => {
                help::pay_truck(&mut helper, goods, rewards)?;
                help::truck_fill(&mut owner, *slot, *hid, pending.helper).then(|| {
                    let own = truck_command(261, pending.owner, pending.helper, *hid, goods, rewards, reservations.command_id());
                    let visit = truck_command(262, pending.owner, pending.helper, *hid, goods, rewards, reservations.command_id());
                    (own, visit, pending.helper)
                })
            }
        };
        drop(reservations);
        let previous = backend.load_neighborhoods()?;
        let mut next = previous.clone();
        let now = replay::now_ms() / 1000;
        let mut derby_help = None;
        let mut derby_update = None;
        if notifications.is_some() {
            if matches!(pending.fill, Fill::Boat { .. }) {
                derby_help = self.queue_derby_help(&next, &mut helper, pending.helper)?;
            } else if next.membership(pending.helper).is_some() {
                derby_update = Some(self.derby_turn(&**backend, &mut next, pending.helper, &mut helper,
                    vec![crate::game::derby::Event::Progress { kind: 9, item: None, count: 1 }], Vec::new(), now)?);
            }
        }
        helper.validate()?;
        owner.validate()?;
        let social = (next != previous).then_some((&previous, &next));
        backend.save_farm_pair_with_social(
            (pending.helper, &Farm::from_home(helper)?), (pending.owner, &Farm::from_home(owner)?), social,
        )?;
        self.reservations.lock().unwrap().help.remove(&pending.key);
        if let Some(out) = derby_help {
            self.neighborhood_hub.lock().unwrap().send(pending.helper, out);
        }
        if let Some(update) = derby_update {
            self.deliver_derby(&next, update, now);
        }
        if let Some((own, visit, except)) = notifications {
            let mut hub = self.neighborhood_hub.lock().unwrap();
            hub.send_farm_owner(pending.owner, own);
            hub.send_to_farm(pending.owner, true, except, visit);
        }
        Ok(())
    }

    pub(crate) fn revive_tree(&self, owner: u64, helper: u64, hid: i32) -> Result<bool> {
        use crate::protocol::messages::{FruitTreeReviveStarted, FruitTreeRevived};

        if owner == helper {
            return Ok(false);
        }
        let mut backend = self.lock()?;
        let mut owner_home = backend.load_home(owner)?;
        let mut helper_home = backend.load_home(helper)?;
        if !replay::fruit_trees::revive_saved_tree(&mut owner_home, &mut helper_home, hid, helper)? {
            return Ok(false);
        }
        backend.save_farm_pair(
            (owner, &Farm::from_home(owner_home)?),
            (helper, &Farm::from_home(helper_home)?),
        )?;
        let mut hub = self.neighborhood_hub.lock().unwrap();
        hub.send_farm_owner(owner, Outgoing::new(&FruitTreeReviveStarted { help_id: hid, owner, helper }));
        hub.send_to_farm(owner, true, helper, Outgoing::new(&FruitTreeRevived { help_id: hid, helper, owner }));
        Ok(true)
    }

    pub(super) fn publish_help_changes(&self, owner: u64, before: &crate::game::home::HomeData, after: &crate::game::home::HomeData) {
        use serde_json::Value;
        let mut notices = Vec::new();
        let records = |home: &crate::game::home::HomeData| home.replay_state["BoatHelp"].as_array().cloned().unwrap_or_default();
        let old_boat = records(before);
        let new_boat = records(after);
        for row in &new_boat {
            let index = row[0].as_u64().unwrap_or(0) as u32;
            let scope = row[1].as_u64().unwrap_or(0) as u32;
            let old = old_boat.iter().find(|old| old[0] == index);
            if old.is_none() {
                let mut writer = Writer::new();
                writer.vint(index).vint(scope).vint(0).vint(0).long(owner);
                notices.push(outgoing(26742, writer));
            }
            if row.get(2).and_then(help::account_id) == Some(owner)
                && old.and_then(|row| row.get(2)).and_then(help::account_id) != Some(owner)
            {
                let mut writer = Writer::new();
                writer.vint(scope).vint(index).long(owner).long(owner);
                notices.push(outgoing(27491, writer));
            }
        }
        if help::object(before, 5800000).is_some_and(|boat| boat["State"] == 4)
            && help::object(after, 5800000).is_some_and(|boat| boat["State"] != 4)
        {
            let mut writer = Writer::new();
            writer.long(owner);
            notices.push(outgoing(20599, writer));
        }
        let truck = |home: &crate::game::home::HomeData| {
            help::truck_records(home).map(|(slot, order)| (slot, order.clone())).collect::<Vec<(usize, Value)>>()
        };
        if truck(before) != truck(after) {
            let id = self.reservations.lock().unwrap().command_id();
            notices.push(outgoing(28430, help::truck_publish(owner, after, id)));
        }
        let mut hub = self.neighborhood_hub.lock().unwrap();
        for notice in notices {
            hub.send_to_farm(owner, true, 0, notice);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn help_reservations_release_and_settle_each_action_once() {
        let (store, dir) = crate::storage::test_store("farm-help");
        let account = Writer::new().long(0).string("").clone().into_bytes();
        let owner = store.login(&account).unwrap().id;
        let helper = store.login(&account).unwrap().id;
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.insert(1900002, 45);
        home.c["Objects"].as_array_mut().unwrap().extend([
            json!({"ID":5800000,"X":0,"Y":0,"State":4,"StayTime":10000,
                "boat_order":{"RandomSeed":42,"crate_array":[{"data_global_id":400001,"amount":3,"completed":false}]}}),
            json!({"ID":3200000,"Orders":[{"HID":11,"HRD":1,"Cash":12,"Exp":3,"Datas":[400001],"Amounts":[2]}]})
        ]);
        home.replay_state["BoatHelp"] = json!([[0,1]]);
        store.replace_home(owner, home.clone()).unwrap();
        let mut peer = crate::game::starter::new_home().unwrap();
        peer.avatar_stats.extend([(1900002, 45), (400001, 10)]);
        store.replace_home(helper, peer.clone()).unwrap();
        let request = || BoatRequest { diamonds: false, item: 400001, amount: 3, index: 0 };
        let request_boat = || store.request_boat_help(helper, owner, request()).unwrap().0.unwrap();
        drop(request_boat()); // A disconnected session loses its only reservation reference.
        let boat = request_boat();
        assert_eq!(store.home(helper).unwrap().avatar_stats, peer.avatar_stats);
        assert!(store.request_boat_help(helper, owner, request()).unwrap().0.is_none());
        let turn = Writer::new().vint(1).vint(0).vint(1).raw(&boat.command.body).clone().into_bytes();
        assert_eq!(crate::protocol::messages::EndClientTurn::parse(&turn).unwrap().decoded[0].command_type(), 304);

        store.complete_help(&boat).unwrap();
        let after_boat = store.home(helper).unwrap();
        store.complete_help(&boat).unwrap();
        assert_eq!(store.home(helper).unwrap(), after_boat);
        assert_eq!(after_boat.avatar_stats[&400001], 7);
        let owner_after_boat = store.home(owner).unwrap();
        assert_eq!(help::boat_record(&owner_after_boat, 0).unwrap()[2], help::account_json(helper));
        assert_eq!(owner_after_boat.avatar_stats, home.avatar_stats);

        let truck = store.request_truck_help(helper, owner, 0, 11).unwrap().0.unwrap();
        let turn = Writer::new().vint(2).vint(0).vint(1).raw(&truck.command.body).clone().into_bytes();
        assert_eq!(crate::protocol::messages::EndClientTurn::parse(&turn).unwrap().decoded[0].command_type(), 262);
        store.complete_help(&truck).unwrap();
        let after_truck = store.home(helper).unwrap();
        store.complete_help(&truck).unwrap();
        assert_eq!(store.home(helper).unwrap(), after_truck);
        assert_eq!(after_truck.avatar_stats[&400001], 5);
        assert_eq!(after_truck.avatar_stats[&1900000], after_boat.avatar_stats[&1900000] + 12);
        let owner_after_truck = store.home(owner).unwrap();
        let publication = help::truck_publish(owner, &owner_after_truck, 17).into_bytes();
        let turn = Writer::new().vint(3).vint(0).vint(1).raw(&publication).clone().into_bytes();
        let parsed = crate::protocol::messages::EndClientTurn::parse(&turn).unwrap();
        assert_eq!(parsed.decoded[0].command_type(), 263);
        assert!(parsed.raw_remainder.is_empty());
        assert_eq!(owner_after_truck.message().truck_help[0].0, Some(helper));
        assert_eq!(owner_after_truck.avatar_stats, home.avatar_stats);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
