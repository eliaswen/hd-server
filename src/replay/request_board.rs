//! Request limits, 66 ms cooldown counters and collection-area inventory.
use super::*;

pub(crate) const AREA: u32 = 17400000;
const REQUEST_TIMER: u32 = 1900159;
const REQUEST_COUNT: u32 = 1900160;
const DONATION_TIMER: u32 = 1900161;
const DONATION_COUNT: u32 = 1900162;
const DONATIONS_TOTAL: u32 = 1900163;
pub(crate) const RECEIPTS: &str = "NeighborhoodDonationReceipts";
pub(crate) const COOLDOWNS: [&str; 2] = ["NeighborhoodRequestEndsAt", "NeighborhoodDonationEndsAt"];

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct Receipt {
    pub item: u32,
    pub qty: u32,
    pub command: Vec<u8>,
}

/// The donations area is a fixed building that the client always creates, but
/// the starter map and older saves don't contain it.
pub(crate) fn ensure_area(objects: &mut Vec<Value>) {
    if !objects.iter().any(|object| object["ID"] == AREA) {
        let mut area = json!({"ID":AREA,"DonationList":{"Donations":[],"Amounts":[]}});
        crate::game::special_objects::normalize(&mut area);
        objects.push(area);
    }
}

pub(crate) fn limit(home: &HomeData, item: u32) -> Result<u32> {
    let row = definition(item)?;
    let config = replay_config();
    if item / 100000 == 98 {
        // Lures are not sold at the roadside and have no unlock bit.
        ensure!(row.get("DonateAllowed").is_some_and(|allowed| allowed.eq_ignore_ascii_case("true")), "item is not requestable");
        ensure!(home.avatar_stats.get(&1900002).copied().unwrap_or(1) >= number(row, "UnlockLevel")?, "item is locked");
        return Ok(config["RequestItemMaxAmountTools"]);
    }
    market::item_unlocked(home, item)?;
    Ok(match item / 100000 {
        // Everything the silo stores: crops and fruit.
        4 | 61 if item != 400000 => config["RequestItemMaxAmountCrops"],
        22 | 38 => config["RequestItemMaxAmountTools"],
        _ if row.contains_key("ExpCollect") && number(row, "DumbValue").unwrap_or(0) > 0 => config["RequestItemMaxAmountProducts"],
        _ => anyhow::bail!("item is not requestable"),
    })
}

pub(crate) fn age(home: &mut HomeData, now: u64) {
    for (index, (timer, counter)) in [(REQUEST_TIMER, REQUEST_COUNT), (DONATION_TIMER, DONATION_COUNT)].into_iter().enumerate() {
        let Some(remaining) = home.avatar_stats.get_mut(&timer) else { continue };
        let duration = u64::from(*remaining) * 66;
        let key = COOLDOWNS[index];
        let expires = home.replay_state[key].as_u64().unwrap_or_else(|| {
            home.timer_saved_at_ms.unwrap_or(now).saturating_add(duration)
        });
        *remaining = (expires.saturating_sub(now) / 66).min(u64::from(u32::MAX)) as u32;
        if *remaining == 0 {
            home.avatar_stats.insert(counter, 0);
        }
        home.replay_state[key] = json!(expires);
    }
}

fn start(home: &mut HomeData, timer: u32, key: &str, minutes: u32) {
    let ticks = home.avatar_stats.entry(timer).or_default();
    if *ticks == 0 {
        *ticks = minutes * 60_000 / 66;
        home.replay_state[key] = json!(now_ms() + u64::from(*ticks) * 66);
    }
}

pub(crate) fn receipts(home: &HomeData) -> Result<Vec<Receipt>> {
    if home.replay_state[RECEIPTS].is_null() {
        return Ok(Vec::new());
    }
    Ok(serde_json::from_value(home.replay_state[RECEIPTS].clone())?)
}

pub(crate) fn settle_receipts(home: &mut HomeData, matches: impl Fn(&Receipt) -> bool) -> Result<bool> {
    let mut receipts = receipts(home)?;
    let mut kept = Vec::new();
    let mut changed = false;
    for receipt in receipts.drain(..) {
        if matches(&receipt) {
            receive(home, receipt.item, receipt.qty)?;
            changed = true;
        } else {
            kept.push(receipt);
        }
    }
    if changed {
        home.replay_state[RECEIPTS] = serde_json::to_value(kept)?;
    }
    Ok(changed)
}

