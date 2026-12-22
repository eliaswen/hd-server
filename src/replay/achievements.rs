//! Achievement cells and progress use avatar sparse stat map 0. Unknown action
//! storage is deliberately left alone; no guessed farm JSON keys are emitted.
use super::*;

pub(crate) const FB_SCORE: u32 = 1900004;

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

/// Farm JSON list of collected animal products, one number per
/// `animal_goods.csv` row. The client loads and saves it with the farm.
const ANIMAL_PRODUCTS: &str = "CreatedAnimalProducts";

fn animal_products(home: &HomeData, good: u32) -> u32 {
    home.c[ANIMAL_PRODUCTS][good as usize % 100000].as_u64().unwrap_or(0) as u32
}

pub(super) fn count_animal_product(home: &mut HomeData, good: u32) {
    let index = good as usize % 100000;
    let count = animal_products(home, good).saturating_add(1);
    if !home.c[ANIMAL_PRODUCTS].is_array() { home.c[ANIMAL_PRODUCTS] = json!([]); }
    let Some(counts) = home.c[ANIMAL_PRODUCTS].as_array_mut() else { return };
    if counts.len() <= index { counts.resize(index + 1, json!(0)); }
    counts[index] = json!(count);
}

/// Whether the server follows the progress of this kind of objective.
fn tracked(action: &str) -> bool {
    counter(action).is_some()
        || matches!(action, "BuyPet" | "Bees" | "Expansion" | "ExpandTrain" | "CollectAnimalProduct")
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
                    home.c["Objects"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|o| o["ID"].as_u64().is_some_and(|id| id / 100000 == class))
                        .count() as u32
                }
                "Expansion" | "ExpandTrain" => {
                    let class = if action == "Expansion" { 80 } else { 133 };
                    home.avatar_stats
                        .iter()
                        .filter(|(id, value)| **id / 100000 == class && **value > 0)
                        .count() as u32
                }
                "CollectAnimalProduct" => {
                    let good = row.get("ActionData").and_then(|name| crate::game::starter::resolve(name).ok());
                    good.map_or(0, |(id, _)| animal_products(home, id))
                }
                // Turbo actions have no persistent progress counter. The other
                // actions need per-item maps or objects whose format is unknown.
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
        // the server cannot check would lose its XP, and with it later levels.
        let unchecked = state == 0 && !tracked(row.get("Action").map_or("", String::as_str));
        ensure!(state == 1 || unchecked, "achievement must be completed and claimable");
        award_xp(&mut home.avatar_stats, number(row, "Exp")?)?;
        add(
            &mut home.avatar_stats,
            1900001,
            number(row, "DiamondReward")?,
        )?;
        home.avatar_stats.insert(id, 2);
        if unchecked { self.unknown("achievement progress is not tracked; the client's claim was accepted"); }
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
    ) -> Vec<String> {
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
        assert_eq!(saved.avatar_stats, before);
        let wire = OwnHomeData::from_bytes(&saved.message().to_bytes()).unwrap();
        assert_eq!(wire.avatar_stats[&5900000], 2);
        assert_eq!(wire.avatar_stats[&FB_SCORE], 30);
    }

    #[test]
    fn collected_animal_products_complete_their_own_achievement() {
        let mut home = crate::game::starter::new_home().unwrap();
        for _ in 0..11 { count_animal_product(&mut home, 1500000); }
        for _ in 0..6 { count_animal_product(&mut home, 1500001); }
        refresh(&mut home);
        assert!(!home.avatar_stats.contains_key(&5900025));
        assert_eq!(home.avatar_stats[&5900028], 1); // six milk
        count_animal_product(&mut home, 1500000);
        refresh(&mut home);
        assert_eq!(home.avatar_stats[&5900025], 1); // twelve eggs
        assert!(!home.avatar_stats.contains_key(&5900026));
        assert_eq!(home.c["CreatedAnimalProducts"], json!([12, 6]));
    }

    #[test]
    fn untracked_objective_is_claimed_once() {
        let mut home = crate::game::starter::new_home().unwrap();
        let mut replay = Replay::new(&home).unwrap();
        assert_eq!(definition(5900012).unwrap()["Action"], "TurboHarvest");
        let notes = apply(&mut replay, &mut home, 1, &[vec![51, 5900012, 1]]);
        assert!(notes[0].contains("accepted"), "{notes:?}");
        assert_eq!((home.avatar_stats[&5900012], home.avatar_stats[&FB_SCORE]), (2, 60));
        let stats = home.avatar_stats.clone();
        assert!(apply(&mut replay, &mut home, 2, &[vec![51, 5900012, 2]])[0].contains("claimable"));
        assert_eq!(home.avatar_stats, stats);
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
