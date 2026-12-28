//! Player-owned roadside stands and their farm-object timers.
use super::*;
use crate::protocol::messages::{GregPurchaseRequest, RoadsideStand};

pub(crate) const SHOP_ID: u32 = 3500000;
pub(crate) const GREG_ID: u64 = u64::MAX;
const COUNT: u32 = 1900008;
const FRIEND_COUNT: u32 = 1900027;
const MAX_STANDS: usize = 500;
pub(crate) fn initial_count() -> u32 {
    replay_config()["InitialRoadsideShopStandCount"]
}

pub(crate) fn total(home: &HomeData) -> usize {
    (u64::from(balance(home, COUNT)) + u64::from(balance(home, FRIEND_COUNT)))
        .min(usize::MAX as u64) as usize
}
fn balance(home: &HomeData, id: u32) -> u32 {
    home.avatar_stats.get(&id).copied().unwrap_or(0)
}
pub(crate) fn shop(home: &HomeData) -> Option<&Value> {
    home.c["Objects"].as_array()?.iter().find(|o| o["ID"] == SHOP_ID)
}
fn shop_mut(home: &mut HomeData) -> Option<&mut Value> {
    home.c.get_mut("Objects")?.as_array_mut()?.iter_mut().find(|o| o["ID"] == SHOP_ID)
}
pub(crate) fn starter_object(count: usize) -> Value {
    let mut object = json!({"ID":SHOP_ID,"AITimer":vec![-1;count],"AdTimers":vec![0;count],"FreeAdTimer":{}});
    crate::game::special_objects::normalize(&mut object);
    object
}

/// Convert the old replay-only listings once. The older writer never recorded
/// a buyer identity. Keep those listings unsold and let the normal sale flow run.
pub(crate) fn migrate(home: &mut HomeData) -> Result<()> {
    if let Some(legacy) = home.replay_state["Market"]["Stands"].as_object() {
        for (index, row) in legacy {
            let index: usize = index.parse().context("legacy roadside stand index")?;
            ensure!(index < MAX_STANDS, "legacy roadside stand out of range");
            if home.roadside_stands.len() <= index {
                home.roadside_stands.resize(index + 1, RoadsideStand::default());
            }
            if home.roadside_stands[index].item == 0 {
                home.roadside_stands[index] = RoadsideStand {
                    item: u32::try_from(row["ID"].as_u64().context("legacy roadside item")?)?,
                    quantity: u32::try_from(row["Amount"].as_u64().context("legacy roadside quantity")?)?,
                    price: u32::try_from(row["Price"].as_u64().context("legacy roadside price")?)?,
                    ..Default::default()
                };
            }
        }
        if let Some(market) = home.replay_state["Market"].as_object_mut() {
            market.remove("Stands");
            if market.is_empty() {
                home.replay_state.as_object_mut().unwrap().remove("Market");
            }
        }
    }
    // Cover retained listings even if the old count was missing or too small.
    if total(home) < home.roadside_stands.len() {
        home.avatar_stats.insert(COUNT, home.roadside_stands.len() as u32 - balance(home, FRIEND_COUNT));
    }
    if shop(home).is_none() && (home.table_unlocks || !home.roadside_stands.is_empty()) {
        let count = total(home);
        if let Some(objects) = home.c.get_mut("Objects").and_then(Value::as_array_mut) {
            objects.push(starter_object(count.min(MAX_STANDS)));
        }
    }
    Ok(())
}

pub(crate) fn validate(home: &HomeData) -> Result<()> {
    ensure!(total(home) <= MAX_STANDS, "roadside stand count exceeds maximum");
    ensure!(home.roadside_stands.len() <= total(home), "roadside stands exceed avatar count");
    for stand in &home.roadside_stands {
        ensure!(stand.buyer != Some(0), "invalid roadside buyer");
        ensure!(
            stand.item <= i32::MAX as u32
                && stand.price <= i32::MAX as u32
                && stand.quantity <= i32::MAX as u32,
            "roadside stand fields exceed VInt range"
        );
        ensure!(
            if stand.item == 0 {
                stand == &RoadsideStand::default()
            } else {
                stand.quantity > 0 && stand.price > 0
            },
            "invalid roadside listing"
        );
    }
    Ok(())
}

