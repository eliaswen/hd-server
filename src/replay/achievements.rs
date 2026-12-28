//! Achievement cells and progress use avatar sparse stat map 0. Unknown action
//! storage is deliberately left alone; no guessed farm JSON keys are emitted.
use super::*;

pub(crate) const FB_SCORE: u32 = 1900004;
const BUILDINGS_CONSTRUCTED: u32 = 1900029;

fn counter(action: &str) -> Option<(u32, u32)> {
    Some((
        match action {
            "DecosWorth" => 23,
            "CarOrders" => 22,
            "RoadsideShopSalesWorth" => 24,
            "PeopleOrders" => 25,
            "BuildBuildings" => 29,
            "PlaceNewspaperAd" => 28,
            "EarnCoinsFromBoat" => 36,
            "CompleteConsecutiveBoatOrders" => 37,
            "PickFruits" => 38,
            "PickBerries" => 39,
            "ReviveFruitTrees" => 40,
            "FeedPet" => 65,
            "SocialBoat" => 66,
            "SportsFisher" => 78,
            "BigGameFisher" => return Some((1900079, 1000)),
            "FishFarmer" => 80,
            "FishermansFriend" => 81,
            "LobsterTails" => 97,
            "LobsterPool" => 98,
            "Visitors" => 109,
            "ServiceBuildings" => 110,
            "DuckDown" => 141,
            "DuckSalon" => 142,
            "Honeycombs" => 146,
            "DerbyPoints" => 148,
            "DerbyTasks" => 149,
            "DerbyLeagueStartXTimes" => 152,
            "Donate" => 163,
            "SanctuaryAnimalsFed" => 175,
            "DerbyBingoLines" => 184,
            _ => return None,
        } + 1900000,
        1,
    ))
}

/// Farm JSON list of collected goods, one number per row of the good's table.
/// The client loads and saves these lists with the farm.
fn product_list(good: u32) -> Option<&'static str> {
    match good / 100000 {
        15 => Some("CreatedAnimalProducts"),
        64 => Some("MineProducts"),
        65 => Some("SmelterProducts"),
        _ => None,
    }
}

fn products(home: &HomeData, good: u32) -> u32 {
    product_list(good).map_or(0, |list| home.c[list][good as usize % 100000].as_u64().unwrap_or(0) as u32)
}

/// Counts one collection of an animal product, ore or bar; ignores other goods.
pub(super) fn count_product(home: &mut HomeData, good: u32) {
    let Some(list) = product_list(good) else { return };
    let index = good as usize % 100000;
    let count = products(home, good).saturating_add(1);
    if !home.c[list].is_array() { home.c[list] = json!([]); }
    let Some(counts) = home.c[list].as_array_mut() else { return };
    if counts.len() <= index { counts.resize(index + 1, json!(0)); }
    counts[index] = json!(count);
}

/// Events of the timed objectives. The client keeps one list per kind in the
/// farm JSON, `TimeLists`, with the age of each event in 66 ms updates, oldest
/// first. All tiers of a kind share it (0x591eb6, 0x3f2bba).
#[derive(Clone, Copy)]
pub(super) enum Timed {
    Harvest = 5,
    AnimalGoods = 6,
    CarOrders = 7,
}

const TIME_LISTS: &str = "TimeLists";

fn timed(action: &str) -> Option<Timed> {
    match action {
        "TurboHarvest" => Some(Timed::Harvest),
        "TurboCollectAnimalGoods" => Some(Timed::AnimalGoods),
        "TurboCarOrders" => Some(Timed::CarOrders),
        _ => None,
    }
}

/// ID, kind, target and time limit in updates of every timed tier.
fn timed_tiers() -> impl Iterator<Item = (u32, Timed, usize, u64)> {
    tables()["achievements"]
        .iter()
        .filter(|row| row.get("Name").is_some_and(|name| !name.is_empty()))
        .enumerate()
        .filter_map(|(index, row)| {
            let kind = timed(row.get("Action")?)?;
            let limit = u64::from(number(row, "MinutesLimit").ok()?) * 60 * 1000 / 66;
            Some((5900000 + index as u32, kind, number(row, "ActionCount").ok()? as usize, limit))
        })
}

