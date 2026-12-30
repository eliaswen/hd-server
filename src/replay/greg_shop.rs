//! Deterministic Greg stock reconstruction from the visiting player's avatar.
//!
//! Goods, quantities and DumbValue prices use external tables. Daily refresh
//! uses a server policy of UTC Unix days, not a traced official-server epoch.
use super::{NoteKind, ReplayNote, Row, rng::LogicRandom as Random, tables};
use crate::{game::home::HomeData, protocol::messages::OwnHomeData};
use anyhow::{Context, Result, ensure};
use std::collections::BTreeMap;

pub const PURCHASED_BITS: u32 = 1_900_017;
pub const LAST_VISIT_DAY: u32 = 1_900_018;

/// Local server policy: refresh only on visit, using UTC days since Unix epoch.
/// The official epoch and indirect client reset paths remain unverified.
pub(crate) fn refresh_day(home: &mut HomeData, now_ms: u64) -> Result<bool> {
    let day = u32::try_from(now_ms / 86_400_000)?;
    ensure!(
        day > 0 && day <= i32::MAX as u32,
        "Greg day outside stat range"
    );
    if home.avatar_stats.get(&LAST_VISIT_DAY) == Some(&day) {
        return Ok(false);
    }
    home.avatar_stats.insert(LAST_VISIT_DAY, day);
    home.avatar_stats.insert(PURCHASED_BITS, 0);
    Ok(true)
}

#[derive(Clone, Debug)]
pub(crate) struct Visit {
    day: u32,
    stands: Vec<Option<Stock>>,
}

impl Visit {
    pub(crate) fn from_avatar(avatar: &OwnHomeData) -> Result<Self> {
        let config = tables().get("game_config").context("game_config missing")?;
        let start = config
            .iter()
            .position(|row| row.get("Name").is_some_and(|s| s == "AIAvatar"))
            .context("AIAvatar config missing")?;
        let mut counts = StandCounts {
            ordinary: 0,
            from_friend_gate: 0,
        };
        for row in std::iter::once(&config[start]).chain(
            config[start + 1..]
                .iter()
                .take_while(|row| row.get("Name").is_none_or(String::is_empty)),
        ) {
            match row.get("StringValue").map(String::as_str) {
                Some("RoadsideShopStandCount") => {
                    counts.ordinary = u32::try_from(integer(row, "IntValue")?)?
                }
                Some("RoadsideShopStandCountFromFriendGate") => {
                    counts.from_friend_gate = u32::try_from(integer(row, "IntValue")?)?
                }
                _ => {}
            }
        }
        ensure!(counts.ordinary > 0, "Greg ordinary stand count missing");
        // The client cap getter returns table 31's named-row count.
        let cap = tables()
            .get("exp_levels")
            .context("exp_levels missing")?
            .iter()
            .filter(|row| row.get("Level").is_some_and(|s| !s.is_empty()))
            .count();
        let mut unlocked = avatar.unlocked.clone();
        unlocked.insert(4, vec![avatar.fields_unlocked]);
        Ok(Self {
            day: avatar
                .avatar_stats
                .get(&LAST_VISIT_DAY)
                .copied()
                .unwrap_or(0),
            stands: StockRules::from_resources()?.generate(
                &avatar.avatar_stats,
                &unlocked,
                counts,
                i32::try_from(cap)?,
            )?,
        })
    }

    fn purchase(&self, home: &mut HomeData, index: usize) -> Result<()> {
        ensure!(
            home.avatar_stats.get(&LAST_VISIT_DAY).copied().unwrap_or(0) == self.day,
            "Greg visit day changed; reload the visit"
        );
        let stock = self
            .stands
            .get(index)
            .context("Greg stand out of range")?
            .context("Greg stand already bought")?;
        let mask = home.avatar_stats.get(&PURCHASED_BITS).copied().unwrap_or(0);
        let bit = 1u32
            .checked_shl(u32::try_from(index)?)
            .context("invalid Greg stand bit")?;
        ensure!(mask & bit == 0, "Greg stand already bought");
        ensure!(
            super::production::storage_room(home, stock.item, stock.amount)?,
            "Greg purchase storage full"
        );
        super::spend(&mut home.avatar_stats, stock.price)?;
        super::add(&mut home.avatar_stats, stock.item, stock.amount)?;
        home.avatar_stats.insert(PURCHASED_BITS, mask | bit);
        Ok(())
    }
}