pub(super) fn item_value(item: u32) -> Result<u32> {
    let row = definition(item)?;
    ensure!(
        matches!(item / 100000,
            4 | 15 | 16 | 22..=30 | 38 | 60 | 61 | 64..=66 | 69 | 75 | 82 | 84
            | 101 | 109 | 117..=119 | 121 | 129 | 145 | 150 | 152 | 153 | 166..=169
            | 176 | 177 | 202),
        "item is not sellable"
    );
    let value = number(row, "DumbValue")?;
    ensure!(value > 0, "item has no sellable value");
    Ok(value)
}
pub(crate) fn item_unlocked(home: &HomeData, item: u32) -> Result<()> {
    let row = definition(item)?;
    let level = balance(home, 1900002).max(1);
    ensure!(level >= number(row, "UnlockLevel")?, "roadside item locked");
    ensure!(balance(home, 1900105) >= number(row, "ReputationUnlockLevel")?, "roadside item reputation locked");
    let kind = item / 100000;
    let index = item % 100000;
    if kind != 16 && (home.table_unlocks || home.replay_state["Bits"].get(kind.to_string()).is_some()) {
        let message = home.message();
        let unlocked = if kind == 4 {
            message.fields_unlocked & (1 << index) != 0
        } else {
            message.unlocked.get(&kind).and_then(|words| words.get(index as usize / 32)).is_some_and(|word| word & (1 << (index % 32)) != 0)
        };
        ensure!(unlocked, "roadside item unlock bit missing");
    }
    if item / 100000 == 16 {
        if let Some(animal) = tables()["animals"].iter().find(|r| r.get("Feed") == row.get("Name")) {
            ensure!(level >= number(animal, "UnlockLevel")?, "animal feed locked");
        }
        if let Some(feature) = row.get("SpecialUnlockRequirement").filter(|s| !s.is_empty()) {
            ensure!(feature_enabled(feature, home)?, "feed feature locked");
        }
    }
    Ok(())
}

pub(super) fn day_counter(home: &mut HomeData, day_id: u32, count_id: u32, max_id: u32, amount: u32) -> Result<()> {
    // Same UTC day policy used by Greg's visit stock.
    let day = (now_ms() / 86_400_000) as u32;
    if balance(home, day_id) != day {
        home.avatar_stats.insert(day_id, day);
        home.avatar_stats.insert(count_id, 0);
    }
    add(&mut home.avatar_stats, count_id, amount)?;
    home.avatar_stats.insert(max_id, balance(home, max_id).max(balance(home, count_id)));
    Ok(())
}

fn ticks(seconds: u64) -> u64 {
    seconds.saturating_mul(1000) / 66
}
fn delay(stand: &RoadsideStand) -> Result<u64> {
    let value = u64::from(item_value(stand.item)?) * u64::from(stand.quantity);
    ensure!(value != 0, "empty roadside listing");
    let hours = tables()["game_config"].iter().find(|r| r.get("Name").is_some_and(|n| n == "MinTimeHoursGregComesToBuy"))
        .map(|r| number(r, "IntValue")).transpose()?.unwrap_or(4);
    let base = u64::from(hours) * 60;
    let excess = (u64::from(stand.price) * 100 / value).saturating_sub(100);
    Ok(ticks((base + excess * base / 100) * 60))
}

