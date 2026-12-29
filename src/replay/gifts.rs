//! Thanking a helper marks its crate or tree and queues a durable letter.
use super::*;
use super::{mystery::reward, world_rng::mailbox};
use crate::protocol::letters::{CAPACITY, Letter};

const CARDS: u32 = 1900076;
pub(crate) const INBOX: &str = "GiftInbox";
pub(crate) const OUTBOX: &str = "GiftOutbox";
pub(crate) const SEQUENCE: &str = "GiftSequence";

pub(crate) fn inbox(home: &HomeData) -> Vec<Letter> {
    serde_json::from_value(home.replay_state[INBOX].clone()).unwrap_or_default()
}

pub(crate) fn deliver(home: &mut HomeData) -> Result<bool> {
    let mut letters = inbox(home);
    let shown = letters.iter().filter(|letter| letter.state != 0).count();
    let mut changed = false;
    let mut cards = 0;
    for letter in letters.iter_mut().filter(|letter| letter.state == 0).take(CAPACITY.saturating_sub(shown)) {
        let mut draw = [0];
        getrandom::fill(&mut draw).map_err(|error| anyhow::anyhow!("gift-card draw failed: {error}"))?;
        let card = cards == 0 || (cards < 7 && draw[0] < 128);
        cards += usize::from(card);
        letter.state = if card { 3 } else { 2 };
        changed = true;
    }
    if changed {
        home.replay_state[INBOX] = serde_json::to_value(letters)?;
    }
    Ok(changed)
}

pub(super) fn collect(home: &mut HomeData) -> Result<()> {
    ensure!(feature_enabled("Postman", home)?, "Postman is locked");
    ensure!(home.avatar_stats.get(&CARDS).copied().unwrap_or_default() < 40, "gift card collection is full");
    let mut letters = inbox(home);
    let cards = letters.iter().filter(|letter| letter.state == 3).count() as u32;
    add(&mut home.avatar_stats, CARDS, cards)?;
    letters.retain(|letter| letter.state == 0);
    home.replay_state[INBOX] = serde_json::to_value(letters)?;
    Ok(())
}

/// One thing a gift can hold.
struct Reward { good: u32, amount: u32, weight: i32, cap: i32, unlocked: bool }

/// The level decides what is unlocked, as in the bitsets sent with the farm.
/// Unlike elsewhere, the reputation an item needs is not asked for (0x681224).
fn rewards(gift: u32, level: u32) -> Result<Vec<Reward>> {
    let row = definition(gift)?;
    let table = tables().get("gifts").context("gifts table missing")?;
    std::iter::once(row).chain(extended::continuation_rows(table, row)?)
        .filter(|row| row.get("GoodRewards").is_some_and(|name| !name.is_empty()))
        .map(|row| {
            let (good, definition) = reward(&row["GoodRewards"])?;
            Ok(Reward {
                good, amount: number(row, "GoodAmounts")?, weight: number(row, "Probabilities")? as i32,
                cap: number(row, "DiamondCap")? as i32, unlocked: number(definition, "UnlockLevel")? <= level,
            })
        }).collect()
}

/// The client rolls for a parcel when it creates one, also when it loads a
/// saved one and then takes the saved reward (0x6d986f).
pub(super) fn load_parcel(gift: u32, level: u32, rng: &mut rng::LogicRandom) {
    match rewards(gift, level) {
        Ok(rewards) => { roll(&rewards, 0, rng); }
        Err(error) => tracing::warn!(%error, gift, "gift could not be rolled"),
    }
}

/// Picks a reward by weight. A cap leaves out rewards limited to less (0x2bc53e).
fn roll(rewards: &[Reward], cap: i32, rng: &mut rng::LogicRandom) -> usize {
    let open = |reward: &&Reward| reward.unlocked && (reward.cap == 0 || reward.cap > cap);
    let mut left = rng.draw(rewards.iter().filter(open).map(|reward| reward.weight).sum());
    rewards.iter().position(|reward| {
        if open(&reward) { left -= reward.weight; }
        left < 0
    }).unwrap_or(0)
}

impl Replay {
    fn catalogue_slot(&self, id: u32) -> Result<Option<mailbox::Slot>> {
        ensure!(id / 100000 == 94, "gift catalogue slot required");
        let first = definition(id)?;
        if !first.get("TimeLimited").is_some_and(|v| v.eq_ignore_ascii_case("true")) { return Ok(None); }
        let mailbox = self.worlds.first().and_then(|world| world.mailbox.as_ref()).context("no gift mailbox")?;
        mailbox.slots.iter().find(|slot| slot.id == id).cloned().map(Some).context("unknown catalogue slot")
    }

