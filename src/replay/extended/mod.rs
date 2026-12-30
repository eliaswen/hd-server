//! Partial-effect replay. Unknown sub-effects warn; known effects commit.
use super::*;
mod forest;
pub(crate) mod market;
pub(super) mod purchases;
mod tom;
mod upgrades;
mod wheel;

/// Integer field `i` of a command.
pub(super) fn int(f: &[Value], i: usize) -> Result<i32> {
    f.get(i)
        .and_then(Value::as_i64)
        .and_then(|v| i32::try_from(v).ok())
        .context("expected command integer")
}
pub(super) fn ids() -> &'static BTreeMap<String, u32> {
    static IDS: OnceLock<BTreeMap<String, u32>> = OnceLock::new();
    IDS.get_or_init(|| {
        serde_json::from_str(&crate::data::resource_data::load("money-ids.json")).unwrap()
    })
}
pub(super) fn preload() {
    ids();
}
pub(super) fn stat(name: &str) -> Result<u32> {
    ids()
    .get(name)
    .copied()
    .with_context(|| format!("unknown money row {name}"))
}
pub(super) fn bump(home: &mut HomeData, name: &str, n: u32) -> Result<()> {
    add(&mut home.avatar_stats, stat(name)?, n)
}
/// Whether the bonus drop can grant this item: an `events` row rewards it.
/// Farms on resources generated before the table was kept answer false.
fn droppable(id: u32) -> bool {
    tables().get("events").is_some_and(|rows| {
        rows.iter().any(|row| {
            row.get("GoodReward")
                .filter(|name| !name.is_empty())
                .and_then(|name| crate::game::starter::resolve(name).ok())
                .is_some_and(|(item, _)| item == id)
        })
    })
}

/// Unlocked bonus drops as (item, amount, weight). Players are split over the
/// `Group1..N` weight columns by the low word of their avatar ID (0x641ace).
fn drop_weights(avatar_id: u32, level: u32) -> Result<Vec<(u32, u32, u32)>> {
    let rows = tables().get("events").context("events table missing; regenerate resources")?;
    let groups = rows.first().map_or(0, |row| row.keys().filter(|key| key.starts_with("Group")).count());
    ensure!(groups > 0, "events table has no weight groups");
    let column = format!("Group{}", avatar_id as usize % groups + 1);
    let mut items = Vec::new();
    for row in rows.iter().filter(|row| row.get("GoodReward").is_some_and(|name| !name.is_empty())) {
        let (item, _) = crate::game::starter::resolve(&row["GoodReward"])?;
        if number(definition(item)?, "UnlockLevel")? <= level {
            items.push((item, number(row, "GoodAmount")?, number(row, &column)?));
        }
    }
    Ok(items)
}

pub(super) fn continuation_rows(
    table: &'static [Row],
    base: &'static Row,
) -> Result<impl Iterator<Item = &'static Row>> {
    let offset = table
        .iter()
        .position(|row| std::ptr::eq(row, base))
        .context("base row missing")?;
    Ok(table[offset + 1..]
        .iter()
        .take_while(|row| row.get("Name").is_none_or(String::is_empty)))
}

impl Replay {
    /// Notes that some effects of the running command are not known.
    pub(super) fn unknown(&mut self, detail: impl Into<String>) {
        self.warnings.push((NoteKind::Partial, detail.into()));
    }
    /// Notes that the running command is not implemented.
    pub(super) fn unsupported(&mut self, detail: impl Into<String>) {
        self.warnings.push((NoteKind::Unsupported, detail.into()));
    }
    fn spend_tool(&mut self, home: &mut HomeData, row: &Row, key: &str) -> Result<()> {
        if let Some(name) = row.get(key).filter(|name| !name.is_empty()) {
            let amount = number(row, &format!("{key}Amount"))?;
            ensure!(amount > 0, "missing collection tool amount for {name}");
            let (id, _) = crate::game::starter::resolve(name)?;
            self.spend_item(home, id, amount)?;
        }
        Ok(())
    }
    /// Bonus drop rule (0x679caa), run after the action's XP. Below the
    /// level's `EventCounterClicks` the counter goes up by `increment`, which
    /// is 0 for finished products. At or above it the client draws one item
    /// from its shared world RNG. A full barn or the daily `MaxEvents` limit
    /// stops the award and keeps the counter, but only after the draw.
    pub(super) fn drop_counter(&mut self, home: &mut HomeData, counter: &str, increment: u32) -> Result<()> {
        self.drop_counter_to(home, counter, increment, false)
    }