impl super::Replay {
    pub(crate) fn for_greg(avatar: &OwnHomeData, farm: serde_json::Value) -> Result<Self> {
        let visit = HomeData {
            c: farm, clock: avatar.clock, avatar_stats: avatar.avatar_stats.clone(),
            replay_state: serde_json::json!({"Bits":avatar.unlocked}), ..HomeData::default()
        };
        let mut replay = Self::load_area(&visit, true, 3)?;
        replay.greg_visit = Some(Visit::from_avatar(avatar)?);
        Ok(replay)
    }

    pub(super) fn apply_greg(
        &mut self,
        home: &mut HomeData,
        turn: &crate::protocol::messages::EndClientTurn,
        body: &[u8],
    ) -> Vec<ReplayNote> {
        if self.seen.contains(body) {
            return vec![ReplayNote::duplicate()];
        }
        let mut notes = Vec::new();
        for (index, command) in turn.decoded.iter().enumerate() {
            if command.command_type() == 88 {
                if let Some(tick) = command.tick() { self.advance_visit(tick); }
                if let crate::protocol::messages::TurnCommand::Schema { fields, .. } = command
                    && let Ok(id) = super::extended::int(fields, 0)
                {
                    self.tap_visited_pet(id as u32);
                }
                continue;
            }
            let kind = command.command_type();
            // Tutorial rows are saved by the account store, in every area.
            if matches!(kind, 34 | 35) {
                continue;
            }
            if !matches!(kind, 39 | 47 | 97) {
                notes.push(ReplayNote::command(NoteKind::Unsupported, index, command, "unsupported during Greg visit; home objects preserved"));
                continue;
            }
            let mut candidate = home.clone();
            let result = (|| {
                // Generic command fields are described by the external schema.
                let crate::protocol::messages::TurnCommand::Schema { fields, .. } = command else {
                    anyhow::bail!("Greg purchase fields unavailable");
                };
                if kind != 47 {
                    // Diamond purchases need no farm object, except for these
                    // contexts: this replay holds Greg's objects, not the player's.
                    ensure!(
                        kind != 39 || !matches!(super::extended::int(fields, 1)?, -24 | -38 | -45),
                        "purchase context belongs to the player's own farm"
                    );
                    self.extended_command(&mut candidate, kind, fields)?;
                    return Ok(());
                }
                let stand = fields
                    .first()
                    .and_then(serde_json::Value::as_u64)
                    .context("invalid Greg stand index")?;
                self.greg_visit
                    .as_ref()
                    .unwrap()
                    .purchase(&mut candidate, usize::try_from(stand)?)
            })();
            notes.extend(self.warnings.drain(..).map(|(kind, warning)| ReplayNote::command(kind, index, command, warning)));
            match result {
                Ok(()) => {
                    super::achievements::refresh(&mut candidate);
                    *home = candidate;
                }
                Err(error) => notes.push(ReplayNote::failed(index, command, &error)),
            }
        }
        self.advance_visit(turn.a);
        if turn.decoded.len() != turn.n as usize || !turn.raw_remainder.is_empty() {
            notes.push(ReplayNote::turn(NoteKind::Undecodable, "unknown/truncated Greg command retained raw"));
        }
        self.seen.insert(body.to_vec());
        if self.seen.len() > 256 {
            self.seen.pop_first();
        }
        notes
    }
}

