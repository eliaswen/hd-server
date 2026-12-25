use super::*;
use crate::{game::home::{DIAMONDS, FREE_CASH}, protocol::stream::Writer};

pub(crate) fn account_json(id: u64) -> Value {
    json!({"h":(id >> 32) as i32,"l":id as i32})
}

pub(crate) fn account_id(value: &Value) -> Option<u64> {
    let high = value["h"].as_i64()? as u32;
    let low = value["l"].as_i64()? as u32;
    let id = (u64::from(high) << 32) | u64::from(low);
    (id != 0).then_some(id)
}

pub(crate) fn boat_record(home: &HomeData, crate_index: usize) -> Option<&Value> {
    home.replay_state["BoatHelp"].as_array()?.iter().find(|row| row[0] == crate_index)
}

pub(crate) fn object(home: &HomeData, id: u32) -> Option<&Value> {
    home.c["Objects"].as_array()?.iter().find(|o| o["ID"] == id)
}

fn object_mut(home: &mut HomeData, id: u32) -> Option<&mut Value> {
    home.c["Objects"].as_array_mut()?.iter_mut().find(|o| o["ID"] == id)
}

pub(crate) fn boat_fill(home: &mut HomeData, index: usize, item: u32, amount: u32, helper: u64) -> Option<u32> {
    let scope = boat_record(home, index)?.get(1)?.as_u64()? as u32;
    if boat_record(home, index)?.get(2).and_then(account_id).is_some() {
        return None;
    }
    let boat = object_mut(home, 5800000)?;
    if boat["State"] != 4 {
        return None;
    }
    let crate_ = boat["boat_order"]["crate_array"].get_mut(index)?;
    if crate_["completed"] == true || crate_["data_global_id"] != item || crate_["amount"] != amount {
        return None;
    }
    crate_["completed"] = json!(true);
    let records = home.replay_state["BoatHelp"].as_array_mut()?;
    let record = records.iter_mut().find(|row| row[0] == index)?;
    record.as_array_mut()?.resize(3, Value::Null);
    record[2] = account_json(helper);
    Some(scope)
}

pub(crate) fn boat_price(item: u32, amount: u32) -> Result<(u32, u32, u32)> {
    let row = definition(item)?;
    let coins = number(row, "OrderPrice")?.checked_mul(amount).context("boat coin overflow")?;
    let xp = number(row, "OrderExp")?.checked_mul(amount).context("boat XP overflow")?;
    Ok((coins, xp, extended::purchases::buy_goods_unit_price(row)?))
}

#[derive(Clone, Copy)]
pub(crate) struct BoatRewards {
    pub coins: u32,
    pub xp: u32,
    pub coin_bonus: u32,
    pub xp_bonus: u32,
}

pub(crate) fn pay_boat(home: &mut HomeData, item: u32, amount: u32, rewards: BoatRewards, diamonds: Option<u32>) -> Result<()> {
    let held = home.avatar_stats.get(&item).copied().unwrap_or(0);
    if held < amount {
        remove(&mut home.avatar_stats, DIAMONDS, diamonds.context("insufficient goods for boat help")?)?;
    }
    remove(&mut home.avatar_stats, item, amount.min(held))?;
    let coins = rewards.coins.checked_add(rewards.coin_bonus).context("boat coin overflow")?;
    free_cash(home, coins)?;
    extended::bump(home, "CoinsEarnedFromBoatOrders", coins)?;
    award_xp(&mut home.avatar_stats, rewards.xp.checked_add(rewards.xp_bonus).context("boat XP overflow")?)?;
    extended::bump(home, "SocialBoatCount", 1)?;
    if feature_enabled("BoatLeaderboard", home)? {
        let value = number(definition(item)?, "Difficulty")?.saturating_mul(amount);
        extended::bump(home, "BoatHelpScore", (value.saturating_sub(1) / 45).clamp(1, 3))?;
    }
    Ok(())
}

pub(crate) fn boat_rewards(owner: &HomeData, coins: u32, xp: u32) -> Result<BoatRewards> {
    Ok(BoatRewards {
        coins,
        xp,
        coin_bonus: boosters::bonus(coins, boosters::percentage(owner, "MoreCash", None)?),
        xp_bonus: boosters::bonus(xp, boosters::percentage(owner, "MoreXP", None)?),
    })
}

pub(crate) fn order_goods(order: &Value) -> Result<Vec<(u32, u32)>> {
    let ids = order["Datas"].as_array().context("missing order goods")?;
    let amounts = order["Amounts"].as_array().context("missing order amounts")?;
    ensure!(!ids.is_empty() && ids.len() == amounts.len(), "invalid order goods");
    ids.iter().zip(amounts).map(|(id, count)| {
        let item = u32::try_from(id.as_u64().context("invalid item ID")?)?;
        let amount = u32::try_from(count.as_u64().context("invalid item count")?)?;
        ensure!(amount > 0, "empty order item");
        Ok((item, amount))
    }).collect()
}