pub(crate) fn donate(home: &mut HomeData, item: u32, qty: u32) -> Result<()> {
    ensure!(qty > 0 && qty <= limit(home, item)?, "invalid donation amount");
    let config = replay_config();
    age(home, now_ms());
    ensure!(home.avatar_stats.get(&DONATION_COUNT).copied().unwrap_or(0) < config["DonationMaxAmount"],
        "donation cooldown is active");
    let stock = home.avatar_stats.get(&item).copied().unwrap_or_default();
    ensure!(stock >= qty, "not enough stock to donate");
    remove(&mut home.avatar_stats, item, qty)?;
    let xp = number(definition(item)?, "ExpCollect")?;
    award_home_xp(home, qty.checked_mul(xp).context("donation XP overflow")?)?;
    add(&mut home.avatar_stats, DONATION_COUNT, qty)?;
    add(&mut home.avatar_stats, DONATIONS_TOTAL, qty)?;
    start(home, DONATION_TIMER, COOLDOWNS[1], config["DonationCooldownMinutes"]);
    Ok(())
}

pub(crate) fn receive(home: &mut HomeData, item: u32, qty: u32) -> Result<()> {
    let max = limit(home, item)? as usize;
    let objects = home.c["Objects"].as_array_mut().context("farm Objects missing")?;
    ensure_area(objects);
    let area = objects.iter_mut()
        .find(|obj| obj["ID"] == AREA).context("donations area missing")?;
    let list = &mut area["DonationList"];
    let mut donations = list["Donations"].as_array().cloned().unwrap_or_default();
    let mut amounts = list["Amounts"].as_array().cloned().unwrap_or_default();
    ensure!(amounts.len() == donations.len(), "invalid donations area");
    ensure!(donations.len() + qty as usize <= max, "donations area is full");
    donations.extend(std::iter::repeat_n(json!(item), qty as usize));
    amounts.extend(std::iter::repeat_n(json!(1), qty as usize));
    *list = json!({"Donations": donations, "Amounts": amounts});
    Ok(())
}

impl Replay {
    pub(super) fn post_neighborhood_request(&mut self, home: &mut HomeData, item: u32, qty: u32) -> Result<()> {
        ensure!(self.in_neighborhood && feature_enabled("NeighborhoodRequests", home)?, "item requests are locked");
        let config = replay_config();
        ensure!(qty > 0 && qty <= limit(home, item)?, "invalid request quantity");
        let area = self.objects.iter().find(|object| object.value["ID"] == AREA)
            .context("donations area missing")?;
        ensure!(area.value["DonationList"]["Donations"].as_array().is_none_or(Vec::is_empty),
            "collect existing donations first");
        age(home, now_ms());
        let counter = home.avatar_stats.get(&REQUEST_COUNT).copied().unwrap_or_default();
        ensure!(counter < config["RequestMaxAmount"], "request cooldown is active");
        if counter >= config["FreeRequestAmount"] {
            spend_diamonds(&mut home.avatar_stats, config["ExtraRequestDiamondPrice"])?;
        }
        add(&mut home.avatar_stats, REQUEST_COUNT, 1)?;
        start(home, REQUEST_TIMER, COOLDOWNS[0], config["RequestCooldownMinutes"]);
        self.board_posts.push((item, qty));
        Ok(())
    }

    pub(super) fn collect_neighborhood_donation(&mut self, home: &mut HomeData) -> Result<()> {
        let area = self.objects.iter_mut().find(|object| object.value["ID"] == AREA)
            .context("donations area missing")?;
        let list = &mut area.value["DonationList"];
        let item = list["Donations"].get(0).and_then(Value::as_u64).context("donations area empty")? as u32;
        let qty = list["Amounts"].get(0).and_then(Value::as_u64).context("missing donated amount")? as u32;
        ensure!(qty > 0 && production::storage_room(home, item, qty)?, "storage is full");
        add(&mut home.avatar_stats, item, qty)?;
        list["Donations"].as_array_mut().unwrap().remove(0);
        list["Amounts"].as_array_mut().unwrap().remove(0);
        Ok(())
    }

    pub(super) fn sync_donations(&mut self, home: &HomeData) {
        if let Some(saved) = help::object(home, AREA)
            && let Some(area) = self.objects.iter_mut().find(|object| object.value["ID"] == AREA)
        {
            if let Some(list) = saved.get("DonationList") {
                area.value["DonationList"] = list.clone();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_limits_follow_the_storage() {
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.insert(1900002, 52);
        let config = replay_config();
        let item = |name| crate::game::starter::resolve(name).unwrap().0;
        for (name, key) in [
            ("Corn", "RequestItemMaxAmountCrops"),
            ("Apple", "RequestItemMaxAmountCrops"),
            ("Bread", "RequestItemMaxAmountProducts"),
            ("Bolt", "RequestItemMaxAmountTools"),
            ("BaitGreen", "RequestItemMaxAmountTools"),
        ] {
            assert_eq!(limit(&home, item(name)).unwrap(), config[key], "{name}");
        }
    }
}
