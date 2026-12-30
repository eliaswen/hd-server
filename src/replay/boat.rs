//! Own-farm boat orders. Crate selection has its own persistent random stream.
use super::*;
use extended::{bump, stat};
use rng::LogicRandom;
use chrono::{DateTime, Datelike, Timelike};

fn field(v: &Value, key: &str) -> u32 {
    v[key].as_u64().unwrap_or_default() as u32
}

fn generate(level: u32, seed: i32) -> Result<Value> {
    let row = level_row(level)?;
    let mut random = LogicRandom::new(seed);
    let mut range = |suffix: &str| -> Result<_> {
        let min = number(row, &format!("Min{suffix}"))?;
        let max = number(row, &format!("Max{suffix}"))?;
        ensure!(min > 0 && max >= min, "invalid boat range {suffix}");
        Ok((min + random.draw((max-min+1) as i32).unsigned_abs(), min, max))
    };
    let (raw, min, max) = range("CrateAmountInBoatOrder")?;
    let (types, ..) = range("GoodTypesInBoatOrder")?;
    let (total, ..) = range("BoatOrderValue")?;
    let lower = raw / types * types;
    let count = if lower + types <= max { lower + types } else if lower >= min { lower } else { raw };
    let mut pool = Vec::new();
    for class in [4,15,23,24,25,26,27,28,29,30,60,61,66,69,82,109,117,118,119,121,
                  101,129,145,153,166,167,168,169,176,177,202] {
        let Some(rows) = type_tables().get(&class).and_then(|name| tables().get(name)) else { continue };
        for (index, item) in named_data_rows(rows).enumerate() {
            let value = number(item, "BoatOrderValue")?;
            if value > 0 && number(item, "UnlockLevel")? <= level {
                pool.push((class*100000 + index as u32, &item["Name"], value));
            }
        }
    }
    let groups: Vec<BTreeSet<_>> = tables()["boats"].iter().filter_map(|r| r.get("BlackLists"))
        .map(|s| s.split(',').map(str::trim).collect()).collect();
    let mut used = BTreeSet::new();
    let mut crates = Vec::new();
    for i in 0..types {
        let (id, value) = loop {
            ensure!(!pool.is_empty(), "boat goods exhausted");
            let (id, name, value) = pool.remove(random.draw(pool.len() as i32).unsigned_abs() as usize);
            if groups.iter().any(|g| g.contains(name.as_str()) && !g.is_disjoint(&used)) { continue }
            used.insert(name.as_str());
            break (id, value);
        };
        let amount = total / count / value + 1;
        let n = count/types + if i == 0 { count%types } else { 0 };
        crates.extend(vec![json!({"data_global_id":id,"amount":amount,"completed":false,
                                 "gifted":false,"boosted":false}); n as usize]);
    }
    Ok(json!({"crate_array":crates,"total_value":total,"RandomSeed":random.state}))
}

fn score(order: &Value) -> Result<u32> {
    let mut sum = 0u64;
    for c in order["crate_array"].as_array().context("missing crates")? {
        sum += u64::from(number(definition(field(c,"data_global_id"))?, "Difficulty")?) * u64::from(field(c,"amount"));
    }
    let mut root = 0u64;
    while (root+1).pow(3) <= sum { root += 1 }
    Ok((root * 1800 / 1000) as u32)
}

fn change(b: &mut Value, state: u32, timer: u32) {
    b["State"] = json!(state);
    b["StateTimer"] = json!(timer);
}

fn full(b: &Value) -> bool {
    b["boat_order"]["crate_array"].as_array().is_some_and(|a| !a.is_empty() && a.iter().all(|c| c["completed"] == true))
}