fn time_list(home: &mut HomeData, kind: Timed) -> Option<&mut Vec<Value>> {
    home.c.get_mut(TIME_LISTS)?.as_array_mut()?.iter_mut()
        .find(|list| list["Action"] == kind as u32)?
        .get_mut("List")?.as_array_mut()
}

pub(super) fn count_timed(home: &mut HomeData, kind: Timed) {
    let capacity = timed_tiers().filter(|tier| tier.1 as u32 == kind as u32).map(|tier| tier.2).max().unwrap_or(0);
    if time_list(home, kind).is_none() {
        if !home.c[TIME_LISTS].is_array() { home.c[TIME_LISTS] = json!([]); }
        if let Some(lists) = home.c[TIME_LISTS].as_array_mut() {
            lists.retain(|list| list["Action"] != kind as u32);
            lists.push(json!({"Action": kind as u32, "List": []}));
        }
    }
    let Some(ages) = time_list(home, kind) else { return };
    if ages.len() >= capacity { ages.drain(..=ages.len() - capacity); }
    ages.push(json!(0));
}

pub(super) fn has_timed_events(home: &HomeData) -> bool {
    home.c[TIME_LISTS].as_array().into_iter().flatten()
        .any(|list| list["List"].as_array().is_some_and(|ages| !ages.is_empty()))
}

/// Ages all events and drops those older than the longest limit of their kind.
pub(super) fn age_timed(home: &mut HomeData, updates: u64) {
    for kind in [Timed::Harvest, Timed::AnimalGoods, Timed::CarOrders] {
        let window = timed_tiers().filter(|tier| tier.1 as u32 == kind as u32).map(|tier| tier.3).max().unwrap_or(0);
        let Some(ages) = time_list(home, kind) else { continue };
        ages.retain_mut(|age| {
            let next = age.as_u64().unwrap_or(u64::MAX).saturating_add(updates);
            *age = json!(next);
            next < window
        });
    }
}

/// Runs the farm updates between two client ticks. The client updates on odd
/// ticks, after that tick's commands, and checks the tiers in table order. A
/// completed tier empties the list, so the next one starts over (0xf8c3e).
pub(super) fn advance_timed(home: &mut HomeData, from: u32, to: u32) {
    let updates = u64::from((to / 2).saturating_sub(from / 2));
    if updates == 0 || !has_timed_events(home) { return }
    // New events are checked by the first update; later ones only age them.
    age_timed(home, 1);
    for (id, kind, target, limit) in timed_tiers() {
        if home.avatar_stats.get(&id).copied().unwrap_or(0) != 0 { continue }
        let Some(ages) = time_list(home, kind) else { continue };
        if ages.iter().filter(|age| age.as_u64().is_some_and(|age| age < limit)).count() >= target {
            ages.clear();
            home.avatar_stats.insert(id, 1);
        }
    }
    age_timed(home, updates - 1);
}

/// Objectives whose features the server does not fully simulate. Its count can
/// be too low, so the client's claim is trusted.
fn may_lag(action: &str) -> bool {
    timed(action).is_some()
        || matches!(action, "CollectMineGood" | "CollectFromSmelter" | "SpinTheWheel" | "BoatScore"
            | "SanctuaryAnimals" | "SanctuaryAnimalsCalfs")
}

fn objects(home: &HomeData, class: u64) -> impl Iterator<Item = &Value> {
    home.c["Objects"].as_array().into_iter().flatten()
        .filter(move |o| o["ID"].as_u64().is_some_and(|id| id / 100000 == class))
}