    /// Each prediction of the world has its own mailbox.
    fn each_mailbox(&mut self, mut change: impl FnMut(&mut mailbox::Mailbox, &mut rng::LogicRandom)) {
        for world in &mut self.worlds {
            if let Some(mailbox) = &mut world.mailbox { change(mailbox, &mut world.rng); }
        }
    }

    /// Command 107 pays to end the wait for the next gift of a time-limited
    /// catalogue slot.
    pub(super) fn next_catalogue_gift(&mut self, home: &mut HomeData, id: u32) -> Result<()> {
        let slot = self.catalogue_slot(id)?.context("catalogue slot is not time-limited")?;
        ensure!(slot.waiting, "the catalogue slot already offers a gift");
        spend_diamonds(&mut home.avatar_stats, number(definition(id)?, "SpeedUpDiamondPrice")?)?;
        let stat = |id| home.avatar_stats.get(&id).copied();
        let (level, reputation) = (stat(1900002).unwrap_or(1), stat(1900105).unwrap_or(0));
        self.each_mailbox(|mailbox, rng| {
            for slot in mailbox.slots.iter_mut().filter(|slot| slot.id == id) { slot.renew(level, reputation, rng); }
        });
        Ok(())
    }

    /// Command 104 buys a gift with gift cards. The parcel stands on the farm
    /// until it is opened; what is in it is decided now, with the mailbox's own
    /// random numbers (0x171378).
    pub(super) fn buy_gift(&mut self, home: &mut HomeData, gift: u32, id: u32, cap: i32) -> Result<()> {
        ensure!(gift / 100000 == 92, "gift required");
        let row = definition(gift)?;
        let slot = self.catalogue_slot(id)?;
        let offer = mailbox::rows(id).get(slot.as_ref().map_or(0, |slot| slot.index)).and_then(|row| row.get("Gifts"));
        ensure!(offer.is_some() && offer == row.get("Name"), "the slot offers another gift (client error 6)");
        ensure!(slot.is_none_or(|slot| !slot.waiting), "the slot has no gift yet (client error 7)");
        ensure!(!self.objects.iter().any(|o| o.instance / 100000 == 92), "a gift is waiting to be opened (client error 4)");
        let price = number(row, "GiftCardPrice")?;
        ensure!(price > 0, "gift is not for sale");
        remove(&mut home.avatar_stats, CARDS, price)?;

        let rewards = rewards(gift, home.avatar_stats.get(&1900002).copied().unwrap_or(1))?;
        let mut chosen = None;
        self.each_mailbox(|mailbox, _| {
            // The client rolls a second time when it names a cap, and keeps that.
            let mut reward = roll(&rewards, 0, &mut mailbox.rng);
            if cap > 0 { reward = roll(&rewards, cap, &mut mailbox.rng); }
            chosen.get_or_insert(reward);
            for slot in mailbox.slots.iter_mut().filter(|slot| slot.id == id) { slot.buy(); }
        });
        let reward = &rewards[chosen.context("no gift mailbox")?];
        self.create(json!({"ID": gift, "GoodGlobalId": reward.good, "GoodAmount": reward.amount, "MysteryPackage": true}))?;
        Ok(())
    }

    /// Command 105 opens the parcel.
    pub(super) fn open_gift(&mut self, home: &mut HomeData, instance: i32) -> Result<()> {
        let index = self.position(instance)?;
        ensure!(self.objects[index].instance / 100000 == 92, "gift required");
        let value = &self.objects[index].value;
        let number = |key: &str| value[key].as_u64().and_then(|n| u32::try_from(n).ok()).context("damaged gift");
        let (good, amount) = (number("GoodGlobalId")?, number("GoodAmount")?);
        if good / 100000 == 17 { boosters::credit(home, good, amount)?; } else { grant(&mut home.avatar_stats, good, amount)?; }
        self.objects.remove(index);
        Ok(())
    }