/// Counts belong to Greg, not the visiting player. Runtime integration reads
/// AIAvatar's stat vector, with zero for an absent friend-gate contribution.
#[derive(Debug, Clone, Copy)]
pub struct StandCounts {
    pub ordinary: u32,
    pub from_friend_gate: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stock {
    pub item: u32,
    pub amount: u32,
    pub price: u32,
}

#[derive(Debug, Clone)]
struct Good {
    item: u32,
    unlock_item: u32,
    unit_price: u32,
    weight: i32,
    min: i32,
    max: i32,
}

#[derive(Debug, Clone)]
struct Tier {
    min_level: i32,
    goods: Vec<Good>,
}

/// Parsed external ai_roadside_shop rows, retaining file and continuation order.
#[derive(Debug, Clone)]
pub struct StockRules {
    tiers: Vec<Tier>,
}

fn integer(row: &Row, key: &str) -> Result<i32> {
    match row.get(key).map(|s| s.trim()).filter(|s| !s.is_empty()) {
        Some(s) => s
            .parse()
            .with_context(|| format!("invalid Greg shop {key}: {s}")),
        None => Ok(0),
    }
}

impl StockRules {
    /// Load from the server's external resource directory. Older reduced
    /// exports without the table fail explicitly rather than inventing stock.
    pub fn from_resources() -> Result<Self> {
        let rows = tables()
            .get("ai_roadside_shop")
            .context("ai_roadside_shop missing; regenerate resources with hd-dumper")?;
        Self::parse(rows, |name| {
            let item = crate::game::starter::resolve(name)?.0;
            let definition = super::definition(item)?;
            let price = definition
                .get("DumbValue")
                .filter(|s| !s.trim().is_empty())
                .with_context(|| {
                    format!("DumbValue missing for Greg good {name}; regenerate resources")
                })?
                .parse::<u32>()
                .context("invalid Greg DumbValue")?;
            // Animal feed's virtual unlock reference is its animal, populated
            // when the animals table resolves Feed, rather than the feed bit.
            let unlock_item = if item / 100_000 == 16 {
                let animal = tables()
                    .get("animals")
                    .context("animals table missing")?
                    .iter()
                    .find(|row| row.get("Feed").is_some_and(|feed| feed == name))
                    .context("Greg feed unlock animal missing")?;
                let index = tables()["animals"]
                    .iter()
                    .filter(|row| row.get("Name").is_some_and(|s| !s.is_empty()))
                    .position(|row| std::ptr::eq(row, animal))
                    .context("animal row missing")?;
                1_300_000 + u32::try_from(index)?
            } else {
                item
            };
            Ok((item, unlock_item, price))
        })
    }

    fn parse(rows: &[Row], resolve: impl Fn(&str) -> Result<(u32, u32, u32)>) -> Result<Self> {
        let mut tiers: Vec<Tier> = Vec::new();
        for row in rows {
            if row.get("Name").is_some_and(|s| !s.trim().is_empty()) {
                tiers.push(Tier {
                    min_level: integer(row, "MinLevel")?,
                    goods: Vec::new(),
                });
            }
            let tier = tiers
                .last_mut()
                .context("Greg shop continuation before first tier")?;
            let name = row
                .get("Good")
                .filter(|s| !s.trim().is_empty())
                .context("Greg shop row has no Good")?;
            let min = integer(row, "MinAmount")?.max(1);
            let (item, unlock_item, unit_price) = resolve(name)?;
            tier.goods.push(Good {
                item,
                unlock_item,
                unit_price,
                weight: integer(row, "Probability")?.max(1),
                min,
                max: integer(row, "MaxAmount")?.max(min),
            });
        }
        ensure!(!tiers.is_empty(), "Greg shop table is empty");
        Ok(Self { tiers })
    }

