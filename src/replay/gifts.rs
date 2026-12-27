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