fn finish(home: &mut HomeData, b: &mut Value) -> Result<()> {
    if full(b) {
        let row = level_row(*home.avatar_stats.get(&1900002).context("missing boat level")?)?;
        let stay = field(b,"StayTime");
        let minutes = (stay/1800).max(1);
        let left = stay.saturating_sub(field(b,"StateTimer"))/1800;
        let xp = field(&b["boat_order"],"total_value") * number(row,"BoatRewardMultiplier")? / ((stay/108000).max(1)*100);
        for (id, amount) in [(field(b,"VoucherRewardGlobalID"),1),(field(b,"RewardID"),field(b,"RewardCount"))] {
            if id != 0 { add(&mut home.avatar_stats,id,amount)?; }
        }
        if b["RewardPuzzlePiece"] == true {
            home.replay_state["PendingBoatPieces"] = json!(field(&home.replay_state,"PendingBoatPieces")+1);
        }
        if feature_enabled("BoatLeaderboard", home)? {
            bump(home,"BoatScore",score(&b["boat_order"])? + left*1000/minutes*17/1000)?;
        }
        bump(home,"BoatOrderCompleteCount",1)?;
        bump(home,"ConsecutiveBoatOrdersCompleted",1)?;
        award_home_xp(home,xp)?;
    } else {
        home.avatar_stats.insert(stat("ConsecutiveBoatOrdersCompleted")?,0);
    }
    home.avatar_stats.insert(stat("BoatOrderSharedCrateCount")?,0);
    change(b,2,0);
    Ok(())
}

pub(super) fn offline(home: &mut HomeData, units: u64) -> Result<()> {
    let Some(i) = home.c["Objects"].as_array().and_then(|a| a.iter().position(|o| o["ID"] == 5800000)) else { return Ok(()) };
    let mut b = home.c["Objects"][i].clone();
    let elapsed = field(&b,"StateTimer").saturating_add(units.saturating_mul(2).min(u32::MAX as u64) as u32);
    let stay = field(&b,"StayTime");
    match field(&b,"State") {
        1 => change(&mut b,1,elapsed),
        5 => change(&mut b,1,0),
        4 if elapsed >= stay => {
            b["StateTimer"] = json!(stay);
            let mut candidate = home.clone();
            finish(&mut candidate,&mut b)?;
            candidate.replay_state.as_object_mut().unwrap().remove("BoatHelp");
            *home = candidate;
            change(&mut b,1,elapsed-stay);
            b["create_order_next_tick"] = json!(true);
        }
        4 => change(&mut b,4,elapsed),
        _ => return Ok(()),
    }
    home.c["Objects"][i] = b;
    Ok(())
}

fn booster(extra: &Value, kind: &str, now: u32) -> Result<u32> {
    for active in extra["ActiveBoosters"].as_array().into_iter().flatten() {
        let id = field(active,"ID");
        if id/100000 == 17 && field(active,"ExpiresAt") > now {
            let row = definition(id)?;
            if row["BoosterType"] == kind { return number(row,"BoosterPercentage") }
        }
    }
    Ok(0)
}

impl Replay {
    fn arrival(&mut self, home: &HomeData, b: &mut Value, now: u32) -> Result<()> {
        let n = boosters::percentage(home, "EasierBoat", None)?.max(booster(&self.extra, "EasierBoat", now)?) / 100;
        self.boost_crates(b, n, false)
    }

    pub(super) fn change_boat_booster(&mut self, count: u32, remove: bool) -> Result<()> {
        if let Some(i) = self.objects.iter().position(|o| o.value["ID"] == 5800000) {
            let mut boat = self.objects[i].value.clone();
            if matches!(field(&boat, "State"), 3 | 4) {
                self.boost_crates(&mut boat, count, remove)?;
                self.objects[i].value = boat;
            }
        }
        Ok(())
    }