    pub(super) fn drop_counter_to(&mut self, home: &mut HomeData, counter: &str, increment: u32, helper: bool) -> Result<()> {
        for world in &mut self.worlds { world.level_up(&home.avatar_stats); }
        let level = home.avatar_stats.get(&1900002).copied().unwrap_or(1);
        let row = level_row(level)?;
        let id = stat(counter)?;
        if !row.contains_key("EventCounterClicks") {
            self.unknown("EventCounterClicks missing; regenerate resources. Drop counter only incremented");
            return if increment > 0 { add(&mut home.avatar_stats, id, increment) } else { Ok(()) };
        }
        if home.avatar_stats.get(&id).copied().unwrap_or(0) < number(row, "EventCounterClicks")? {
            return if increment > 0 { add(&mut home.avatar_stats, id, increment) } else { Ok(()) };
        }
        let items = drop_weights(self.avatar_id as u32, level)?;
        let total: u32 = items.iter().map(|(_, _, weight)| weight).sum();
        if total == 0 {
            return Ok(());
        }
        let mut picks = Vec::new();
        for world in &mut self.worlds {
            let mut ticket = world.rng.draw(i32::try_from(total)?) as u32;
            let pick = items.iter().find(|(_, _, weight)| {
                let hit = ticket < *weight;
                ticket = ticket.saturating_sub(*weight);
                hit
            });
            picks.extend(pick.map(|(item, amount, _)| (*item, *amount)));
        }
        let today = home.avatar_stats.get(&stat("DailyEventCountToday")?).copied().unwrap_or(0);
        let limited = feature_enabled("EventCheck", home)? && today >= number(row, "MaxEvents")?;
        if self.is_town() && !limited {
            // The town's generator is not followed, so the item stays unknown
            // until the player spends it. A full barn keeps the counter.
            if !production::storage_room(home, items[0].0, items[0].1)? { return Ok(()); }
            home.avatar_stats.insert(id, 0);
            market::day_counter(home, stat("DailyEventCountLastDayIndex")?, stat("DailyEventCountToday")?,
                stat("DailyEventMostEventsInDay")?, 1)?;
            let pending = self.extra["PendingDrops"].as_u64().unwrap_or(0);
            self.extra["PendingDrops"] = json!(pending + 1);
            return Ok(());
        }
        if limited { return Ok(()); }
        let (item, amount) = *picks.first().context("no world RNG prediction for bonus drop")?;
        let certain = picks.iter().all(|pick| *pick == (item, amount));
        let routed = if helper { self.helper_drop(item, amount, certain) } else { None };
        if routed == Some(false) || (routed.is_none() && !production::storage_room(home, item, amount)?) {
            return Ok(());
        }
        home.avatar_stats.insert(id, 0);
        market::day_counter(home, stat("DailyEventCountLastDayIndex")?, stat("DailyEventCountToday")?,
            stat("DailyEventMostEventsInDay")?, 1)?;
        if routed.is_some() { return Ok(()); }
        let pending = self.extra["PendingDrops"].as_u64().unwrap_or(0);
        self.extra["PendingDrops"] = json!(pending + u64::from(amount));
        // Startup schedules that disagree leave the item unknown.
        if certain {
            self.turn_drops.extend(std::iter::repeat_n(item, amount as usize));
        }
        Ok(())
    }
    /// Credits this turn's predicted drops once its checksum confirms the RNG
    /// prediction. Unconfirmed drops stay pending; see `spend_item`.
    pub(crate) fn settle_drops(&mut self, home: &mut HomeData, confirmed: bool) -> Result<()> {
        self.confirm_world(home);
        let drops = std::mem::take(&mut self.turn_drops);
        if !confirmed || drops.is_empty() {
            return Ok(());
        }
        let pending = self.extra["PendingDrops"].as_u64().unwrap_or(0);
        for item in &drops {
            add(&mut home.avatar_stats, *item, 1)?;
        }
        self.extra["PendingDrops"] = json!(pending.saturating_sub(drops.len() as u64));
        home.replay_state["PendingDrops"] = self.extra["PendingDrops"].clone();
        tracing::debug!(?drops, "credited bonus drops confirmed by the turn checksum");
        Ok(())
    }
    /// Removes items, first crediting a missing droppable item from pending
    /// bonus drops: the client may hold it from a drop the server could only
    /// count. Every drop is one item, so one pending drop covers one unit.
    pub(super) fn spend_item(&mut self, home: &mut HomeData, id: u32, amount: u32) -> Result<()> {
        let held = home.avatar_stats.get(&id).copied().unwrap_or(0);
        if held < amount && droppable(id) {
            let missing = amount - held;
            let pending = self.extra["PendingDrops"].as_u64().unwrap_or(0);
            if pending >= u64::from(missing) {
                self.extra["PendingDrops"] = json!(pending - u64::from(missing));
                // Do not credit the same drop again when the turn settles.
                for _ in 0..missing {
                    if let Some(i) = self.turn_drops.iter().position(|item| *item == id) {
                        self.turn_drops.remove(i);
                    }
                }
                add(&mut home.avatar_stats, id, missing)?;
                self.unknown(format!("{missing} of data ID {id} taken from pending bonus drops"));
            }
        }
        remove(&mut home.avatar_stats, id, amount)
    }
    fn bits(&mut self, kind: u32, row: u32, set: bool) -> Result<()> {
        let (_, _, rows, _, count) = crate::game::starter::layout()
            .iter()
            .find(|r| r.0 == kind)
            .context("unknown bitset type")?;
        ensure!((row as usize) < *rows, "bitset row out of bounds");
        if !self.extra["Bits"].is_object() {
            self.extra["Bits"] = json!({});
        }
        let key = kind.to_string();
        let mut words: Vec<u32> = serde_json::from_value(self.extra["Bits"][&key].clone())
            .unwrap_or_else(|_| vec![0; *count]);
        ensure!(words.len() == *count, "incorrect saved bitset length");
        let word = &mut words[row as usize / 32];
        let mask = 1 << (row % 32);
        if set {
            *word |= mask;
        } else {
            *word &= !mask;
        }
        self.extra["Bits"][&key] = json!(words);
        Ok(())
    }
    fn generic_cost(&mut self, home: &mut HomeData, row: &Row, timer: &Value) -> Result<()> {
        let total = duration(row)?.max(1) as u64;
        let remaining = (timers::remaining(timer) * 66 / 1000).max(1);
        let cost = if home.avatar_stats.get(&1900002).copied().unwrap_or(1)
            < replay_config()["FREE_DIAMOND_SPEED_UP_BEFORE_LEVEL"]
        {
            0
        } else {
            (u64::from(number(row, "InstantComplete")?) * remaining)
                .div_ceil(total)
                .max(1)
                .try_into()?
        };
        spend_diamonds(&mut home.avatar_stats, cost)
    }
    pub(super) fn extended_command(
        &mut self,
        home: &mut HomeData,
        kind: u32,
        f: &[Value],
    ) -> Result<bool> {
        let arg = |i: usize| int(f, i);
        match kind {
            // Only moves the animals; see `World::update_objects`.
            6 => {}
            42 => {}
            7 => {
                let id = u32::try_from(arg(0)?)?;
                ensure!(id / 100000 == 17, "field booster data required");
                definition(id)?;
                let target = self.position(arg(1)?)?;
                ensure!(self.objects[target].instance / 100000 == 4, "field target required");
                remove(&mut home.avatar_stats, id, 1)?;

            }
            8 => self.buy_field_item(home, f)?,
            11 => self.upgrade(home, f)?,
            18..=20 => self.forest(home, kind, f)?,
            30..=32 | 36 | 37 => self.market(home, kind, f)?,
            39 => self.buy_goods(home, f)?,
            44 | 45 | 46 | 48 => self.mystery_command(home, kind, arg(0)?)?,
            54 => {
                let i = self.position(arg(0)?)?;
                if self.objects[i].instance / 100000 == 45 {
                    self.objects.remove(i);
                } else {
                    self.unknown("generic removal target class has no verified removal rules");
                }
            }
            47 => anyhow::bail!("AI roadside purchase requires a loaded Greg visit"),
            49 => {
                home.avatar_stats.insert(stat("AppRateState")?, u32::try_from(arg(0)?)?);
            }
            50 => {
                // The first field is a behavior; the client draws the row.
                let behavior = arg(0)?;
                ensure!((0..5).contains(&behavior), "ambient behavior not spawnable");
                let x = arg(1)?;
                let y = arg(2)?;
                // The client counts the animals in the world (0x31aad2), not the
                // saved ones: some have left, and spawned waves are never saved.
                let limit = replay_config()["MaxAmbientAnimals"] as usize;
                ensure!(self.worlds.first().is_some_and(|world| world.ambient_count() < limit), "ambient list full");
                let mut row = None;
                for world in self.worlds.iter_mut().filter(|world| world.ambient_count() < limit) {
                    let pick = world.ambient_row(behavior);
                    row = row.or(pick);
                }
                let row = row.context("ambient behavior has no row")?;
                self.create(json!({
                    "ID":4500000+row,"X":x/512,"Y":y/512,"AccurateX":x,"AccurateY":y
                }
                ))?;
            }
            51 => {
                self.claim_achievement(home, u32::try_from(arg(0)?)?)?;
            }
            52 => {
                spend_diamonds(&mut home.avatar_stats, replay_config()["RoadsideShopStandAdvertisementDiamondPrice"])?;
                bump(home, "AdvertisementDiamondPurchases", 1)?;
            }
            55..=58 | 91 => {
                let index = if matches!(kind,56|91) { usize::try_from(arg(0)?)? } else { 0 };
                self.boat_command(home, kind, index, if kind == 91 { arg(1)? } else { 0 })?;
            }
            180 => bump(home, "NoticeDialogToSPrivacyPolicyDisplayed", 1)?,
            97 => {
                ensure!(feature_enabled("ToolOffers",home)? && home.avatar_stats.get(&1900070).copied().unwrap_or(0) > 0
                    && home.avatar_stats.get(&1900071).copied().unwrap_or(0) == 0, "inactive tool offer");
                let id = *home.avatar_stats.get(&1900069).context("missing offer")?;
                ensure!(id/100000 == 85, "invalid offer");
                let row = definition(id)?;
                let item = crate::game::starter::resolve(&row["Tool"])?.0;
                spend_diamonds(&mut home.avatar_stats,number(row,"DiscountPrice")?)?;
                add(&mut home.avatar_stats,item,number(row,"Amount")?)?;
                home.avatar_stats.insert(1900071,1);
            }
            204 => self.hire_helper(home,arg(0)?,arg(1)?)?,
            259 => self.truck_help(usize::try_from(arg(0)?)?,arg(1)?)?,
            68..=75 | 99 | 132 => self.tom(home, kind, f)?,
            79..=83 => self.wheel(home, kind)?,
            100 => self.unknown("coin package amount unresolved; diamond and coin balances left unchanged"),
            59..=63 | 65 | 66 => self.tree(home, kind, f)?,
            64 => self.start_mining(home, arg(0)?)?,
            67 => {
                let flag = f.first().and_then(Value::as_bool).context("expected reward flag")?;
                home.avatar_stats.insert(stat("FacebookLoginRewardGiven")?, u32::from(flag));
            }
            90 => {
                let id = u32::try_from(arg(0)?)?;
                let kind = id / 100000;
                ensure!([80, 133].contains(&kind), "land expansion area required");
                let row = id % 100000;
                let key = kind.to_string();
                let word = self.extra["Bits"][&key].get((row / 32) as usize).and_then(Value::as_u64).unwrap_or(0);
                if word & (1 << (row % 32)) == 0 {
                    let base = definition(id)?;
                    let table = &tables()[&type_tables()[&kind]];
                    for row in std::iter::once(base).chain(continuation_rows(table, base)?) {
                        self.spend_tool(home, row, "CollectionTool")?;
                        self.spend_tool(home, row, "LimitedCollectionTool")?;
                    }
                    self.bits(kind, row, true)?;
                    if let Some(entry) = self.land_tools.iter_mut().find(|entry| entry.0 == id) { entry.1 = 0; }
                }
            }
            92 | 95 => {
                home.avatar_stats.insert(stat(if kind == 92 { "FBRequirementIgnored" } else { "FacebookAdClicked" })?, 1);
            }
            101 => {
                let hash = arg(0)?;
                if let Ok(hash) = u32::try_from(hash) {
                    home.avatar_stats.insert(stat("LastOpenedFriendLeaderboardHash")?, hash);
                }
                self.extra["LastOpenedFriendLeaderboardHash"] = json!(hash);
                if hash < 0 {
                    home.avatar_stats.remove(&stat("LastOpenedFriendLeaderboardHash")?);
                    self.unknown("signed leaderboard hash saved in replay metadata; outgoing stat encoding is unsigned");
                }
            }
            // Membership state is authoritative in Store. Echoes and kick
            // requests have no independent farm replay effect.
            134..=138 => {}
            131 => {
                let id = arg(0)? as u32;
                let table = arg(1)? as u32;
                ensure!([115, 120].contains(&table) && id / 100000 == table, "invalid settings bit type");
                self.bits(table, id % 100000, f[2] == true)?;
            }
            211 => {
                let opt_in = f.get(2).and_then(Value::as_bool).context("expected derby opt-in flag")?;
                self.extra["NeighborhoodDerbyOptIn"] = json!(opt_in);
                self.unknown("derby opt-in saved in replay metadata; neighborhood membership and wire bit mapping unresolved");
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    pub(super) fn run(state: &mut Replay, home: &mut HomeData, kind: u32, fields: Vec<Value>) {
        state
            .execute(
                home,
                &TurnCommand::Schema {
                    command_type: kind,
                    fields,
                    raw: vec![],
                },
            )
            .unwrap();
    }

    #[test]
    fn help_offer_trial_and_notice() {
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.extend([(1900002,33),(1900001,100),(1900069,8500000),(1900070,500)]);
        let mut home = orders::prepare(home).unwrap();
        let mut replay = Replay::new(&home).unwrap();
        run(&mut replay,&mut home,180,vec![]);
        run(&mut replay,&mut home,186,vec![]);
        assert_eq!(home.avatar_stats[&1900150],1);
        run(&mut replay,&mut home,97,vec![]);
        assert_eq!(home.avatar_stats[&1900001],64);
        assert!(replay.extended_command(&mut home,97,&[]).is_err());
        run(&mut replay,&mut home,204,vec![json!(1),json!(-1)]);
        assert!(replay.hire_helper(&mut home,1,-1).is_err());
        for i in 0..3 { replay.truck_help(i,1).unwrap(); }
        assert!(replay.truck_help(3,1).is_err());
        replay.in_neighborhood = true;
        replay.truck_help(3,2).unwrap();
        replay.save_objects(&mut home);
        assert_eq!(home.message().truck_help.len(),4);
        let house = home.c["Objects"].as_array().unwrap().iter().find(|o| o["ID"] == 17800000).unwrap();
        assert_eq!(house["Miller"]["Timer"],timers::new(7*86400));
    }

    #[test]
    fn _buy_feed_list_then_feed_and_persist_settings_ambient() {
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.insert(1900001, 10);
        let mut state = Replay::new(&home).unwrap();
        run(
            &mut state,
            &mut home,
            39,
            vec![
                json!([[1600000, 1]]),
                json!(-27),
                json!(-1),
                json!(-1),
                json!(1),
            ],
        );
        assert_eq!(home.avatar_stats[&1600000], 10);
        assert_eq!(home.avatar_stats[&1900001], 8);
        run(
            &mut state,
            &mut home,
            131,
            vec![json!(12000003), json!(120), json!(true), json!(2)],
        );
        run(
            &mut state,
            &mut home,
            50,
            vec![
                json!(1),
                json!(-1875),
                json!(11110),
                json!(0),
                json!(0),
                json!(false),
                json!(3),
            ],
        );
        let last = home.c["Objects"].as_array().unwrap().last().unwrap();
        assert_eq!(
            last,
            &json!({"ID":4500004,"X":-3,"Y":21,"AccurateX":-1875,"AccurateY":11110})
        );
        let message = home.message();
        assert_eq!(message.unlocked[&120], [8]);
        use crate::protocol::Message;
        assert_eq!(
            crate::protocol::messages::OwnHomeData::from_bytes(&message.to_bytes()).unwrap(),
            message
        );
        let saved: HomeData = serde_json::from_slice(&serde_json::to_vec(&home).unwrap()).unwrap();
        let mut replay = Replay::new(&saved).unwrap();
        let mut saved = saved;
        run(
            &mut replay,
            &mut saved,
            131,
            vec![json!(12000003), json!(120), json!(false), json!(4)],
        );
        assert!(!saved.message().unlocked.contains_key(&120));
    }

    pub(super) fn schema(kind: u32, fields: Vec<Value>) -> TurnCommand {
        TurnCommand::Schema { command_type: kind, fields, raw: vec![] }
    }
}

impl Replay {
    fn hire_helper(&mut self, home: &mut HomeData, helper: i32, option: i32) -> Result<()> {
        let house = &mut self.objects.iter_mut().find(|o| o.value["ID"] == 17800000).context("helper house missing")?.value;
        let key = match helper { 0 => "Caretaker", 1 => "Miller", _ => anyhow::bail!("invalid helper") };
        let saved = &mut house[key];
        let state = saved["State"].as_u64().unwrap_or(0);
        ensure!(state != 2 && (-1..=2).contains(&option) && feature_enabled("FarmHelpers",home)?, "helper unavailable");
        ensure!((state == 0) == (option == -1),"invalid trial selection");
        let rows = &tables()["helpers"];
        let base = rows.iter().position(|r| r["Name"] == key).context("missing helper definition")?;
        let first = &rows[base];
        let days = if option == -1 {
            number(first,"FirstTryHireDays")?
        } else {
            let row = &rows[base+option as usize];
            let mut price = number(row,"DiamondPrice")?;
            if state == 3 && option != 2 { price = (price*(100-number(first,"DiscountPercent")?)/100).max(1); }
            if state == 4 && option == 2 { price = 0; }
            if price > 0 { spend_diamonds(&mut home.avatar_stats,price)?; }
            number(row,"HireDays")?
        };
        if state == 3 {
            saved["Offer"] = json!((saved["Offer"].as_u64().unwrap_or(0)+1).min(2));
        } else {
            saved["Orders"] = json!([]);
        }
        saved["BoosterPendingState"] = json!(-1);
        saved["OfferDeclined"] = json!(false);
        saved["State"] = json!(2);
        saved["Timer"] = timers::new(days*86400);
        saved["Version"] = json!(number(first,"Version")?);

        Ok(())
    }

    fn truck_help(&mut self, index: usize, scope: i32) -> Result<()> {
        let day = self.now()/86400;
        let hid = self.clock.wrapping_mul(1000).wrapping_add(self.clock_tick.wrapping_mul(33));
        // The client materializes the truck on load even on legacy saves.
        if !self.objects.iter().any(|o| o.value["ID"] == 200000) {
            self.create(json!({"ID":200000,"X":17,"Y":21,"State":1,"VoucherCount":1}))?;
        }
        let board = &mut self.objects.iter_mut().find(|o| o.value["ID"] == 3200000).context("missing board")?.value;
        let orders = board["Orders"].as_array().context("missing orders")?;
        let order = orders.get(index).context("invalid slot")?;
        ensure!(order["Datas"].as_array().is_some_and(|a| !a.is_empty()) && !matches!(order["HRD"].as_u64(),Some(1|2)), "order unavailable");
        ensure!(scope == 1 || (scope == 2 && self.in_neighborhood),"invalid truck help scope");
        let limit = 3 + usize::from(self.in_neighborhood);
        let count = if board["LastHelpRequestDayIndex"] == day { board["LastHelpRequestCount"].as_u64().unwrap_or(0) } else { 0 };
        ensure!(orders.iter().filter(|o| matches!(o["HRD"].as_u64(),Some(1|2))).count() < limit && count < limit as u64,"truck help limit");
        board["Orders"][index]["HID"] = json!(hid as i32);
        board["Orders"][index]["HRD"] = json!(scope);
        board["LastHelpRequestDayIndex"] = json!(day);
        board["LastHelpRequestCount"] = json!(count+1);
        Ok(())
    }
}
