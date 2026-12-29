//! Thanking a helper marks its crate or tree and queues a durable letter.
use super::*;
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

impl Replay {
    /// Command 107 pays to replace the gift of a time-limited catalogue slot.
    /// The client draws the next one from the slot's other gifts that the player
    /// has unlocked (0x52d9b8). Which gift is on offer is not kept here.
    pub(super) fn next_catalogue_gift(&mut self, home: &mut HomeData, slot: u32) -> Result<()> {
        ensure!(slot / 100000 == 94, "gift catalogue slot required");
        let first = definition(slot)?;
        ensure!(first.get("TimeLimited").is_some_and(|v| v.eq_ignore_ascii_case("true")), "catalogue slot is not time-limited");
        let level = home.avatar_stats.get(&1900002).copied().unwrap_or(1);
        let reputation = home.avatar_stats.get(&1900105).copied().unwrap_or(0);
        let gifts = tables().get("gifts").context("gifts table missing")?;
        let mut unlocked = 0;
        for row in std::iter::once(first).chain(extended::continuation_rows(tables().get("catalogue_gifts").context("gift catalogue missing")?, first)?) {
            let Some(name) = row.get("Gifts").filter(|name| !name.is_empty()) else { continue };
            let gift = gifts.iter().find(|gift| gift.get("Name") == Some(name)).context("unknown catalogue gift")?;
            if number(gift, "UnlockLevel")? <= level && number(gift, "RepUnlockLevel")? <= reputation {
                unlocked += 1;
            }
        }
        spend_diamonds(&mut home.avatar_stats, number(first, "SpeedUpDiamondPrice")?)?;
        // All but the gift on offer.
        if unlocked > 1 {
            self.shared_draw(unlocked - 1)?;
        }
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

    #[test]
    fn next_catalogue_gift_costs_a_diamond_and_draws_among_the_others() {
        let mut home = crate::game::starter::new_home().unwrap();
        home.avatar_stats.extend([(1900001, 5), (1900002, 20)]);
        let mut replay = Replay::new(&home).unwrap();
        let mut expected = replay.worlds[0].rng.clone();
        // Level 35 and town gifts are locked, which leaves 15 with the current one.
        expected.draw(14);
        replay.next_catalogue_gift(&mut home, 9400003).unwrap();
        assert_eq!(home.avatar_stats[&1900001], 4);
        assert_eq!(replay.worlds[0].rng.state, expected.state);
        assert_eq!(replay.worlds[0].rng.draws, expected.draws);

        assert!(replay.next_catalogue_gift(&mut home, 9400000).is_err(), "not time-limited");
        assert_eq!(home.avatar_stats[&1900001], 4);
    }
}