    fn boost_crates(&mut self, b: &mut Value, n: u32, restore: bool) -> Result<()> {
        let mut n = n;
        if restore {
            if let Some(crates) = b["boat_order"]["crate_array"].as_array_mut() {
                let restored = crates.iter_mut().filter(|c| c["boosted"] == true).count();
                for _ in 0..restored { self.shared_draw(crates.len() as i32)?; }
                for crate_ in crates.iter_mut().filter(|c| c["boosted"] == true) {
                    crate_["completed"] = json!(false);
                    crate_["boosted"] = json!(false);
                }
            }
            return Ok(());
        }
        if n == 0 { return Ok(()) }
        let crates = b["boat_order"]["crate_array"].as_array_mut().context("missing crates")?;
        ensure!(!crates.is_empty(),"empty boat");
        let available = crates.iter().filter(|crate_| crate_["completed"] != true).count() as u32;
        n = n.min(available);
        for _ in 0..n {
            let start = self.shared_draw(crates.len() as i32)? as usize;
            let order = (1..=crates.len()).map(|step| (start + step) % crates.len());
            let can_fill = |index: usize| crates[index]["completed"] != true;
            let unshared = order.clone().find(|&index| {
                can_fill(index) && !self.extra["BoatHelp"].as_array().into_iter()
                    .flatten().any(|row| row[0] == index)
            });
            if let Some(index) = unshared.or_else(|| order.clone().find(|&index| can_fill(index))) {
                crates[index]["completed"] = json!(true);
                crates[index]["boosted"] = json!(true);
            }
        }
        Ok(())
    }

    pub(super) fn shared_draw(&mut self, bound: i32) -> Result<u32> {
        let mut draws = self.worlds.iter_mut().map(|w| w.rng.draw(bound).unsigned_abs());
        let value = draws.next().context("world unavailable")?;
        draws.for_each(drop);
        Ok(value)
    }

    pub(super) fn prepare_boat(&mut self, home: &mut HomeData) -> Result<()> {
        if feature_enabled("FarmHelpers",home)? {
            if !self.objects.iter().any(|o| o.value["ID"] == 17800000) {
                self.create(json!({"ID":17800000,"Caretaker":{"State":0},"Miller":{"State":0}}))?;
            }
            if !self.objects.iter().any(|o| o.value["ID"] == 18200000) {
                self.create(json!({"ID":18200000}))?;
            }
        }
        if !feature_enabled("Boat",home)? { return Ok(()) }
        let i = self.objects.iter().position(|o| o.value["ID"] == 5800000);
        if i.is_some_and(|i| self.objects[i].value["boat_order"].is_object()) { return Ok(()) }
        let mut b = self.new_boat(home, self.clock as i32, self.clock)?;
        self.arrival(home,&mut b,self.clock)?;
        if let Some(i) = i { self.objects[i].value = b; } else { self.create(b)?; }
        Ok(())
    }

    /// Claiming the repaired dock adds the boat. It gets its first order in the
    /// same tick, after everything else has moved (0x31ea7e).
    pub(super) fn expect_first_boat(&mut self) -> Result<()> {
        if !self.objects.iter().any(|o| o.value["ID"] == 5800000) {
            self.create(json!({"ID":5800000,"X":-10,"Y":-10,"State":7,"StateTimer":0}))?;
        }
        Ok(())
    }