fn timer_arrays(home: &HomeData) -> (Vec<i64>, Vec<u64>) {
    let count = total(home).min(MAX_STANDS);
    let mut ai = shop(home).and_then(|o| serde_json::from_value::<Vec<i64>>(o["AITimer"].clone()).ok()).unwrap_or_default();
    let mut ads = shop(home).and_then(|o| serde_json::from_value::<Vec<u64>>(o["AdTimers"].clone()).ok()).unwrap_or_default();
    ai.resize(count, -1);
    ads.resize(count, 0);
    (ai, ads)
}
fn write_arrays(home: &mut HomeData, ai: &[i64], ads: &[u64]) {
    if let Some(object) = shop_mut(home) {
        object["AITimer"] = json!(ai);
        object["AdTimers"] = json!(ads);
        if !object["FreeAdTimer"].is_object() {
            object["FreeAdTimer"] = json!({});
        }
    }
}
fn eligible(stand: &RoadsideStand) -> bool {
    stand.item != 0 && stand.buyer.is_none()
}
fn schedule(stands: &[RoadsideStand], ai: &mut [i64], one_at_a_time: bool) {
    for (index, timer) in ai.iter_mut().enumerate() {
        if !stands.get(index).is_some_and(eligible) {
            *timer = -1;
        }
    }
    if one_at_a_time && ai.iter().any(|&timer| timer >= 0) {
        return;
    }
    let mut first = None;
    let mut minimum = i64::MAX;
    for (index, stand) in stands.iter().enumerate() {
        if !eligible(stand) || ai[index] >= 0 {
            continue;
        }
        let Ok(wait) = delay(stand) else { continue };
        let wait = wait.min(i64::MAX as u64) as i64;
        if one_at_a_time {
            first.get_or_insert(index);
            minimum = minimum.min(wait);
        } else {
            ai[index] = wait;
        }
    }
    if let Some(index) = first {
        ai[index] = minimum;
    }
}

/// Online timers stop at zero until 12215 arrives. Offline catch-up executes
/// each due purchase, then spends any remaining time on the next stand.
pub(crate) fn advance(home: &mut HomeData, elapsed: u64, offline: bool) {
    if shop(home).is_none() || total(home) > MAX_STANDS {
        return;
    }
    let (mut ai, mut ads) = timer_arrays(home);
    let one = feature_enabled("AIBuysOneAtATime", home).unwrap_or(true);
    for (index, ad) in ads.iter_mut().enumerate() {
        *ad = ad.saturating_sub(elapsed);
        if *ad == 0 && let Some(stand) = home.roadside_stands.get_mut(index) {
            stand.advertised = false;
        }
    }
    let object = shop_mut(home).unwrap();
    let left = timers::remaining(&object["FreeAdTimer"]).saturating_sub(elapsed);
    if left == 0 {
        object["FreeAdTimer"] = json!({});
    } else {
        object["FreeAdTimer"]["TicksLeft"] = json!(left);
    }
    let mut remaining = elapsed;
    loop {
        schedule(&home.roadside_stands, &mut ai, one);
        let Some(next) = ai.iter().filter(|&&t| t >= 0).min().copied() else { break };
        let step = if offline { remaining.min(next as u64) } else { remaining };
        for timer in &mut ai {
            if *timer >= 0 {
                *timer = (*timer as u64).saturating_sub(step) as i64;
            }
        }
        if !offline { break; }
        let mut sold = false;
        for (index, timer) in ai.iter_mut().enumerate() {
            if *timer == 0 {
                let stand = &mut home.roadside_stands[index];
                stand.buyer = Some(GREG_ID);
                *timer = -1;
                sold = true;
            }
        }
        remaining -= step;
        if !sold { break; }
    }
    write_arrays(home, &ai, &ads);
}

pub(crate) fn catch_up(home: &mut HomeData, now: u64) {
    catch_up_reserved(home, now, &BTreeSet::new());
}