pub(crate) fn pay_truck(home: &mut HomeData, goods: &[(u32, u32)], rewards: &[(u32, u32)]) -> Result<()> {
    for &(item, count) in goods {
        remove(&mut home.avatar_stats, item, count)?;
    }
    for &(item, count) in rewards {
        match item {
            FREE_CASH => free_cash(home, count)?,
            1900003 => award_home_xp(home, count)?,
            _ => grant(&mut home.avatar_stats, item, count)?,
        }
    }
    Ok(())
}

fn free_cash(home: &mut HomeData, coins: u32) -> Result<()> {
    let sum = home.avatar_stats.get(&FREE_CASH).copied().unwrap_or(0).checked_add(coins).context("coin overflow")?;
    ensure!(sum <= i32::MAX as u32, "free cash overflow");
    home.avatar_stats.insert(FREE_CASH, sum);
    home.roadside_saved_at_ms.get_or_insert(now_ms());
    Ok(())
}

pub(crate) fn truck_fill(home: &mut HomeData, slot: usize, hid: i32, helper: u64) -> bool {
    if let Some(board) = object_mut(home, 3200000)
        && let Some(order) = board["Orders"].get_mut(slot)
        && order["HID"] == hid
        && account_id(&order["ReviverAvatarId"]).is_none()
    {
        order["ReviverAvatarId"] = account_json(helper);
        true
    } else {
        false
    }
}

pub(crate) fn truck_records(home: &HomeData) -> impl Iterator<Item = (usize, &Value)> {
    object(home, 3200000).and_then(|b| b["Orders"].as_array())
        .into_iter().flatten().enumerate().filter(|(_, row)| row["HID"].as_i64().is_some_and(|id| id != 0))
}

pub(crate) fn truck_publish(owner: u64, home: &HomeData, id: u32) -> Writer {
    let mut writer = Writer::new();
    let rows: Vec<_> = truck_records(home).filter_map(|(slot, order)| {
        Some((slot, order, order_goods(order).ok()?))
    }).collect();
    writer.vint(263).long(owner).vint(rows.len() as u32);
    for (slot, order, goods) in rows {
        writer.vint(goods.len() as u32);
        for &(item, _) in &goods { writer.vint(item); }
        writer.vint(goods.len() as u32);
        for &(_, amount) in &goods { writer.vint(amount); }
        let uint = |key| order[key].as_u64().unwrap_or(0) as u32;
        writer.vint(uint("Cash")).vint(uint("Exp")).vint(slot as u32)
            .vint(0).bool(false).vint(uint("Voucher")).vint(0)
            .bool(order["BonusRewardEnabled"] == true).vint(0).vint(uint("BonusGlobalID"))
            .vint(uint("BonusCount")).vint(0).vint(0).vint(0);
        let helper = account_id(&order["ReviverAvatarId"]);
        writer.bool(helper.is_some());
        if let Some(helper) = helper { writer.long(helper); }
        writer.signed_vint(order["HID"].as_i64().unwrap_or(0) as i32).vint(uint("HRD"))
            .u8(u8::from(order["HC"] == true || order["HC"] == 1) | (u8::from(order["HG"] == true || order["HG"] == 1) << 1));
    }
    writer.vint(id).vint(0);
    writer
}

impl Replay {
    pub(super) fn sync_help(&mut self, home: &HomeData) {
        if let Some(saved) = object(home, 5800000)
            && let Some(boat) = self.objects.iter_mut().find(|o| o.value["ID"] == 5800000)
            && boat.value["boat_order"]["RandomSeed"] == saved["boat_order"]["RandomSeed"]
            && let Some(crates) = boat.value["boat_order"]["crate_array"].as_array_mut()
        {
            for (index, record) in home.replay_state["BoatHelp"].as_array().into_iter().flatten().enumerate() {
                let index = record[0].as_u64().map(|n| n as usize).unwrap_or(index);
                if record.get(2).and_then(account_id).is_some()
                    && let Some(crate_) = crates.get_mut(index)
                {
                    crate_["completed"] = json!(true);
                }
            }
        }
        if let Some(records) = home.replay_state.get("BoatHelp") {
            self.extra["BoatHelp"] = records.clone();
        }
        if let Some(board) = self.objects.iter_mut().find(|o| o.value["ID"] == 3200000)
            && let Some(orders) = board.value["Orders"].as_array_mut()
        {
            for (slot, saved) in truck_records(home) {
                if let Some(order) = orders.get_mut(slot)
                    && order["HID"] == saved["HID"]
                    && account_id(&saved["ReviverAvatarId"]).is_some()
                {
                    order["ReviverAvatarId"] = saved["ReviverAvatarId"].clone();
                }
            }
        }
    }
}
