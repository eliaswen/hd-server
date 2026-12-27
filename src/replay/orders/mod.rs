//! Reference order generator. Base payouts are credited at command 28;
//! command 41 never duplicates them. Immediate completion refills the order
//! board, while trash and skip timers are modeled. Event/voucher bonuses are
//! zero without events;
//! mastery persistence and non-board unlock targets remain unmodeled.
use super::*;

mod generate;
#[cfg(test)]
mod tests;
mod truck;

use generate::*;
use truck::*;
pub(super) use truck::{advance_travel, apply_travel};

pub(super) fn preload() {
    resources();
}

fn active(order: &Value) -> bool {
    order["Datas"].as_array().is_some_and(|a| !a.is_empty())
}

/// An empty slot as the client saves it. The order reader (x86 0x2002d6)
/// treats a non-null `Timer` object as "empty/cooling down" and skips the
/// rest; with `Timer` null or absent it parses a full order and calls size()
/// on `Datas`/`Amounts` without a null check, segfaulting at 0x3bf044.
pub(super) fn empty_slot(level: u32) -> Value {
    json!({"Lvl":level,"Timer":{}})
}

/// Give every inactive slot a `Timer` object so the client never takes the
/// full-order path for it (see [`empty_slot`]).
pub(super) fn normalize_empty_timers(orders: &mut [Value]) {
    for order in orders {
        if !active(order) && order.is_object() && !order["Timer"].is_object() {
            order["Timer"] = json!({});
        }
    }
}

/// Order receivers are saved as global IDs (`orders.csv`, kind 34), as the
/// client writes them; a bare row index displays as receiver row 0.
const RECEIVER_BASE: u64 = 3_400_000;

/// Prepare only the normal own-home copy. Persistence happens on the next turn.
/// Verified board position; seed 0 matches the initial client-created board.
/// Other client-created special objects remain untouched.
pub(crate) fn prepare(mut home: HomeData) -> Result<HomeData> {
    let pending = home.replay_state["OrderReward"].clone();
    // Native SAVE maps outbound to returning; LOAD resets the path counter.
    // Only restart a still-active trip, never an old uncollected payout.
    if home.replay_state["TruckTravel"].as_u64().unwrap_or(0) > 0 {
        home.replay_state["TruckTravel"] = json!(RETURN_TRAVEL);
    }
    let travel = home.replay_state["TruckTravel"].as_u64().unwrap_or(0);
    let objects = home
        .c
        .get_mut("Objects")
        .and_then(Value::as_array_mut)
        .context("farm Objects missing")?;
    if !objects.iter().any(|o| o["ID"] == 3200000) {
        objects.push(json!({"ID":3200000,"X":14,"Y":19,"Seed":0,"Orders":vec![json!({"Lvl":1,"Timer":{}});9]}));
    }
    request_board::ensure_area(objects);
    // Boards saved by older server builds hold bare receiver row indices.
    for board in objects.iter_mut().filter(|o| o["ID"] == 3200000) {
        if let Some(orders) = board.get_mut("Orders").and_then(Value::as_array_mut) {
            for order in orders {
                if let Some(id) = order["Receiver"].as_u64().filter(|&id| id < RECEIVER_BASE) {
                    order["Receiver"] = json!(RECEIVER_BASE + id);
                }
            }
        }
    }
    set_truck_reward(objects, pending.is_object().then_some(&pending));
    for object in objects.iter_mut() {
        apply_travel(object, travel);
    }
    let mut replay = Replay::new(&home)?;
    replay.prepare_boat(&mut home)?;
    replay.fill_orders(&mut home)?;
    replay.save_objects(&mut home);
    Ok(home)
}