pub(crate) fn catch_up_reserved(home: &mut HomeData, now: u64, reserved: &BTreeSet<usize>) {
    if shop(home).is_none() || !home.roadside_stands.iter().any(eligible) && home.roadside_saved_at_ms.is_none() {
        return;
    }
    let saved = home.roadside_saved_at_ms.or(home.timer_saved_at_ms).unwrap_or(now);
    let elapsed = now.saturating_sub(saved) / 66;
    let temporarily_sold: Vec<_> = reserved.iter().copied().filter(|&index| {
        home.roadside_stands.get_mut(index).is_some_and(|stand| {
            if eligible(stand) {
                stand.buyer = Some(GREG_ID);
                true
            } else {
                false
            }
        })
    }).collect();
    let (previous_ai, _) = timer_arrays(home);
    advance(home, elapsed, true);
    let (mut ai, ads) = timer_arrays(home);
    for index in temporarily_sold {
        home.roadside_stands[index].buyer = None;
        ai[index] = previous_ai[index];
    }
    write_arrays(home, &ai, &ads);
    home.roadside_saved_at_ms = Some(saved.saturating_add(elapsed * 66));
}

pub(crate) fn can_buy(home: &HomeData, stand: &RoadsideStand) -> Result<()> {
    ensure!(feature_enabled("RoadsideShop", home)?, "roadside shop unavailable");
    item_unlocked(home, stand.item)?;
    ensure!(super::super::production::storage_room(home, stand.item, stand.quantity)?, "storage is full");
    Ok(())
}

pub(crate) fn buy(home: &mut HomeData, stand: &RoadsideStand) -> Result<()> {
    ensure!(super::super::production::storage_room(home, stand.item, stand.quantity)?, "storage is full");
    spend(&mut home.avatar_stats, stand.price)?;
    add(&mut home.avatar_stats, stand.item, stand.quantity)
}

pub(crate) fn sale(home: &mut HomeData, index: usize, buyer: u64) {
    home.roadside_stands[index].buyer = Some(buyer);
    let (mut ai, ads) = timer_arrays(home);
    ai[index] = -1;
    write_arrays(home, &ai, &ads);
}

pub(crate) fn purchase(home: &mut HomeData, request: &GregPurchaseRequest) -> Result<bool> {
    ensure!(shop(home).is_some() && feature_enabled("RoadsideShop", home)?, "roadside shop unavailable");
    let index = request.stand as usize;
    let stand = home.roadside_stands.get_mut(index).context("roadside stand missing")?;
    if stand.buyer.is_some() { return Ok(false); }
    ensure!(
        stand.item != 0 && stand.item == request.item
            && stand.quantity == request.quantity && stand.price == request.price,
        "Greg purchase does not match listing"
    );
    stand.buyer = Some(GREG_ID);
    let (mut ai, ads) = timer_arrays(home);
    ai[index] = -1;
    write_arrays(home, &ai, &ads);
    advance(home, 0, false);
    home.roadside_saved_at_ms = Some(now_ms());
    Ok(true)
}

fn advertise(home: &mut HomeData, index: usize) -> Result<()> {
    let token = 1900030;
    if balance(home, token) > 0 {
        remove(&mut home.avatar_stats, token, 1)?;
    } else {
        let object = shop_mut(home).context("roadside shop missing")?;
        ensure!(timers::remaining(&object["FreeAdTimer"]) == 0, "free advertisement cooldown active (code 6)");
        object["FreeAdTimer"] = timers::new(replay_config()["RoadSideShopStandAdvertisementCooldownMinutes"] * 60);
    }
    home.roadside_stands[index].advertised = true;
    let (ai, mut ads) = timer_arrays(home);
    ads[index] = ticks(u64::from(replay_config()["RoadsideShopStandAdvertisementLifeMinutes"]) * 60);
    write_arrays(home, &ai, &ads);
    bump(home, "AdsPlacedToNewspaperCount", 1)
}