/// Used both for delivery of existing homes and between replayed commands.
/// Named rows alone allocate IDs; continuation rows never consume an ID.
/// Legacy private claim flags are migrated without awarding rewards again.
pub(crate) fn refresh(home: &mut HomeData) {
    if let Some(claims) = home.replay_state["Achievements"].as_object() {
        for (id, claimed) in claims {
            if claimed == &json!(true) {
                if let Ok(id) = id.parse::<u32>() {
                    if id / 100000 == 59 && definition(id).is_ok() {
                        home.avatar_stats.insert(id, 2);
                    }
                }
            }
        }
    }
    // On loading a farm the client raises this counter to the number of
    // production buildings, which includes those it starts with (0x12d4ac).
    let built = objects(home, 6).count() as u32;
    let counted = home.avatar_stats.get(&BUILDINGS_CONSTRUCTED).copied().unwrap_or(0);
    if built > counted {
        home.avatar_stats.insert(BUILDINGS_CONSTRUCTED, built);
    }
    let rows = &tables()["achievements"];
    for (index, row) in rows
        .iter()
        .filter(|r| r.get("Name").is_some_and(|s| !s.is_empty()))
        .enumerate()
    {
        let id = 5900000 + index as u32;
        if home.avatar_stats.get(&id).copied().unwrap_or(0) != 0 {
            continue;
        }
        let action = row.get("Action").map(String::as_str).unwrap_or("");
        let progress = if let Some((stat, divisor)) = counter(action) {
            home.avatar_stats.get(&stat).copied().unwrap_or(0) / divisor
        } else {
            match action {
                "BuyPet" | "Bees" => {
                    let class = if action == "BuyPet" { 78 } else { 149 };
                    objects(home, class).count() as u32
                }
                "Expansion" | "ExpandTrain" => {
                    let class = if action == "Expansion" { 80 } else { 133 };
                    // The number of set unlock bits (0x103cfe).
                    home.replay_state["Bits"][class.to_string()].as_array().into_iter().flatten()
                        .filter_map(Value::as_u64).map(u64::count_ones).sum()
                }
                "CollectAnimalProduct" | "CollectMineGood" => {
                    let good = row.get("ActionData").and_then(|name| crate::game::starter::resolve(name).ok());
                    good.map_or(0, |(id, _)| products(home, id))
                }
                // All bars together (0x69f05e).
                "CollectFromSmelter" => home.c["SmelterProducts"].as_array().into_iter().flatten()
                    .filter_map(Value::as_u64).sum::<u64>() as u32,
                "SpinTheWheel" => objects(home, 74).next()
                    .and_then(|wheel| wheel["ConsecutiveSpinDays"].as_u64()).unwrap_or(0) as u32,
                // BoatScore and BoatHelpScore (0x714d58).
                "BoatScore" => [1900073, 1900074].iter().filter_map(|id| home.avatar_stats.get(id)).sum(),
                "SanctuaryAnimals" | "SanctuaryAnimalsCalfs" => objects(home, 187)
                    .filter_map(|o| definition(o["ID"].as_u64()? as u32).ok())
                    .filter(|animal| animal["Name"].contains("Calf") == (action == "SanctuaryAnimalsCalfs"))
                    .count() as u32,
                // Timed tiers are completed by `advance_timed`.
                _ => continue,
            }
        };
        if number(row, "ActionCount").is_ok_and(|target| target > 0 && progress >= target) {
            home.avatar_stats.insert(id, 1);
        }
    }
}

