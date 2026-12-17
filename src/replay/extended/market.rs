//! Roadside stand and newspaper (commands 30-32, 36, 37).
use super::*;

impl Replay {
    pub(super) fn market(&mut self, home: &mut HomeData, kind: u32, f: &[Value]) -> Result<()> {
        let config = replay_config();
        let count_id = stat("RoadsideShopStandCount")?;
        let count = home
            .avatar_stats
            .get(&count_id)
            .copied()
            .filter(|&count| count != 0)
            .unwrap_or(config["InitialRoadsideShopStandCount"]);
        if kind == 30 {
            ensure!(
                count < config["MaxRoadsideShopStandCount"],
                "roadside shop is full"
            );
            let price_id = stat("RoadsideShopStandDiamondPriceCurrent")?;
            let price = home
                .avatar_stats
                .get(&price_id)
                .copied()
                .filter(|&price| price != 0)
                .unwrap_or(config["RoadsideShopStandDiamondPrice"]);
            spend_diamonds(&mut home.avatar_stats, price)?;
            home.avatar_stats.insert(count_id, count + 1);
            let next_price = price
                .checked_add(config["RoadsideShopStandDiamondPriceIncrease"])
                .context("stand price overflow")?;
            ensure!(
                next_price <= i32::MAX as u32,
                "stand price exceeds stat range"
            );
            home.avatar_stats.insert(price_id, next_price);
            return Ok(());
        }
        let stand = f
            .first()
            .and_then(Value::as_u64)
            .context("invalid roadside stand")?;
        let friend_stands = home
            .avatar_stats
            .get(&stat("RoadsideShopStandCountFromFriendGate")?)
            .copied()
            .unwrap_or(0);
        ensure!(
            stand < u64::from(count) + u64::from(friend_stands),
            "roadside stand out of range"
        );
        let stand = stand.to_string();
        if !self.extra["Market"]["Stands"].is_object() {
            self.extra["Market"]["Stands"] = json!({});
        }
        let listing = &self.extra["Market"]["Stands"][&stand];
        match kind {
            32 => {
                ensure!(listing.is_null(), "roadside stand already listed");
                let id = u32::try_from(f[1].as_u64().context("invalid shop item")?)?;
                let amount = u32::try_from(f[2].as_u64().context("invalid shop quantity")?)?;
                ensure!(
                    (1..=config["RoadsideShopMaxStackAmount"]).contains(&amount),
                    "invalid roadside stack size"
                );
                let price = f[3]
                    .as_u64()
                    .filter(|&p| p > 0)
                    .context("invalid roadside price")?;
                if f[5] == true {
                    self.unknown("roadside alternate item source unresolved");
                    return Ok(());
                }
                remove(&mut home.avatar_stats, id, amount)?;
                self.extra["Market"]["Stands"][&stand] =
                    json!({"ID":id,"Amount":amount,"Price":price,"Sold":false});
                if f[4] == true {
                    Self::advertise(home)?;
                }
            }
            31 => {
                let price = u32::try_from(
                    listing["Price"]
                        .as_u64()
                        .context("stand has no sale to collect")?,
                )?;
                add(&mut home.avatar_stats, crate::game::home::FREE_CASH, price)?;
                bump(home, "RoadsideShopSoldGoodsValue", price)?;
                self.unknown("roadside collection uses the client's sale report; AI buyer state is unavailable");
            }
            36 => {
                ensure!(!listing.is_null(), "no roadside listing to advertise");
                Self::advertise(home)?;
            }
            37 => {
                ensure!(!listing.is_null(), "no roadside listing to discard");
                spend_diamonds(
                    &mut home.avatar_stats,
                    config["RoadsideShopDiscardDiamondPrice"],
                )?;
            }
            _ => unreachable!("roadside command dispatch"),
        }
        if matches!(kind, 31 | 37) {
            self.extra["Market"]["Stands"]
                .as_object_mut()
                .unwrap()
                .remove(&stand);
        }
        self.unknown(
            "roadside stand state saved in replay metadata; client stand JSON keys unresolved",
        );
        Ok(())
    }
    fn advertise(home: &mut HomeData) -> Result<()> {
        let id = stat("AdvertisementDiamondPurchases")?;
        if home.avatar_stats.get(&id).copied().unwrap_or(0) > 0 {
            remove(&mut home.avatar_stats, id, 1)?;
        } else {
            spend_diamonds(
                &mut home.avatar_stats,
                replay_config()["RoadsideShopStandAdvertisementDiamondPrice"],
            )?;
        }
        bump(home, "AdsPlacedToNewspaperCount", 1)
    }
}
