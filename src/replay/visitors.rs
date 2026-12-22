//! Settles visitor deals. The visitors themselves are predicted by the world
//! simulation and never emitted into the farm's Objects array.
use super::extended::bump;
use super::world_rng::{visitor_experience, Offer};
use super::*;
use serde::Deserialize;

#[derive(Deserialize)]
pub(super) struct OrderResource {
    pub id: u32,
    #[serde(rename = "op")]
    order_price: u32,
    #[serde(rename = "ov")]
    pub order_value: u32,
    #[serde(rename = "ul")]
    pub unlock_level: u32,
}

impl OrderResource {
    /// Bonus items have no order price; visitors use their `DumbValue`.
    pub(super) fn price(&self) -> u32 {
        if self.id / 100000 != 22 { return self.order_price; }
        definition(self.id).and_then(|row| number(row, "DumbValue")).unwrap_or(0)
    }
}

pub(super) fn preload() {
    order_resources();
}

pub(super) fn order_resources() -> &'static Vec<OrderResource> {
    static R: OnceLock<Vec<OrderResource>> = OnceLock::new();
    R.get_or_init(|| {
        serde_json::from_str(&crate::data::resource_data::load("order-resources.json")).unwrap()
    })
}

/// Stands in for an offer that was mispredicted: half of the largest stock,
/// so that the server never removes an item it does not have.
fn substitute(home: &HomeData) -> Option<Offer> {
    let stock = |r: &OrderResource| home.avatar_stats.get(&r.id).copied().unwrap_or(0);
    let good = order_resources().iter()
        .filter(|r| r.price() > 0 && ![17, 19, 77, 185].contains(&(r.id / 100000)) && stock(r) > 0)
        .max_by_key(|r| stock(r))?;
    let count = (stock(good) / 2).max(1);
    let multiplier = number(&tables()["people_spawners"][0], "GoldMultiplier").unwrap_or(140);
    Some(Offer { item: good.id, count, price: good.price() * count * multiplier / 100 })
}

impl Replay {
    pub(super) fn complete_visitor(&mut self, home: &mut HomeData, id: i32) -> Result<()> {
        let stock = |offer: &Offer| home.avatar_stats.get(&offer.item).copied().unwrap_or(0);
        let mut offer = self.worlds.first().and_then(|world| world.visitor_offer(id as u32))
            .filter(|offer| stock(offer) >= offer.count);
        if offer.is_none() {
            self.unknown(format!("visitor {id} was not predicted; offer approximated"));
            offer = substitute(home);
        } else if !self.rng_synchronized {
            self.unknown(format!("visitor {id}: offer predicted after an RNG mismatch and may be wrong"));
        }
        if let Some(offer) = offer {
            if offer.count > 0 {
                remove(&mut home.avatar_stats, offer.item, offer.count)?;
            }
            add(&mut home.avatar_stats, 1900000, offer.price)?;
            award_xp(&mut home.avatar_stats, visitor_experience())?;
            bump(home, "PeopleOrderCompleteCount", 1)?;
        } else {
            self.unknown("completed visitor had no eligible server stock; no item/currency invented");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tutorial_started(replay: &mut Replay, home: &mut HomeData, step: u32) {
        let tick = replay.clock_tick + 1;
        let body = crate::replay::tests::turn(tick, &[vec![35, step, tick]]);
        let turn = EndClientTurn::parse(&body).unwrap();
        replay.apply(home, &turn, &body);
    }

    #[test]
    fn mispredicted_visitor_takes_only_available_goods() {
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.insert(1900002, 9);
        home.avatar_stats.insert(400001, 100);
        let mut replay = Replay::new(&home).unwrap();
        let before = home.avatar_stats[&1900000];
        replay.complete_visitor(&mut home, 4900004).unwrap();
        assert_eq!(home.avatar_stats[&400001], 50);
        let wheat = order_resources().iter().find(|r| r.id == 400001).unwrap();
        assert_eq!(home.avatar_stats[&1900000], before + wheat.price() * 50 * 140 / 100);
        assert_eq!(home.avatar_stats[&1900003], 5);
        assert_eq!(home.avatar_stats[&1900025], 1);
        assert!(replay.warnings.iter().any(|s| s.contains("approximated")));
    }

    #[test]
    fn tutorial_visitor_pays_the_plain_price() {
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.insert(2400000, 5);
        // Generated visitors can be disabled without affecting the tutorial.
        let mut replay = Replay::with_visitor_policy(&home, true).unwrap();
        tutorial_started(&mut replay, &mut home, 3600027);
        let before = home.avatar_stats[&1900000];
        replay.complete_visitor(&mut home, 4900000).unwrap();
        assert_eq!(home.avatar_stats[&1900000], before + 11);
        assert_eq!(home.avatar_stats[&2400000], 4);
        replay.save_objects(&mut home);
        assert!(!home.c["Objects"].as_array().unwrap().iter().any(|o| o["ID"].as_u64().unwrap() / 100000 == 49));
    }

    #[test]
    fn tutorial_steps_share_or_replace_their_visitor() {
        let mut home = crate::game::starter::new_home().unwrap();
        let mut replay = Replay::new(&home).unwrap();
        tutorial_started(&mut replay, &mut home, 3600016);
        assert_eq!(replay.worlds[0].visitor_offer(4900000).unwrap().count, 0);
        tutorial_started(&mut replay, &mut home, 3600019);
        assert_eq!(replay.worlds[0].visitor_offer(4900001), None);
        tutorial_started(&mut replay, &mut home, 3600027);
        assert_eq!(replay.worlds[0].visitor_offer(4900000), None);
        assert_eq!(replay.worlds[0].visitor_offer(4900001).unwrap().count, 1);
    }
}