impl Replay {
    pub(super) fn claim_achievement(&mut self, home: &mut HomeData, id: u32) -> Result<()> {
        ensure!(id / 100000 == 59, "achievement data required");
        let row = definition(id)?;
        let state = home.avatar_stats.get(&id).copied().unwrap_or(0);
        // The client offers a claim only after completion. Refusing one that
        // the server may have missed would lose its XP, and with it later levels.
        let unchecked = state == 0 && may_lag(row.get("Action").map_or("", String::as_str));
        ensure!(state == 1 || unchecked, "achievement must be completed and claimable");
        award_home_xp(home, number(row, "Exp")?)?;
        add(
            &mut home.avatar_stats,
            1900001,
            number(row, "DiamondReward")?,
        )?;
        home.avatar_stats.insert(id, 2);
        if unchecked { self.unknown("the server's achievement progress is lower; the client's claim was accepted"); }
        // Clear legacy metadata once a modern claim is committed.
        if let Some(claims) = self.extra["Achievements"].as_object_mut() {
            claims.remove(&id.to_string());
        }
        if ["DecoReward", "CustomReward"]
            .iter()
            .any(|key| row.get(*key).is_some_and(|s| !s.is_empty()))
        {
            self.unknown("achievement claimed; decoration/custom reward storage unresolved");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{Message, messages::OwnHomeData};

    fn apply(
        replay: &mut Replay,
        home: &mut HomeData,
        tick: u32,
        commands: &[Vec<u32>],
    ) -> Vec<ReplayNote> {
        let body = super::super::tests::turn(tick, commands);
        let turn = EndClientTurn::parse(&body).unwrap();
        replay.apply(home, &turn, &body)
    }

    #[test]
    fn claim_requires_one_and_survives_reload_without_duplicate_rewards() {
        let mut home = crate::game::starter::new_home().unwrap();
        let mut replay = Replay::new(&home).unwrap();
        let coins = home.avatar_stats[&1900001];
        assert!(!apply(&mut replay, &mut home, 1, &[vec![51, 5900000, 1]]).is_empty());
        assert_eq!(home.avatar_stats[&1900001], coins);
        home.avatar_stats.insert(1900023, 100);
        // Refresh makes the threshold claimable before the first command.
        assert!(apply(&mut replay, &mut home, 2, &[vec![51, 5900000, 2]]).is_empty());
        assert_eq!(home.avatar_stats[&5900000], 2);
        assert_eq!(home.avatar_stats[&1900001], coins + 1);
        assert_eq!(home.avatar_stats[&FB_SCORE], 30);
        let mut saved: HomeData =
            serde_json::from_slice(&serde_json::to_vec(&home).unwrap()).unwrap();
        let before = saved.avatar_stats.clone();
        let mut replay = Replay::new(&saved).unwrap();
        assert!(!apply(&mut replay, &mut saved, 3, &[vec![51, 5900000, 3]]).is_empty());
        assert_eq!(crate::replay::tests::without_offer_stats(&saved.avatar_stats), crate::replay::tests::without_offer_stats(&before));
        let wire = OwnHomeData::from_bytes(&saved.message().to_bytes()).unwrap();
        assert_eq!(wire.avatar_stats[&5900000], 2);
        assert_eq!(wire.avatar_stats[&FB_SCORE], 30);
    }

    #[test]
    fn existing_production_buildings_count_as_built() {
        let mut home = crate::game::starter::new_home().unwrap();
        home.c["Objects"] = json!(vec![json!({"ID": 600000, "X": 20, "Y": 20}); 10]);
        home.avatar_stats.insert(BUILDINGS_CONSTRUCTED, 7);
        refresh(&mut home);
        assert_eq!(home.avatar_stats[&BUILDINGS_CONSTRUCTED], 10);
        assert_eq!(home.avatar_stats[&5900021], 1);
        // Buildings that are gone still count.
        home.c["Objects"] = json!([]);
        refresh(&mut home);
        assert_eq!(home.avatar_stats[&BUILDINGS_CONSTRUCTED], 10);
    }

    #[test]
    fn collected_animal_products_complete_their_own_achievement() {
        let mut home = crate::game::starter::new_home().unwrap();
        for _ in 0..11 { count_product(&mut home, 1500000); }
        for _ in 0..6 { count_product(&mut home, 1500001); }
        refresh(&mut home);
        assert!(!home.avatar_stats.contains_key(&5900025));
        assert_eq!(home.avatar_stats[&5900028], 1); // six milk
        count_product(&mut home, 1500000);
        refresh(&mut home);
        assert_eq!(home.avatar_stats[&5900025], 1); // twelve eggs
        assert!(!home.avatar_stats.contains_key(&5900026));
        assert_eq!(home.c["CreatedAnimalProducts"], json!([12, 6]));
    }

    #[test]
    fn timed_tiers_follow_the_client_window() {
        const TIER: u32 = 5900012; // 50 harvests in 10 minutes, 9090 updates
        let base = crate::game::starter::new_home().unwrap();
        let run = |first_age: u64| {
            let mut home = base.clone();
            count_timed(&mut home, Timed::Harvest);
            age_timed(&mut home, first_age);
            for _ in 0..49 { count_timed(&mut home, Timed::Harvest); }
            home
        };
        // Tick 2 has no update of its own; tick 3 does, after its commands.
        let mut home = run(9088);
        advance_timed(&mut home, 2, 3);
        assert!(!home.avatar_stats.contains_key(&TIER));
        advance_timed(&mut home, 3, 4);
        assert_eq!(home.avatar_stats[&TIER], 1);
        assert!(!has_timed_events(&home)); // shared by the tiers, so emptied
        let mut home = run(9089);
        advance_timed(&mut home, 3, 4);
        assert!(!home.avatar_stats.contains_key(&TIER));
        // Lists hold as many events as the highest tier needs.
        for _ in 0..300 { count_timed(&mut home, Timed::Harvest); }
        assert_eq!(home.c["TimeLists"][0]["List"].as_array().unwrap().len(), 200);
        for _ in 0..2 { count_timed(&mut home, Timed::CarOrders); }
        assert_eq!(home.c["TimeLists"][1], json!({"Action": 7, "List": [0, 0]}));
        // Time away counts too.
        home.timer_saved_at_ms = Some(0);
        let home = elapsed_home(home, 66 * 20_000);
        assert_eq!(home.c["TimeLists"][0]["List"], json!([]));
        assert_eq!(home.c["TimeLists"][1]["List"], json!([20_000, 20_000]));
    }

    #[test]
    fn remaining_objectives_read_their_own_counters() {
        let state = |home: &HomeData, id: u32| home.avatar_stats.get(&id).copied().unwrap_or(0);
        let mut home = crate::game::starter::new_home().unwrap();
        for _ in 0..4 { count_product(&mut home, 6400001); count_product(&mut home, 6500000); }
        for _ in 0..9 { count_product(&mut home, 6400000); }
        for _ in 0..3 { count_product(&mut home, 6500004); }
        home.replay_state["Bits"] = json!({"80": [3], "133": [0, 3]});
        home.avatar_stats.extend([(1900073, 300), (1900074, 99)]);
        let list = home.c["Objects"].as_array_mut().unwrap();
        list.push(json!({"ID": 7400000, "ConsecutiveSpinDays": 6}));
        list.extend([18700000, 18700006].map(|id| json!({"ID": id})));
        refresh(&mut home);
        for id in [5900055, 5900058, 5900072, 5900075, 5900078, 5900132, 5900141] { assert_eq!(state(&home, id), 0, "{id}"); }
        assert_eq!(state(&home, 5900105), 1); // two train expansions
        count_product(&mut home, 6400001);
        count_product(&mut home, 6500000);
        home.replay_state["Bits"]["80"] = json!([7]);
        home.avatar_stats.insert(1900074, 100);
        let list = home.c["Objects"].as_array_mut().unwrap();
        list.iter_mut().find(|o| o["ID"] == 7400000).unwrap()["ConsecutiveSpinDays"] = json!(7);
        list.extend([18700000, 18700007].map(|id| json!({"ID": id})));
        refresh(&mut home);
        for id in [5900055, 5900058, 5900072, 5900075, 5900078, 5900132, 5900141] { assert_eq!(state(&home, id), 1, "{id}"); }
        for id in [5900056, 5900059, 5900073, 5900076, 5900079, 5900133, 5900142] { assert_eq!(state(&home, id), 0, "{id}"); }
    }

    #[test]
    fn claim_the_server_missed_is_accepted_once() {
        let mut home = crate::game::starter::new_home().unwrap();
        let mut replay = Replay::new(&home).unwrap();
        assert_eq!(definition(5900012).unwrap()["Action"], "TurboHarvest");
        let notes = apply(&mut replay, &mut home, 1, &[vec![51, 5900012, 1]]);
        assert!(notes[0].contains("accepted"), "{notes:?}");
        assert_eq!((home.avatar_stats[&5900012], home.avatar_stats[&FB_SCORE]), (2, 60));
        let stats = home.avatar_stats.clone();
        assert!(apply(&mut replay, &mut home, 2, &[vec![51, 5900012, 2]])[0].contains("claimable"));
        assert_eq!(crate::replay::tests::without_offer_stats(&home.avatar_stats), crate::replay::tests::without_offer_stats(&stats));
    }

    #[test]
    fn named_ids_progress_and_unknown_actions() {
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats
            .extend([(1900025, 7), (1900079, 999), (5900000, 2)]);
        refresh(&mut home);
        assert_eq!(definition(5900009).unwrap()["Action"], "PeopleOrders");
        assert!(!home.avatar_stats.contains_key(&5900009));
        home.avatar_stats.insert(1900025, 8);
        refresh(&mut home);
        assert_eq!(home.avatar_stats[&5900009], 1);
        assert_eq!(home.avatar_stats[&5900000], 2);
        assert_eq!(counter("BigGameFisher"), Some((1900079, 1000)));
        for action in [
            "CollectMineGood",
            "CollectFromSmelter",
            "SpinTheWheel",
            "BoatScore",
            "SanctuaryAnimals",
            "SanctuaryAnimalsCalfs",
            "TurboHarvest",
        ] {
            for (index, row) in tables()["achievements"]
                .iter()
                .filter(|r| !r["Name"].is_empty())
                .enumerate()
            {
                if row["Action"] == action {
                    assert!(!home.avatar_stats.contains_key(&(5900000 + index as u32)));
                }
            }
        }
        assert_eq!(
            tables()["achievements"]
                .iter()
                .filter(|r| !r["Name"].is_empty())
                .count(),
            144
        );
    }

    #[test]
    fn fixture_equivalent_maps_keep_claims_score_and_house_rank() {
        for (claimed, score, expected_rank) in [(4, 1234, 3), (20, 12345, 10)] {
            let mut home = crate::game::starter::new_home().unwrap();
            home.avatar_stats.insert(1900002, 7);
            home.avatar_stats.insert(FB_SCORE, score);
            let indexes: Vec<u32> = if claimed == 4 {
                (0..4).collect()
            } else {
                (0..9).chain(12..23).collect()
            };
            for k in indexes {
                home.avatar_stats.insert(5900000 + k, 2);
            }
            if claimed == 20 {
                home.avatar_stats.extend([(5900023, 1), (1900025, 7)]);
            }
            let wire = OwnHomeData::from_bytes(&home.message().to_bytes()).unwrap();
            let count = wire
                .avatar_stats
                .iter()
                .filter(|(id, value)| **id / 100000 == 59 && **value > 1)
                .count();
            assert_eq!(count, claimed);
            assert_eq!(wire.avatar_stats[&FB_SCORE], score);
            let rank = tables()["houses"]
                .iter()
                .take_while(|r| number(r, "RequiredAchievementPoints").unwrap() <= count as u32)
                .count();
            assert_eq!(rank, expected_rank);
            assert_eq!(wire.blobs[2], home.c); // client derives house rank from the cells
            if claimed == 20 {
                assert_eq!(wire.avatar_stats[&5900023], 1);
                assert_eq!(wire.avatar_stats[&1900025], 7);
            }
        }
    }

    #[test]
    fn migrates_old_claims_and_keeps_score_when_xp_rolls_over() {
        let mut home = crate::game::starter::new_home().unwrap();
        home.replay_state["Achievements"] = json!({"5900028": true});
        assert_eq!(home.message().avatar_stats[&5900028], 2);
        refresh(&mut home);
        assert_eq!(home.avatar_stats[&5900028], 2);
        home.avatar_stats.extend([(1900003, 25), (FB_SCORE, 1234)]);
        award_xp(&mut home.avatar_stats, 5).unwrap();
        assert_eq!(home.avatar_stats[&1900002], 2);
        assert_eq!(home.avatar_stats[&1900003], 3);
        assert_eq!(home.avatar_stats[&FB_SCORE], 1239);
    }
}