fn helper_stock(home: &HomeData, item: u32) -> Result<(u32, u32)> {
    ensure!(matches!(item / 100000, 15 | 16 | 23 | 27), "item has no helper inventory");
    let first = home.helper_inventory[0].get(&item).copied().unwrap_or(0);
    let second = home.helper_inventory[1].get(&item).copied().unwrap_or(0);
    Ok((first, second))
}
fn remove_helper_stock(home: &mut HomeData, item: u32, amount: u32) -> Result<()> {
    let (first, second) = helper_stock(home, item)?;
    ensure!(u64::from(first) + u64::from(second) >= u64::from(amount), "insufficient helper inventory");
    let from_first = amount.min(first);
    if from_first > 0 { remove(&mut home.helper_inventory[0], item, from_first)?; }
    if amount > from_first { remove(&mut home.helper_inventory[1], item, amount - from_first)?; }
    Ok(())
}

impl Replay {
    pub(super) fn market(&mut self, home: &mut HomeData, kind: u32, f: &[Value]) -> Result<()> {
        let config = replay_config();
        let mut count = total(home);
        ensure!(count <= MAX_STANDS, "invalid roadside stand count");
        // The client adds free stands for its number of friends and never
        // reports them. Listing goods on the next stand shows that it has one.
        let gates = tables()["roadside_shop"].iter().filter(|row| number(row, "FriendGateRequiredFriends").is_ok_and(|n| n > 0)).count();
        if kind == 32 && usize::try_from(int(f, 0)?).is_ok_and(|index| index == count)
            && (balance(home, FRIEND_COUNT) as usize) < gates && count < MAX_STANDS
        {
            add(&mut home.avatar_stats, FRIEND_COUNT, 1)?;
            count += 1;
            let (ai, ads) = timer_arrays(home);
            write_arrays(home, &ai, &ads);
            self.unknown("roadside stand from the friend gate added");
        }
        if kind == 30 {
            ensure!(shop(home).is_some(), "roadside shop object missing");
            ensure!(count < config["MaxRoadsideShopStandCount"] as usize, "roadside shop is full");
            ensure!(feature_enabled("RoadsideShopDiamondStands", home)?, "diamond stands feature locked");
            ensure!(feature_enabled("RoadsideShop", home)?, "roadside shop feature locked");
            let price = balance(home, 1900145).max(config["RoadsideShopStandDiamondPrice"]);
            remove(&mut home.avatar_stats, crate::game::home::DIAMONDS, price)?;
            add(&mut home.avatar_stats, COUNT, 1)?;
            let next = price.checked_add(config["RoadsideShopStandDiamondPriceIncrease"]).context("stand price overflow")?;
            ensure!(next <= i32::MAX as u32, "stand price exceeds stat range");
            home.avatar_stats.insert(1900145, next);
            home.roadside_stands.resize(count + 1, RoadsideStand::default());
            let (ai, ads) = timer_arrays(home);
            write_arrays(home, &ai, &ads);
            return Ok(());
        }
        let index = usize::try_from(int(f, 0)?)?;
        ensure!(index < count, "roadside stand out of range");
        ensure!(!self.reserved_stands.contains(&index), "roadside stand reserved");
        let empty = RoadsideStand::default();
        let stand = home.roadside_stands.get(index).unwrap_or(&empty);
        if kind != 32 {
            ensure!(shop(home).is_some(), "roadside shop object missing");
            ensure!(feature_enabled("RoadsideShop", home)?, "roadside shop feature locked");
        }
        match kind {
            32 => {
                let item = u32::try_from(int(f, 1)?)?;
                let quantity = u32::try_from(int(f, 2)?)?;
                let price = u32::try_from(int(f, 3)?)?;
                let value = item_value(item)?;
                ensure!((1..=config["RoadsideShopMaxStackAmount"]).contains(&quantity), "invalid roadside stack size");
                let maximum = u64::from(value) * u64::from(quantity)
                    * u64::from(config["RoadsideShopMaxPricePercentage"]) / 100;
                ensure!(u64::from(price) <= maximum, "roadside price exceeds maximum");
                ensure!(price > 0, "roadside price must be positive");
                ensure!(stand.buyer.is_none(), "roadside stand already sold");
                ensure!(stand.item == 0, "roadside stand already listed");
                let object = shop(home).context("roadside shop object missing")?;
                let regular = f.get(5) == Some(&Value::Bool(true));
                let advertised = f.get(4) == Some(&Value::Bool(true));
                let stock = if regular {
                    u64::from(balance(home, item))
                } else {
                    let (first, second) = helper_stock(home, item)?;
                    u64::from(first) + u64::from(second)
                };
                ensure!(stock >= u64::from(quantity), "insufficient roadside stock");
                if advertised {
                    ensure!(balance(home, 1900030) > 0 || timers::remaining(&object["FreeAdTimer"]) == 0,
                        "free advertisement cooldown active (code 6)");
                }
                ensure!(feature_enabled("RoadsideShop", home)?, "roadside shop feature locked");
                item_unlocked(home, item)?;
                if regular {
                    remove(&mut home.avatar_stats, item, quantity)?;
                } else {
                    remove_helper_stock(home, item, quantity)?;
                }
                home.roadside_stands.resize(count, RoadsideStand::default());
                home.roadside_stands[index] = RoadsideStand { item, quantity, price, ..Default::default() };
                let (mut ai, mut ads) = timer_arrays(home);
                ai[index] = -1;
                ads[index] = 0;
                write_arrays(home, &ai, &ads);
                if advertised {
                    advertise(home, index)?;
                }
                day_counter(home, 1900127, 1900128, 1900129, 1)?;
            }
            31 => {
                ensure!(stand.item != 0 && stand.buyer.is_some(), "stand has no sale to collect");
                let price = stand.price;
                add(&mut home.avatar_stats, crate::game::home::CASH, price)?;
                bump(home, "RoadsideShopSoldGoodsValue", price)?;
                day_counter(home, 1900047, 1900048, 1900049, price)?;
                home.roadside_stands[index] = RoadsideStand::default();
            }
            36 => {
                ensure!(eligible(stand), "no unsold listing to advertise");
                advertise(home, index)?;
            }
            37 => {
                ensure!(eligible(stand), "no unsold listing to discard");
                spend_diamonds(&mut home.avatar_stats, config["RoadsideShopDiscardDiamondPrice"])?;
                home.roadside_stands[index] = RoadsideStand::default();
            }
            _ => unreachable!("roadside command dispatch"),
        }
        if matches!(kind, 31 | 37) {
            let (mut ai, mut ads) = timer_arrays(home);
            ai[index] = -1;
            ads[index] = 0;
            write_arrays(home, &ai, &ads);
        }
        home.roadside_saved_at_ms = Some(now_ms());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::stream::Writer;

    fn home() -> HomeData {
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.extend([(1900002, 9), (400001, 30), (1500000, 10)]);
        home
    }

    fn listing(index: u16, item: u32, quantity: u16, price: u32, advertise: bool, regular: bool, tick: u32) -> Vec<u8> {
        let mut w = Writer::new();
        w.vint(32).raw(&index.to_be_bytes()).vint(item).raw(&quantity.to_be_bytes()).vint(price)
            .u8(u8::from(advertise) | (u8::from(regular) << 1)).vint(tick);
        w.into_bytes()
    }
    fn turn(replay: &mut Replay, home: &mut HomeData, tick: u32, commands: &[Vec<u8>]) -> Vec<ReplayNote> {
        let mut w = Writer::new();
        w.vint(tick).vint(0).vint(commands.len() as u32);
        for command in commands { w.raw(command); }
        let body = w.into_bytes();
        let parsed = EndClientTurn::parse(&body).unwrap();
        assert_eq!(parsed.decoded.len(), commands.len());
        replay.apply(home, &parsed, &body)
    }
    fn buy(tick: u32) -> Vec<u8> {
        let mut w = Writer::new();
        w.vint(30).vint(tick);
        w.into_bytes()
    }
    fn collect(index: u16, tick: u32) -> Vec<u8> {
        let mut w = Writer::new();
        w.vint(31).raw(&index.to_be_bytes()).vint(tick);
        w.into_bytes()
    }

    #[test]
    fn buying_an_advert_grants_one_token() {
        let mut home = home();
        let diamonds = balance(&home, 1900001);
        let tokens = balance(&home, 1900030);
        let mut replay = Replay::new(&home).unwrap();
        let mut command = Writer::new();
        command.vint(52).vint(1);
        assert!(turn(&mut replay, &mut home, 1, &[command.into_bytes()]).is_empty());
        assert_eq!(balance(&home, 1900001), diamonds - 1);
        assert_eq!(balance(&home, 1900030), tokens + 1);
    }

    #[test]
    fn roadside_commands_validate_and_update_both_storage_types_and_counters() {
        let mut home = home();
        home.helper_inventory[0].insert(1500000, 5);
        home.avatar_stats.insert(1900030, 1);
        home.avatar_stats.extend([(1900127, 1), (1900128, 5), (1900129, 5),
            (1900047, 1), (1900048, 100), (1900049, 100)]);
        let mut replay = Replay::new(&home).unwrap();
        assert!(turn(&mut replay, &mut home, 1, &[buy(1)]).is_empty());
        assert_eq!(balance(&home, COUNT), 5);
        assert_eq!(balance(&home, 1900001), 25);
        assert_eq!(balance(&home, 1900145), 7);
        assert!(turn(&mut replay, &mut home, 2, &[buy(2)]).is_empty());
        assert_eq!(balance(&home, COUNT), 6);
        assert_eq!(balance(&home, 1900001), 18);
        assert_eq!(balance(&home, 1900145), 9);
        assert!(turn(&mut replay, &mut home, 3, &[listing(0, 400001, 3, 10, true, true, 3), listing(1, 1500000, 2, 20, true, false, 3)]).is_empty());
        assert_eq!(balance(&home, 400001), 27);
        assert_eq!(balance(&home, 1500000), 10);
        assert_eq!(home.helper_inventory[0][&1500000], 3);
        assert_eq!(balance(&home, 1900030), 0);
        assert_eq!(balance(&home, 1900028), 2);
        assert_eq!(balance(&home, 1900128), 2);
        assert_eq!(balance(&home, 1900129), 5);
        assert_eq!(balance(&home, 1900001), 18);
        assert_eq!(shop(&home).unwrap()["FreeAdTimer"]["TicksLeft"], ticks(300));
        assert!(home.roadside_stands[0].advertised && home.roadside_stands[1].advertised);
        assert_eq!(shop(&home).unwrap()["AdTimers"][0], ticks(180 * 60));
        let before = home.roadside_stands.clone();
        let rejected = turn(&mut replay, &mut home, 4, &[
            listing(2, 400001, 3, 11, false, true, 4),
            listing(2, 400001, 3, 10, true, true, 4),
            listing(2, 400001, 3, 10, false, false, 4),
            listing(2, 6100000, 1, 1, false, true, 4),
            collect(0, 4),
        ]);
        assert_eq!(rejected.len(), 5, "{rejected:?}");
        assert_eq!(home.roadside_stands, before);
        assert_eq!(balance(&home, 400001), 27);
        assert_eq!(balance(&home, 1900131), 0);
        let cash = balance(&home, 1900000);
        let request = GregPurchaseRequest { stand: 0, item: 400001, quantity: 3, price: 10 };
        assert!(purchase(&mut home, &request).unwrap());
        assert!(!purchase(&mut home, &request).unwrap());
        assert!(turn(&mut replay, &mut home, 5, &[collect(0, 5)]).is_empty());
        assert_eq!(balance(&home, 1900000), cash + 10);
        assert_eq!(balance(&home, 1900131), 0);
        assert_eq!(balance(&home, 1900024), 10);
        assert_eq!(balance(&home, 1900048), 10);
        assert_eq!(balance(&home, 1900049), 100);
        assert_eq!(home.roadside_stands[0], RoadsideStand::default());
        assert!(!turn(&mut replay, &mut home, 6, &[collect(0, 6)]).is_empty());
        assert_eq!(balance(&home, 1900000), cash + 10);
        home.validate().unwrap();
    }

    #[test]
    fn friend_gate_stand_is_added_when_the_client_uses_it() {
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.extend([(1900002, 14), (COUNT, 3), (400001, 30)]);
        let mut state = Replay::new(&home).unwrap();
        let list = |state: &mut Replay, home: &mut HomeData, index: u32| {
            let mut next = home.clone();
            state.market(&mut next, 32, &[json!(index), json!(400001), json!(1), json!(1), json!(false), json!(true), json!(1)])?;
            *home = next;
            anyhow::Ok(())
        };
        assert!(list(&mut state, &mut home, 4).is_err());
        list(&mut state, &mut home, 3).unwrap();
        assert_eq!((balance(&home, COUNT), balance(&home, FRIEND_COUNT), total(&home)), (3, 1, 4));
        assert_eq!(home.roadside_stands[3].item, 400001);
        assert_eq!(shop(&home).unwrap()["AITimer"].as_array().unwrap().len(), 4);
    }

    #[test]
    fn roadside_timer_scheduling_and_offline_catch_up() {
        let mut home = home();
        let mut replay = Replay::new(&home).unwrap();
        assert!(turn(&mut replay, &mut home, 1, &[
            listing(0, 400001, 3, 10, true, true, 1),
            listing(1, 1500000, 2, 10, false, true, 1),
        ]).is_empty());
        // The first stand receives the minimum delay from the second stand.
        let four_hours = ticks(4 * 3600);
        assert_eq!(shop(&home).unwrap()["AITimer"], json!([four_hours, -1, -1, -1]));
        advance(&mut home, ticks(180 * 60), false);
        assert!(!home.roadside_stands[0].advertised);
        assert_eq!(shop(&home).unwrap()["FreeAdTimer"], json!({}));
        let left = shop(&home).unwrap()["AITimer"][0].as_u64().unwrap();
        advance(&mut home, left, false);
        assert_eq!(shop(&home).unwrap()["AITimer"][0], 0);
        assert_eq!(home.roadside_stands[0].buyer, None);
        let saved = home.roadside_saved_at_ms.unwrap();
        let home = elapsed_home(home, saved + four_hours * 66);
        assert_eq!(home.roadside_stands[0].buyer, Some(GREG_ID));
        assert_eq!(home.roadside_stands[1].buyer, Some(GREG_ID));
        assert_eq!(balance(&home, 1900131), 0);
        assert_eq!(shop(&home).unwrap()["AITimer"], json!([-1,-1,-1,-1]));
    }

    #[test]
    fn old_stand_count_is_zero_and_legacy_listing_migrates() {
        let mut home = home();
        home.avatar_stats.remove(&COUNT);
        let mut replay = Replay::new(&home).unwrap();
        assert!(turn(&mut replay, &mut home, 1, &[buy(1)]).is_empty());
        assert_eq!(balance(&home, COUNT), 1);
        home.avatar_stats.insert(FRIEND_COUNT, 499);
        assert!(!turn(&mut replay, &mut home, 2, &[buy(2)]).is_empty());
        assert_eq!(balance(&home, COUNT), 1);
        let mut legacy = crate::game::starter::new_home().unwrap();
        legacy.avatar_stats.remove(&COUNT);
        legacy.replay_state["Market"]["Stands"]["2"] = json!({"ID":400001,"Amount":3,"Price":10,"Sold":false});
        migrate(&mut legacy).unwrap();
        assert_eq!(balance(&legacy, COUNT), 3);
        assert_eq!(legacy.roadside_stands[2].quantity, 3);
        assert!(legacy.replay_state.get("Market").is_none());
        legacy.validate().unwrap();
    }
}