impl Replay {
    pub(super) fn fill_orders(&mut self, home: &mut HomeData) -> Result<()> {
        // Snapshot preparation may generate without writing the stored home.
        // Preserve its bitset/classification when the first turn is committed.
        home.predefined_orders = self.predefined_orders;
        home.special_order_slots = self.special_order_slots.clone();
        home.order_board_unlocked = self.order_board_unlocked;
        let Some(index) = self.objects.iter().position(|o| o.value["ID"] == 3200000) else {
            return Ok(());
        };
        let level = home.avatar_stats.get(&1900002).copied().unwrap_or(1).max(1);
        let limit = (number(level_row(level)?, "MaxOrderCount")? as usize).min(9);
        let board = &mut self.objects[index].value;
        let mut slots = board
            .get("Orders")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        slots.resize(9, empty_slot(level));
        slots.truncate(9);
        for (i, slot) in slots.iter_mut().enumerate().skip(limit) {
            *slot = empty_slot(level);
            home.special_order_slots.remove(&i);
        }
        let seed = board["Seed"].as_i64().unwrap_or(0);
        ensure!(
            (i64::from(i32::MIN)..=i64::from(u32::MAX)).contains(&seed),
            "order seed outside 32 bits"
        );
        let mut rng = LogicRandom(seed as i32);
        for i in 0..limit {
            if active(&slots[i]) || timers::remaining(&slots[i]["Timer"]) != 0 {
                continue;
            }
            let seed_before = rng.0;
            let (order, special) = generate(
                &mut rng,
                level,
                &slots,
                &mut home.predefined_orders,
                home.special_order_slots.len(),
            )?;
            tracing::debug!(
                slot = i,
                level,
                seed_before,
                seed_after = rng.0,
                predefined_bits = home.predefined_orders,
                special,
                "generated truck order using the modeled algorithm"
            );
            slots[i] = order;
            if special {
                home.special_order_slots.insert(i);
            } else {
                home.special_order_slots.remove(&i);
            }
        }
        normalize_empty_timers(&mut slots);
        board["Orders"] = json!(slots);
        board["Seed"] = json!(rng.0);
        self.predefined_orders = home.predefined_orders;
        self.special_order_slots = home.special_order_slots.clone();
        Ok(())
    }

    pub(super) fn mark_orders_seen(&mut self, home: &mut HomeData, board_id: i32) -> Result<()> {
        let board = self.position(board_id)?;
        ensure!(
            self.objects[board].instance / 100000 == 32,
            "mark orders seen requires an order board"
        );
        // A cooldown may have expired while advancing to the command tick.
        // Generate those ready orders before acknowledging the displayed board.
        self.fill_orders(home)?;
        let orders = self.objects[board].value["Orders"]
            .as_array_mut()
            .context("order board has no Orders array")?;
        for order in orders.iter_mut().filter(|order| active(order)) {
            if let Some(order) = order.as_object_mut() {
                order.remove("New");
            }
        }
        Ok(())
    }

    fn order_slot(&self, slot: i32) -> Result<(usize, usize)> {
        let board = self
            .objects
            .iter()
            .position(|o| o.value["ID"] == 3200000)
            .context("order board missing from loaded home")?;
        let slot = usize::try_from(slot).context("negative order slot")?;
        ensure!(
            self.objects[board].value["Orders"]
                .as_array()
                .is_some_and(|a| slot < a.len()),
            "order slot outside board"
        );
        Ok((board, slot))
    }

    pub(super) fn trash_order(&mut self, home: &mut HomeData, slot: i32) -> Result<()> {
        let (board, slot) = self.order_slot(slot)?;
        let order = &self.objects[board].value["Orders"][slot];
        ensure!(active(order), "cannot trash an empty order slot");
        let level = u32::try_from(order["Lvl"].as_u64().context("order level missing")?)?;
        let seconds = number(level_row(level)?, "OrderCancelTimeMin")?
            .checked_mul(60)
            .context("order cancel duration overflow")?;
        self.objects[board].value["Orders"][slot] =
            json!({"Lvl":level,"Timer":timers::new(seconds)});
        self.special_order_slots.remove(&slot);
        home.special_order_slots.remove(&slot);
        self.fill_orders(home)?;
        Ok(())
    }

    pub(super) fn speed_up_order(&mut self, home: &mut HomeData, slot: i32) -> Result<()> {
        let (board, slot) = self.order_slot(slot)?;
        let order = &self.objects[board].value["Orders"][slot];
        ensure!(!active(order), "cannot speed up an active order");
        let remaining = timers::remaining(&order["Timer"]);
        let level = u32::try_from(order["Lvl"].as_u64().context("order level missing")?)?;
        let row = level_row(level)?;
        let cost = if home.avatar_stats.get(&1900002).copied().unwrap_or(1)
            < replay_config()["FREE_DIAMOND_SPEED_UP_BEFORE_LEVEL"]
        {
            0
        } else {
            let total = u64::from(number(row, "OrderCancelTimeMin")?)
                .checked_mul(60)
                .context("cancel duration overflow")?
                .max(1);
            let seconds = (remaining * 66 / 1000).max(1);
            u32::try_from(
                (u64::from(number(row, "OrderSpeedUpPrice")?) * seconds)
                    .div_ceil(total)
                    .max(1),
            )?
        };
        spend_diamonds(&mut home.avatar_stats, cost)?;
        self.objects[board].value["Orders"][slot]["Timer"] = json!({});
        self.fill_orders(home)?;
        Ok(())
    }