    pub(super) fn thank_helper(&mut self, home: &mut HomeData, fields: &[Value]) -> Result<()> {
        ensure!(feature_enabled("Gifting", home)?, "Gifting is locked");
        let kind = extended::int(fields, 0)?;
        let reference = extended::int(fields, 1)?;
        let parts = fields.get(2).and_then(Value::as_array).context("missing gift recipient")?;
        let high = parts.first().and_then(Value::as_u64).context("missing recipient high ID")?;
        let low = parts.get(1).and_then(Value::as_u64).context("missing recipient low ID")?;
        let recipient = (high << 32) | low;
        ensure!(recipient != 0 && recipient != self.avatar_id, "invalid gift recipient");
        match kind {
            1 => {
                let index = usize::try_from(reference)?;
                let record = super::help::boat_record(home, index).context("crate has no helper")?;
                ensure!(record.get(2).and_then(super::help::account_id) == Some(recipient), "crate helper differs");
                let boat = self.objects.iter_mut().find(|object| object.value["ID"] == 5800000)
                    .context("boat missing")?;
                ensure!(boat.value["State"] == 4, "boat already left");
                let crate_ = boat.value["boat_order"]["crate_array"].get_mut(index).context("crate missing")?;
                ensure!(crate_["gifted"] != true, "crate helper already thanked");
                crate_["gifted"] = json!(true);
            }
            2 => {
                let index = self.position(reference)?;
                let tree = &mut self.objects[index].value;
                let id = |key| tree[key].as_i64().unwrap_or_default() as u32;
                let helper = (u64::from(id("RH")) << 32) | u64::from(id("RL"));
                ensure!(tree["RState"] == 3 && helper == recipient && tree["Gifted"] != true
                    && timers::remaining(&tree["GiftTimer"]) > 0, "tree helper cannot be thanked");
                tree["Gifted"] = json!(true);
                tree.as_object_mut().unwrap().remove("GiftTimer");
            }
            _ => anyhow::bail!("unknown gift reference type"),
        }
        home.replay_state.as_object_mut().context("missing replay metadata")?
            .entry(OUTBOX).or_insert(json!([])).as_array_mut()
            .context("invalid gift outbox")?.push(json!(recipient));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A farm of this level with 50 cards, 5 diamonds and a saved mailbox.
    fn farm(level: u32, slot: Value, more: &[Value]) -> (Replay, HomeData) {
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.extend([(1900001, 5), (1900002, level), (CARDS, 50)]);
        let objects = home.c["Objects"].as_array_mut().unwrap();
        objects.push(json!({"ID": 9100000, "X": 21, "Y": 32, "RandomSeed": -1974445373, "slot4": slot}));
        objects.extend(more.iter().cloned());
        (Replay::new(&home).unwrap(), home)
    }

    fn slot(state: u32, index: u32, left: u32) -> Value {
        json!({"GiftState": state, "GiftIndex": index, "GiftTimer": {"TicksLeft": left, "StartSeconds": 28800}})
    }

    fn mailbox(replay: &Replay) -> &mailbox::Mailbox { replay.worlds[0].mailbox.as_ref().unwrap() }

    // The seeds and rewards below are those of the client for the same farms.
    #[test]
    fn a_gift_holds_what_the_client_rolls() {
        for (index, gift, good) in [(16, 9200021, 1700075), (17, 9200022, 1700056)] {
            let (mut replay, mut home) = farm(40, slot(0, index, 9000), &[]);
            replay.buy_gift(&mut home, gift, 9400003, 0).unwrap();
            let parcel = replay.objects.iter().find(|o| o.instance == 9200000).unwrap();
            assert_eq!((&parcel.value["GoodGlobalId"], &parcel.value["GoodAmount"]), (&json!(good), &json!(1)));
            assert_eq!(mailbox(&replay).rng.state, -1610042713);
            assert!(mailbox(&replay).slots[0].waiting);
        }
    }

    #[test]
    fn a_parcel_that_waits_blocks_the_next_and_costs_a_roll_when_loaded() {
        let parcel = json!({"ID": 9200002, "X": 15, "Y": 17, "GoodGlobalId": 4800035, "GoodAmount": 1, "MysteryPackage": true});
        let (mut replay, mut home) = farm(15, slot(1, 6, 100), &[parcel]);
        assert_eq!(mailbox(&replay).rng.state, -1610042713);
        assert!(replay.buy_gift(&mut home, 9200000, 9400000, 0).is_err(), "parcel not opened yet");
        assert_eq!(home.avatar_stats[&CARDS], 50);
        replay.open_gift(&mut home, 9200000).unwrap();
        assert_eq!(home.avatar_stats[&4800035], 1);
        assert!(replay.open_gift(&mut home, 9200000).is_err(), "opened twice");
        replay.buy_gift(&mut home, 9200000, 9400000, 0).unwrap();
        assert_eq!(home.avatar_stats[&CARDS], 40);
        assert_eq!(mailbox(&replay).rng.state, 2110961833);
    }

    #[test]
    fn a_cap_rolls_twice_and_leaves_out_small_rewards() {
        let (mut replay, mut home) = farm(20, slot(0, 0, 9000), &[]);
        replay.buy_gift(&mut home, 9200003, 9400003, 15).unwrap();
        assert_eq!(mailbox(&replay).rng.state, 2110961833);
        let capped = rewards(9200003, 20).unwrap().into_iter().filter(|reward| reward.cap == 15).count();
        assert!(capped > 0);
        let mut rng = rng::LogicRandom::new(1);
        let rewards = rewards(9200003, 20).unwrap();
        assert!((0..200).all(|_| rewards[roll(&rewards, 15, &mut rng)].cap == 0));
    }

    #[test]
    fn only_the_gift_on_offer_can_be_bought() {
        let (mut replay, mut home) = farm(20, slot(0, 3, 9000), &[]);
        assert!(replay.buy_gift(&mut home, 9200003, 9400003, 0).is_err(), "another gift is on offer");
        assert!(replay.buy_gift(&mut home, 9200000, 9400001, 0).is_err(), "gift of another slot");
        home.avatar_stats.insert(CARDS, 4);
        assert!(replay.buy_gift(&mut home, 9200006, 9400003, 0).is_err(), "too few cards");
        home.avatar_stats.insert(CARDS, 5);
        replay.buy_gift(&mut home, 9200006, 9400003, 0).unwrap();
        replay.open_gift(&mut home, 9200000).unwrap();
        home.avatar_stats.insert(CARDS, 5);
        assert!(replay.buy_gift(&mut home, 9200006, 9400003, 0).is_err(), "sold out for now");
    }

    #[test]
    fn next_catalogue_gift_costs_a_diamond_and_draws_among_the_others() {
        let (mut replay, mut home) = farm(20, slot(0, 0, 9000), &[]);
        assert!(replay.next_catalogue_gift(&mut home, 9400003).is_err(), "a gift is on offer");
        let (mut replay, _) = farm(20, slot(1, 0, 9000), &[]);
        let mut expected = replay.worlds[0].rng;
        // Level 35 and town gifts are locked, which leaves 15 with the current one.
        expected.draw(14);
        replay.next_catalogue_gift(&mut home, 9400003).unwrap();
        assert_eq!(home.avatar_stats[&1900001], 4);
        assert_eq!(replay.worlds[0].rng.state, expected.state);
        assert_eq!(replay.worlds[0].rng.draws, expected.draws);
        assert!(!mailbox(&replay).slots[0].waiting);
        assert_ne!(mailbox(&replay).slots[0].index, 0);

        assert!(replay.next_catalogue_gift(&mut home, 9400000).is_err(), "not time-limited");
        assert_eq!(home.avatar_stats[&1900001], 4);
    }

    #[test]
    fn an_offer_ends_waits_and_is_replaced() {
        let (mut replay, mut home) = farm(20, slot(0, 3, 2), &[]);
        replay.advance_world_to(3);
        assert!(!mailbox(&replay).slots[0].waiting);
        replay.advance_world_to(4);
        assert!(mailbox(&replay).slots[0].waiting);
        replay.save_objects(&mut home);
        let saved = home.c["Objects"].as_array().unwrap().iter().find(|o| o["ID"] == 9100000).unwrap().clone();
        assert_eq!(saved["slot4"], json!({"GiftState": 1, "GiftIndex": 3, "GiftTimer": {"TicksLeft": 436363, "StartSeconds": 28800}}));
        // Time away never skips the change, which the client makes itself.
        let mut away = saved;
        mailbox::age(&mut away, 1_000_000);
        assert_eq!(away["slot4"]["GiftTimer"]["TicksLeft"], 1);
        home.c["Objects"].as_array_mut().unwrap().iter_mut().find(|o| o["ID"] == 9100000).unwrap().clone_from(&away);
        let mut replay = Replay::new(&home).unwrap();
        replay.advance_world_to(2);
        assert!(!mailbox(&replay).slots[0].waiting);
    }

    #[test]
    fn the_mailbox_comes_at_level_15() {
        for (level, expected) in [(14, false), (15, true)] {
            let mut home = crate::game::starter::new_home().unwrap();
            home.avatar_stats.insert(1900002, level);
            let mut replay = Replay::new(&home).unwrap();
            replay.advance_world_to(1);
            replay.save_objects(&mut home);
            let mailbox = home.c["Objects"].as_array().unwrap().iter().find(|o| o["ID"] == 9100000);
            assert_eq!(mailbox.is_some(), expected, "level {level}");
            if let Some(mailbox) = mailbox {
                assert_eq!((&mailbox["X"], &mailbox["Y"]), (&json!(21), &json!(32)));
                assert_eq!(mailbox["slot4"]["GiftTimer"]["StartSeconds"], 48 * 3600);
            }
        }
    }
}