    fn new_boat(&mut self, home: &mut HomeData, seed: i32, now: u32) -> Result<Value> {
        let level = home.avatar_stats.get(&1900002).copied().unwrap_or(1);
        let row = level_row(level)?;
        let order = generate(level,seed)?;
        let min = number(row,"MinBoatStayTimeMinutes")?*1800;
        let max = number(row,"MaxBoatStayTimeMinutes")?*1800;
        let stay = min + LogicRandom::new(score(&order)? as i32).draw(((max-min)|1) as i32).unsigned_abs() + self.shared_draw(9001)?;
        let eta = number(row,"BoatETAMinutes")?*1800;
        let faster = boosters::percentage(home, "FasterBoat", None)?.max(booster(&self.extra,"FasterBoat",now)?);
        let mut b = json!({"ID":5800000,"X":-10,"Y":-10,"State":3,"StateTimer":0,"StayTime":stay,
            "Eta":eta.saturating_sub(eta*faster/100),"SpeededUp":false,"create_order_next_tick":false,
            "RewardPuzzlePiece":false,"boat_order":order});
        let bound = orders::voucher_weight(level)?;
        if bound > 0 {
            let draw = self.shared_draw(bound)?;
            b["VoucherRewardGlobalID"] = json!(7700000 + orders::pick_voucher(level, draw)?);
        }
        let stats = &mut home.avatar_stats;
        stats.insert(stat("BoatOrderCrateCount")?,order["crate_array"].as_array().unwrap().len() as u32);
        stats.insert(stat("BoatOrderSharedCrateCount")?,0);
        self.extra.as_object_mut().unwrap().remove("BoatHelp");
        let date = DateTime::from_timestamp(now.into(),0).unwrap();
        let day = now/86400;
        let end = stat("SpecialBoatCycleEndDay")?;
        let cycle = stat("SpecialRewardBoatsInCurrentCycle")?;
        let next = stat("BoatsUntilNextSpecialReward")?;
        let first = stat("FirstOfMonthSpecialBoatLastGenerated")?;
        let until = stats.get(&end).copied().unwrap_or(0);
        if until < day || (until == day && date.hour() >= 10) {
            stats.insert(end,day+7-date.weekday().num_days_from_monday());
            stats.insert(cycle,0);
            stats.insert(next,0);
        }
        let month = date.year() as u32 * 100 + date.month();
        let forced = date.day() == 1 && stats.get(&first) != Some(&month);
        if forced { stats.insert(first,month); }
        let remaining = stats.get(&next).copied().unwrap_or(0);
        let count = stats.get(&cycle).copied().unwrap_or(0);
        // No sanctuary is installed on standard server farms.
        let room = home.c.get("SanctuaryManager").is_some() && field(&self.extra,"PendingBoatPieces") < 432;
        let special = room && (forced || (count < 2 && remaining < 2));
        b["RewardPuzzlePiece"] = json!(special);
        if special && !forced {
            stats.insert(cycle,count+1);
            stats.insert(next,2+self.shared_draw(2)?);
        } else {
            stats.insert(next,remaining.saturating_sub(1));
        }
        Ok(b)
    }

    pub(super) fn advance_boat(&mut self, home: &mut HomeData, tick: u32) -> Result<()> {
        self.advance_boat_from(home, self.clock_tick, tick)
    }

    pub(super) fn advance_boat_from(&mut self, home: &mut HomeData, from: u32, tick: u32) -> Result<()> {
        let Some(i) = self.objects.iter().position(|o| o.value["ID"] == 5800000) else { return Ok(()) };
        let mut at = from;
        let mut b = self.objects[i].value.clone();
        let mut transitions = 0;
        while at < tick {
            if transitions >= 128 {
                self.rng_synchronized = false;
                self.objects[i].value = b;
                anyhow::bail!("boat catch-up limit exceeded");
            }
            transitions += 1;
            let state = field(&b,"State");
            let timer = field(&b,"StateTimer");
            let pending = b["create_order_next_tick"] == true;
            let fast = b["SpeededUp"] == true;
            let deadline = match state {
                _ if pending => 0,
                1 if !fast => field(&b,"Eta"),
                1 | 2 | 7 => 0,
                3 | 5 => 400,
                4 => field(&b,"StayTime"),
                _ => anyhow::bail!("unknown boat state {state}"),
            };
            let wait = deadline.saturating_sub(timer).max(1);
            if tick-at < wait {
                b["StateTimer"] = json!(timer + (tick-at));
                break;
            }
            at += wait;
            self.advance_world_to(at);
            if pending || matches!(state,2|7) {
                let seed = b["boat_order"]["RandomSeed"].as_i64().unwrap_or(self.clock.into()) as i32;
                b = self.new_boat(home,seed,world_rng::clock_at(self.clock,at))?;
                if pending { change(&mut b,1,timer.saturating_add(1)); }
                else if state == 2 { change(&mut b,5,0); }
            } else if state == 4 {
                b["StateTimer"] = json!(deadline);
                let mut candidate = home.clone();
                finish(&mut candidate,&mut b)?;
                self.extra.as_object_mut().unwrap().remove("BoatHelp");
                *home = candidate;
                if b["RewardPuzzlePiece"] == true { self.extra["PendingBoatPieces"] = home.replay_state["PendingBoatPieces"].clone(); }
            } else {
                change(&mut b,match state { 3 => 4, 5 if !fast => 1, _ => 3 },0);
                b["SpeededUp"] = json!(false);
            }
            if b["State"] == 3 { self.arrival(home,&mut b,world_rng::clock_at(self.clock,at))?; }
            for world in &mut self.worlds { world.boat_blocks_fish = matches!(field(&b,"State"),3|5); }
        }
        self.objects[i].value = b;
        Ok(())
    }