    pub(super) fn acknowledge_order_unlock(
        &mut self,
        home: &mut HomeData,
        level: i32,
    ) -> Result<()> {
        let current = home.avatar_stats.get(&1900002).copied().unwrap_or(1).max(1);
        ensure!(
            (0..=700).contains(&level) && level as u32 <= current,
            "invalid acknowledged level"
        );
        // The observed command identifies the board target only. Its transient state+0x88 has
        // no established saved JSON key; preserve acknowledgement as metadata.
        if number(level_row(current)?, "MaxOrderCount")? > 0
            && self.objects.iter().any(|o| o.value["ID"] == 3200000)
        {
            self.order_board_unlocked = true;
            home.order_board_unlocked = true;
        }
        self.unknown("order board and Tom unlocked; other unlock targets and the board state JSON mapping untraced");
        self.fill_orders(home)?;
        Ok(())
    }

    pub(super) fn complete_order(&mut self, home: &mut HomeData, slot: i32) -> Result<()> {
        self.fill_orders(home)?;
        let index = self
            .objects
            .iter()
            .position(|o| o.value["ID"] == 3200000)
            .context("order board missing from loaded home")?;
        let slot = usize::try_from(slot).context("negative order index")?;
        let order = self.objects[index].value["Orders"]
            .as_array()
            .and_then(|a| a.get(slot))
            .context("order slot outside board")?
            .clone();
        ensure!(active(&order), "order slot is not active");
        // Native 28 obtains the selected order before collecting the previous
        // stash. A payout can level up; refill only after this order is cleared.
        self.collect_order_reward(home)?;
        let reward = if help::account_id(&order["ReviverAvatarId"]).is_some() {
            json!({"Cash":0,"Exp":0,"HelperAvatarID":order["ReviverAvatarId"]})
        } else {
            for key in ["Voucher", "BonusRewardEnabled", "BonusCount"] {
                if !(order[key].is_null() || order[key] == false || order[key] == 0) {
                    self.unknown(format!("order {key} bonus effect unknown; applying base completion"));
                }
            }
            for (id, amount) in help::order_goods(&order)? {
                remove(&mut home.avatar_stats, id, amount)?;
            }
            super::extended::bump(home, "CarOrderCompleteCount", 1)?;
            achievements::count_timed(home, achievements::Timed::CarOrders);
            let base = order["Cash"].as_u64().unwrap_or(0) as u32;
            let coins = base.saturating_add(boosters::bonus(base, boosters::percentage(home, "MoreCash", None)?));
            json!({"Cash":coins,"Exp":order["Exp"]})
        };
        self.extra["OrderReward"] = reward;
        self.extra["TruckTravel"] = json!(FULL_TRAVEL);
        self.sync_truck()?;
        self.objects[index].value["Orders"][slot] =
            empty_slot(home.avatar_stats.get(&1900002).copied().unwrap_or(1));
        home.special_order_slots.remove(&slot);
        self.special_order_slots.remove(&slot);
        self.fill_orders(home)?;
        Ok(())
    }

    pub(super) fn collect_order_reward(&mut self, home: &mut HomeData) -> Result<()> {
        if let Some(reward) = self
            .extra
            .get("OrderReward")
            .filter(|v| !v.is_null())
            .cloned()
        {
            add(
                &mut home.avatar_stats,
                1900000,
                reward["Cash"].as_u64().unwrap_or(0).try_into()?,
            )?;
            award_home_xp(
                home,
                reward["Exp"].as_u64().unwrap_or(0).try_into()?,
            )?;
            self.extra.as_object_mut().unwrap().remove("OrderReward");
            self.sync_truck()?;
        }
        Ok(())
    }
}