    /// Use the stats and unlock words actually sent in the visiting player's
    /// 28383 avatar. Unlocks must include saved bit overrides, not just level
    /// defaults, plus type 4 from the separate crop unlock word. `None` denotes
    /// a bought/empty stand. Prices are quantity times the good's DumbValue.
    pub fn generate(
        &self,
        stats: &BTreeMap<u32, u32>,
        unlocked: &BTreeMap<u32, Vec<u32>>,
        greg: StandCounts,
        max_level: i32,
    ) -> Result<Vec<Option<Stock>>> {
        ensure!(max_level >= 1, "Greg shop level cap must be positive");
        let level = (stats
            .get(&crate::game::progression::EXP_LEVEL)
            .copied()
            .unwrap_or(1) as i32)
            .clamp(1, max_level);
        let tier = self
            .tiers
            .iter()
            .rev()
            .find(|t| t.min_level <= level)
            .context("no Greg shop tier for player level")?;
        let count = greg
            .ordinary
            .checked_add(greg.from_friend_gate)
            .context("Greg stand count overflow")?;
        // The purchase mask is one x86 32-bit word. Do not guess behavior for
        // an owner count beyond its representable positions.
        ensure!(count <= 32, "Greg stand count exceeds purchase mask");
        let eligible: Vec<&Good> = tier
            .goods
            .iter()
            .filter(|g| {
                let row = g.unlock_item % 100_000;
                unlocked
                    .get(&(g.unlock_item / 100_000))
                    .and_then(|words| words.get((row / 32) as usize))
                    .is_some_and(|word| word & (1 << (row % 32)) != 0)
            })
            .collect();
        ensure!(
            count == 0 || !eligible.is_empty(),
            "Greg shop has no eligible goods"
        );
        let mut rng = Random::new(stats.get(&LAST_VISIT_DAY).copied().unwrap_or(0) as i32);
        let mask = stats.get(&PURCHASED_BITS).copied().unwrap_or(0);
        let mut remaining = Vec::new();
        let mut stands = Vec::with_capacity(count as usize);
        for stand in 0..count {
            if remaining.is_empty() {
                remaining.clone_from(&eligible);
            }
            let total = remaining
                .iter()
                .try_fold(0i32, |sum, g| sum.checked_add(g.weight))
                .context("Greg shop weight overflow")?;
            let mut ticket = rng.draw(total);
            let index = remaining
                .iter()
                .position(|g| {
                    ticket = ticket.wrapping_sub(g.weight);
                    ticket < 0
                })
                .context("Greg shop weight selection failed")?;
            let good = remaining.remove(index);
            let amount = good.min + rng.draw(good.max - good.min);
            // Both draws precede the purchase-mask test, keeping later stands
            // stable after a purchase. A fixed amount consumes no extra draw.
            stands.push(
                (mask & (1 << stand) == 0).then_some(Stock {
                    item: good.item,
                    amount: u32::try_from(amount).context("invalid Greg shop amount")?,
                    price: u32::try_from(amount)?
                        .checked_mul(good.unit_price)
                        .filter(|&p| p <= i32::MAX as u32)
                        .context("Greg stand price overflow")?,
                }),
            );
        }
        Ok(stands)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn purchase_turn(
        replay: &mut super::super::Replay,
        home: &mut HomeData,
        tick: u32,
        stands: &[u32],
    ) -> Vec<ReplayNote> {
        let commands: Vec<_> = stands.iter().map(|&stand| vec![47, stand, tick]).collect();
        let body = super::super::tests::turn(tick, &commands);
        let turn = crate::protocol::messages::EndClientTurn::parse(&body).unwrap();
        assert_eq!(turn.decoded.len(), stands.len());
        replay.apply(home, &turn, &body)
    }

    fn purchase_fixture() -> (HomeData, super::super::Replay) {
        let mut home = HomeData::default();
        home.avatar_stats.insert(LAST_VISIT_DAY, 123);
        home.avatar_stats.insert(crate::game::home::CASH, 100);
        let mut replay = super::super::Replay::new(&home).unwrap();
        replay.greg_visit = Some(Visit {
            day: 123,
            stands: vec![
                Some(Stock {
                    item: 400001,
                    amount: 3,
                    price: 6,
                }),
                Some(Stock {
                    item: 1600000,
                    amount: 5,
                    price: 10,
                }),
            ],
        });
        (home, replay)
    }

    #[test]
    fn purchases_charge_credit_and_mask_without_touching_home_world() {
        let (mut home, mut replay) = purchase_fixture();
        let objects = home.c.clone();
        let metadata = home.replay_state.clone();
        assert!(purchase_turn(&mut replay, &mut home, 1, &[0, 1]).is_empty());
        assert_eq!(home.avatar_stats[&crate::game::home::CASH], 84);
        assert_eq!(home.avatar_stats[&400001], 3);
        assert_eq!(home.avatar_stats[&1600000], 5);
        assert_eq!(home.avatar_stats[&PURCHASED_BITS], 3);
        assert_eq!(home.avatar_stats[&LAST_VISIT_DAY], 123);
        assert_eq!(home.c, objects);
        assert_eq!(home.replay_state, metadata);
        let bought = home.clone();
        assert_eq!(
            purchase_turn(&mut replay, &mut home, 1, &[0, 1]),
            ["duplicate turn ignored"]
        );
        assert!(purchase_turn(&mut replay, &mut home, 2, &[0])[0].contains("already bought"));
        assert_eq!(home, bought);
    }

    #[test]
    fn purchase_failures_roll_back_and_later_commands_continue() {
        let (mut home, mut replay) = purchase_fixture();
        home.avatar_stats.insert(crate::game::home::CASH, 7);
        let notes = purchase_turn(&mut replay, &mut home, 1, &[1, 0, 99]);
        assert_eq!(notes.len(), 2);
        assert!(notes[0].contains("insufficient cash"));
        assert!(notes[1].contains("out of range"));
        assert_eq!(home.avatar_stats[&crate::game::home::CASH], 1);
        assert_eq!(home.avatar_stats[&400001], 3);
        assert!(!home.avatar_stats.contains_key(&1600000));
        assert_eq!(home.avatar_stats[&PURCHASED_BITS], 1);

        for failure in ["capacity", "overflow", "day"] {
            let (mut home, mut replay) = purchase_fixture();
            match failure {
                "capacity" => {
                    home.c["Objects"] = serde_json::json!([{"ID":1800000}]);
                    home.avatar_stats.insert(400001, 50);
                }
                "overflow" => {
                    home.avatar_stats.insert(400001, i32::MAX as u32);
                }
                _ => {
                    home.avatar_stats.insert(LAST_VISIT_DAY, 124);
                }
            }
            let before = home.clone();
            assert!(!purchase_turn(&mut replay, &mut home, 1, &[0]).is_empty());
            assert_eq!(home, before, "{failure} must roll back cash and mask");
        }
    }

    fn apply_hex(replay: &mut super::super::Replay, home: &mut HomeData, hex: &str) -> Vec<ReplayNote> {
        let body: Vec<u8> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
        let turn = crate::protocol::messages::EndClientTurn::parse(&body).unwrap();
        assert_eq!(turn.decoded.len(), turn.n as usize);
        replay.apply(home, &turn, &body)
    }

    // Recorded turns: missing coins, then the stand they pay for; the tool offer.
    const COINS_THEN_STAND_1: &str = "8903a9ebf9ab08022701a0f7e7011ef87f7fb6012f01b601";
    const TOOL_OFFER: &str = "9e0593fdca9e0e01a101ac04";

    #[test]
    fn missing_coins_pay_for_a_stand() {
        let (mut home, mut replay) = purchase_fixture();
        // 30 coins cost 2 diamonds at level 30; the stand costs 35.
        home.avatar_stats.extend([(crate::game::home::CASH, 5), (1_900_001, 2), (1_900_015, 0), (1_900_131, 0), (1_900_002, 30)]);
        replay.greg_visit.as_mut().unwrap().stands[1].as_mut().unwrap().price = 35;
        let mut poor = home.clone();
        poor.avatar_stats.insert(1_900_001, 1);
        let before = poor.clone();
        let notes = apply_hex(&mut replay.clone(), &mut poor, COINS_THEN_STAND_1);
        assert!(notes.len() == 2 && notes[0].contains("insufficient diamonds") && notes[1].contains("insufficient cash"), "{notes:?}");
        assert_eq!(poor, before);

        let notes = apply_hex(&mut replay, &mut home, COINS_THEN_STAND_1);
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(home.avatar_stats[&crate::game::home::CASH], 0);
        assert_eq!(home.avatar_stats[&1_900_001], 0);
        assert_eq!(home.avatar_stats[&1600000], 5);
        assert_eq!(home.avatar_stats[&PURCHASED_BITS], 2);
    }

    #[test]
    fn tool_offer_is_sold_once_during_a_visit() {
        let (mut home, mut replay) = purchase_fixture();
        home.avatar_stats.extend([(1_900_001, 1000), (1_900_002, 30), (1_900_069, 8_500_000), (1_900_070, 100), (1_900_071, 0)]);
        let row = super::super::definition(8_500_000).unwrap();
        let tool = crate::game::starter::resolve(&row["Tool"]).unwrap().0;
        assert!(apply_hex(&mut replay, &mut home, TOOL_OFFER).is_empty());
        assert_eq!(home.avatar_stats[&tool], row["Amount"].parse::<u32>().unwrap());
        assert_eq!(home.avatar_stats[&1_900_001], 1000 - row["DiscountPrice"].parse::<u32>().unwrap());
        let bought = home.clone();
        let body = super::super::tests::turn(700, &[vec![97, 700]]);
        let turn = crate::protocol::messages::EndClientTurn::parse(&body).unwrap();
        assert!(replay.apply(&mut home, &turn, &body)[0].contains("inactive tool offer"));
        assert_eq!(home, bought);
    }

    #[test]
    fn visit_replay_ignores_foreign_objects_and_tutorials() {
        let (mut home, mut replay) = purchase_fixture();
        let before = home.clone();
        let body = super::super::tests::turn(1, &[vec![2, 400000, 1]]);
        let turn = crate::protocol::messages::EndClientTurn::parse(&body).unwrap();
        assert!(replay.apply(&mut home, &turn, &body)[0].contains("unsupported during Greg visit"));
        assert_eq!(home, before);
    }

    #[test]
    fn day_refresh_preserves_same_day_mask_and_changes_seed_and_mask_together() {
        let mut home = HomeData::default();
        assert!(refresh_day(&mut home, 123 * 86_400_000).unwrap());
        home.avatar_stats.insert(PURCHASED_BITS, 5);
        assert!(!refresh_day(&mut home, 124 * 86_400_000 - 1).unwrap());
        assert_eq!(home.avatar_stats[&PURCHASED_BITS], 5);
        assert!(refresh_day(&mut home, 124 * 86_400_000).unwrap());
        assert_eq!(home.avatar_stats[&LAST_VISIT_DAY], 124);
        assert_eq!(home.avatar_stats[&PURCHASED_BITS], 0);
    }

    #[test]
    fn external_resource_rows_resolve_or_report_missing_table() {
        if !tables().contains_key("ai_roadside_shop") {
            assert!(StockRules::from_resources().is_err());
            return;
        }
        let rules = StockRules::from_resources().unwrap();
        // These are explicit test inputs, not inferred production defaults.
        let mut unlocked = crate::game::starter::unlocks(50);
        unlocked.insert(4, vec![crate::game::starter::fields_unlocked(50)]);
        let stock = rules
            .generate(
                &BTreeMap::from([(crate::game::progression::EXP_LEVEL, 50)]),
                &unlocked,
                StandCounts {
                    ordinary: 6,
                    from_friend_gate: 0,
                },
                50,
            )
            .unwrap();
        assert_eq!(stock.len(), 6);
        assert!(stock.iter().all(Option::is_some));
    }

    fn row(name: &str, level: &str, good: &str, weight: &str, min: &str, max: &str) -> Row {
        [
            ("Name", name),
            ("MinLevel", level),
            ("Good", good),
            ("Probability", weight),
            ("MinAmount", min),
            ("MaxAmount", max),
        ]
        .into_iter()
        .map(|(k, v)| (k.into(), v.into()))
        .collect()
    }

    fn rules() -> StockRules {
        StockRules::parse(
            &[
                row("first", "1", "a", "0", "0", ""),
                row("", "", "b", "3", "3", "5"),
                row("", "", "c", "2", "2", "6"),
                row("second", "30", "d", "1", "7", "2"),
                row("third", "50", "e", "1", "8", ""),
            ],
            |name| {
                let item = match name {
                    "a" => 400001,
                    "b" => 400002,
                    "c" => 600000,
                    "d" => 600001,
                    "e" => 600002,
                    _ => unreachable!(),
                };
                Ok((item, item, 2))
            },
        )
        .unwrap()
    }

    fn unlocks() -> BTreeMap<u32, Vec<u32>> {
        BTreeMap::from([(4, vec![6]), (6, vec![7])])
    }

    #[test]
    fn signed_rng_vectors_and_zero_seed() {
        let mut zero = Random::new(0);
        let mut minus_one = Random::new(-1);
        for expected in [
            253983i32,
            -66585089,
            1958451267,
            -238253862,
            2049502865,
            -1733996308,
        ] {
            assert_eq!(zero.draw(i32::MAX), expected.wrapping_abs() % i32::MAX);
            assert_eq!(zero.state, expected);
            assert_eq!(minus_one.draw(i32::MAX), zero.state.wrapping_abs() % i32::MAX);
        }
        let mut rng = Random::new(123);
        assert_eq!(rng.draw(0), 0);
        assert_eq!(rng.draw(-1), 0);
        assert_eq!(rng.state, 123);
    }

    #[test]
    fn feed_eligibility_uses_its_animal_reference() {
        let rules = StockRules::parse(&[row("tier", "1", "feed", "1", "5", "")], |_| {
            Ok((1600000, 1300000, 2))
        })
        .unwrap();
        let counts = StandCounts {
            ordinary: 1,
            from_friend_gate: 0,
        };
        let stats = BTreeMap::new();
        assert!(
            rules
                .generate(&stats, &BTreeMap::from([(16, vec![1])]), counts, 100)
                .is_err()
        );
        assert_eq!(
            rules
                .generate(&stats, &BTreeMap::from([(13, vec![1])]), counts, 100)
                .unwrap(),
            [Some(Stock {
                item: 1600000,
                amount: 5,
                price: 10
            })]
        );
    }

    #[test]
    fn price_multiplication_is_checked() {
        let rules = StockRules::parse(&[row("tier", "1", "crop", "1", "2", "")], |_| {
            Ok((400001, 400001, i32::MAX as u32))
        })
        .unwrap();
        assert!(
            rules
                .generate(
                    &BTreeMap::new(),
                    &BTreeMap::from([(4, vec![2])]),
                    StandCounts {
                        ordinary: 1,
                        from_friend_gate: 0
                    },
                    100
                )
                .is_err()
        );
    }

    #[test]
    fn stock_vector_mask_and_refill_preserve_draw_order() {
        let rules = rules();
        let mut stats = BTreeMap::from([(LAST_VISIT_DAY, 123456)]);
        let before = stats.clone();
        let counts = StandCounts {
            ordinary: 6,
            from_friend_gate: 2,
        };
        let stock = rules.generate(&stats, &unlocks(), counts, 100).unwrap();
        let expected = [
            (600000, 3),
            (400002, 4),
            (400001, 1),
            (400002, 3),
            (600000, 5),
            (400001, 1),
            (400001, 1),
            (400002, 4),
        ]
        .map(|(item, amount)| {
            Some(Stock {
                item,
                amount,
                price: amount * 2,
            })
        });
        assert_eq!(stock, expected);
        assert_eq!(stats, before);
        stats.insert(PURCHASED_BITS, 0b01001001);
        let bought = rules.generate(&stats, &unlocks(), counts, 100).unwrap();
        for (i, stand) in bought.iter().enumerate() {
            assert_eq!(
                *stand,
                if (0b01001001 & (1 << i)) != 0 {
                    None
                } else {
                    stock[i]
                }
            );
        }
        assert_eq!(stats[&LAST_VISIT_DAY], 123456);
        assert_eq!(stats[&PURCHASED_BITS], 0b01001001);
    }

    #[test]
    fn tier_boundaries_level_cap_and_amount_clamps() {
        let rules = rules();
        let counts = StandCounts {
            ordinary: 1,
            from_friend_gate: 0,
        };
        for (level, cap, item, amount) in [
            (0, 100, 400001, 1),
            (29, 100, 400001, 1),
            (30, 100, 600001, 7),
            (49, 100, 600001, 7),
            (50, 100, 600002, 8),
            (100, 49, 600001, 7),
        ] {
            let stats = BTreeMap::from([(crate::game::progression::EXP_LEVEL, level)]);
            // Only a is unlocked in the first tier, so selection is unambiguous.
            let unlocked = BTreeMap::from([(4, vec![2]), (6, vec![6])]);
            assert_eq!(
                rules.generate(&stats, &unlocked, counts, cap).unwrap(),
                [Some(Stock {
                    item,
                    amount,
                    price: amount * 2
                })]
            );
        }
    }

    #[test]
    fn unlock_words_control_eligibility_and_errors_are_explicit() {
        let rules = rules();
        let stats = BTreeMap::new();
        let counts = StandCounts {
            ordinary: 6,
            from_friend_gate: 0,
        };
        let only_b = BTreeMap::from([(4, vec![4])]);
        let stock = rules.generate(&stats, &only_b, counts, 100).unwrap();
        assert!(
            stock
                .iter()
                .all(|s| s.is_some_and(|s| s.item == 400002 && (3..5).contains(&s.amount)))
        );
        assert!(
            rules
                .generate(&stats, &BTreeMap::new(), counts, 100)
                .is_err()
        );
        assert!(rules.generate(&stats, &only_b, counts, 0).is_err());
        assert!(
            rules
                .generate(
                    &stats,
                    &only_b,
                    StandCounts {
                        ordinary: 32,
                        from_friend_gate: 1
                    },
                    100
                )
                .is_err()
        );
        assert!(StockRules::parse(&[], |_| Ok((0, 0, 1))).is_err());
        assert!(StockRules::parse(&[row("", "", "a", "1", "1", "")], |_| Ok((0, 0, 1))).is_err());
        let overflow = StockRules::parse(
            &[
                row("tier", "1", "a", "2147483647", "1", ""),
                row("", "", "b", "1", "1", ""),
            ],
            |_| Ok((400002, 400002, 2)),
        )
        .unwrap();
        assert!(overflow.generate(&stats, &only_b, counts, 100).is_err());
    }
}