    pub(super) fn boat_command(&mut self, home: &mut HomeData, kind: u32, index: usize, scope: i32) -> Result<()> {
        let i = self.objects.iter().position(|o| o.value["ID"] == 5800000).context("no boat")?;
        let b = &mut self.objects[i].value;
        let state = field(b,"State");
        if kind == 58 {
            ensure!(matches!(state,1|2|5) && b["SpeededUp"] != true,"boat cannot be accelerated");
            let total = (field(b,"Eta")/30).max(1);
            let travel = match state { 1 => 400, 5 => 800, _ => 0 };
            let remaining = if travel == 0 { 0 } else { field(b,"Eta").saturating_add(travel).saturating_sub(field(b,"StateTimer")) };
            let left = (remaining/30).clamp(1,total);
            let price = number(level_row(*home.avatar_stats.get(&1900002).context("missing boat level")?)?,"BoatOrderSpeedUpPrice")?;
            spend_diamonds(&mut home.avatar_stats,(price*left).div_ceil(total).max(1))?;
            if state == 5 { b["SpeededUp"] = json!(true); } else {
                change(b,3,0);
                let mut arriving = b.take();
                self.arrival(home,&mut arriving,self.now())?;
                self.objects[i].value = arriving;
            }
            return Ok(())
        }
        ensure!(state == 4,"boat is not docked");
        if matches!(kind,55|57) {
            ensure!(full(b) == (kind == 55),"wrong boat completion state");
            finish(home,b)?;
            self.extra.as_object_mut().unwrap().remove("BoatHelp");
            if b["RewardPuzzlePiece"] == true { self.extra["PendingBoatPieces"] = home.replay_state["PendingBoatPieces"].clone(); }
            return Ok(())
        }
        let c = b["boat_order"]["crate_array"].get_mut(index).context("invalid crate")?;
        ensure!(c["completed"] != true,"crate already complete");
        if kind == 91 {
            ensure!(feature_enabled("SocialBoat",home)? && (scope == 1 || (scope == 2 && self.in_neighborhood && feature_enabled("Neighborhood",home)?)), "invalid boat help scope");
            let help = self.extra.as_object_mut().context("missing metadata")?.entry("BoatHelp").and_modify(|v| if v.is_null() { *v = json!([]) }).or_insert(json!([])).as_array_mut().context("invalid boat help")?;
            ensure!(!help.iter().any(|r| r[0] == index),"already requested");
            let limit = number(&tables()["boats"][0],if scope == 1 {"MaxSharedCrates"} else {"MaxSharedExtraNeighborhoodCrates"})?;
            ensure!(help.iter().filter(|r| r[1] == scope).count() < limit as usize,"boat help limit");
            help.push(json!([index,scope]));
            return bump(home,"BoatOrderSharedCrateCount",1)
        }
        let id = field(c,"data_global_id");
        let amount = field(c,"amount");
        let row = definition(id)?;
        let base = number(row,"OrderPrice")? * amount;
        let coins = base.saturating_add(boosters::bonus(base, boosters::percentage(home, "MoreCash", None)?));
        remove(&mut home.avatar_stats,id,amount)?;
        add(&mut home.avatar_stats,1900000,coins)?;
        bump(home,"CoinsEarnedFromBoatOrders",coins)?;
        bump(home,"BoatCrateCompleteCount",1)?;
        award_home_xp(home,number(row,"OrderExp")? * amount)?;
        c["completed"] = json!(true);
        if self.avatar_id != 0
            && let Some(record) = self.extra.get_mut("BoatHelp").and_then(Value::as_array_mut)
                .and_then(|records| records.iter_mut().find(|r| r[0] == index))
                .and_then(Value::as_array_mut)
        {
            record.resize(3, Value::Null);
            record[2] = help::account_json(self.avatar_id);
            let id = stat("BoatOrderSharedCrateCount")?;
            if let Some(count) = home.avatar_stats.get_mut(&id) { *count = count.saturating_sub(1); }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dock_and_send() {
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.insert(1900002,33);
        home.avatar_stats.insert(1900001,100);
        home.clock = 1700000000;
        let mut home = orders::prepare(home).unwrap();
        let mut replay = Replay::new(&home).unwrap();
        replay.advance_boat(&mut home,400).unwrap();
        replay.advance_to(400);
        let i = replay.objects.iter().position(|o| o.value["ID"] == 5800000).unwrap();
        let b = replay.objects[i].value.clone();
        assert_eq!(b["State"],4);
        // Older turns could save a null here after loading a crate.
        replay.extra["BoatHelp"] = Value::Null;
        replay.boat_command(&mut home,91,0,1).unwrap();
        assert!(replay.boat_command(&mut home,91,0,1).is_err());
        assert!(replay.boat_command(&mut home,55,0,0).is_err());
        let mut coins = home.avatar_stats[&1900000];
        for (index,c) in b["boat_order"]["crate_array"].as_array().unwrap().iter().enumerate() {
            let id = field(c,"data_global_id");
            let amount = field(c,"amount");
            home.avatar_stats.insert(id,amount);
            coins += amount*number(definition(id).unwrap(),"OrderPrice").unwrap();
            replay.extended_command(&mut home,56,&[json!(index),json!(true)]).unwrap();
            assert_eq!(home.avatar_stats[&id],0);
            assert_eq!(home.avatar_stats[&1900000],coins);
            assert_eq!(home.avatar_stats[&stat("BoatCrateCompleteCount").unwrap()],index as u32+1);
            assert!(replay.boat_command(&mut home,56,index,0).is_err());
        }
        replay.save_objects(&mut home);
        let mut expired = home.clone();
        offline(&mut expired,2000000).unwrap();
        assert_eq!(expired.avatar_stats[&stat("BoatOrderCompleteCount").unwrap()],1);
        assert!(replay.boat_command(&mut home,57,0,0).is_err());
        replay.boat_command(&mut home,55,0,0).unwrap();
        assert_eq!(home.avatar_stats[&field(&b,"VoucherRewardGlobalID")],1);
        replay.advance_boat(&mut home,401).unwrap();
        replay.advance_to(401);
        assert_eq!(replay.objects[i].value["State"],5);
        replay.boat_command(&mut home,58,0,0).unwrap();
        replay.advance_boat(&mut home,1201).unwrap();
        assert_eq!(replay.objects[i].value["State"],4);
        replay.boat_command(&mut home,57,0,0).unwrap();
        assert_eq!(home.avatar_stats[&stat("ConsecutiveBoatOrdersCompleted").unwrap()],0);
    }

    #[test]
    fn private_sequence() {
        let order = generate(100,-1727281423).unwrap();
        assert_eq!(order["total_value"],784);
        assert_eq!(order["RandomSeed"],-1702189339);
        let items: Vec<_> = order["crate_array"].as_array().unwrap().iter()
            .map(|c| (field(c,"data_global_id"),field(c,"amount"))).collect();
        assert_eq!(items,[(3000001,3),(12900000,2),(400014,15)].into_iter().flat_map(|x| [x;3]).collect::<Vec<_>>());
        assert_eq!(LogicRandom::new(score(&order).unwrap() as i32).draw(648001),1904833-7862-1296000);
    }
}
