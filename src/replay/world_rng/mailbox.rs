//! The gift mailbox (class 91): the offers of the gift catalogue and the
//! mailbox's own random numbers.
use super::{integer, tables};
use crate::replay::{Object, extended, gifts, rng::LogicRandom, tables::Row, timers};
use serde_json::{Value, json};

pub(in crate::replay) const ID: u32 = 9100000;

/// A catalogue slot that offers a different gift from time to time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::replay) struct Slot {
    pub id: u32,
    name: String,
    /// Row of the gift on offer.
    pub index: usize,
    /// No gift until the timer runs out.
    pub waiting: bool,
    left: u64,
    start: u32,
}

#[derive(Clone, Debug)]
pub(in crate::replay) struct Mailbox {
    pub rng: LogicRandom,
    pub slots: Vec<Slot>,
}

/// The table rows of a slot, one for each gift it can offer.
pub(in crate::replay) fn rows(slot: u32) -> Vec<&'static Row> {
    let Ok(first) = super::definition(slot) else { return Vec::new() };
    let more = tables().get("catalogue_gifts").and_then(|table| extended::continuation_rows(table, first).ok());
    std::iter::once(first).chain(more.into_iter().flatten()).collect()
}

fn time_limited() -> impl Iterator<Item = (u32, &'static Row)> {
    (9400000..).map_while(|id| Some((id, super::definition(id).ok()?))).filter(|(_, row)| super::flag(row, "TimeLimited"))
}

fn unlocked(row: &Row, level: u32, reputation: u32) -> bool {
    let gift = tables().get("gifts").and_then(|gifts| gifts.iter().find(|gift| gift.get("Name") == row.get("Gifts")));
    gift.is_some_and(|gift| {
        integer(gift, "UnlockLevel") <= level as i32 && integer(gift, "RepUnlockLevel") <= reputation as i32
    })
}

impl Slot {
    /// Offers the first gift, without a draw (0x1d9b3e).
    fn new(id: u32, row: &Row) -> Self {
        let mut slot = Self { id, name: row.get("Name").cloned().unwrap_or_default(), index: 0, waiting: false, left: 0, start: 0 };
        slot.set_timer("IntervalHours");
        slot
    }

    fn set_timer(&mut self, column: &str) {
        self.start = rows(self.id).get(self.index).map_or(0, |row| integer(row, column)).max(0) as u32 * 3600;
        self.left = timers::remaining(&timers::new(self.start));
    }

    fn wait(&mut self, column: &str) {
        self.waiting = true;
        self.set_timer(column);
    }

    pub fn buy(&mut self) { self.wait("CooldownPurchasedHours"); }

    /// Offers one of the other unlocked gifts, listed last to first (0x52d9b8).
    pub fn renew(&mut self, level: u32, reputation: u32, rng: &mut LogicRandom) {
        let others: Vec<_> = rows(self.id).iter().enumerate().rev()
            .filter(|(index, row)| *index != self.index && unlocked(row, level, reputation)).map(|(index, _)| index).collect();
        if let Some(&index) = others.get(rng.draw(others.len() as i32) as usize) { self.index = index; }
        self.waiting = false;
        self.set_timer("IntervalHours");
    }
}

impl Mailbox {
    pub fn new(seed: i32) -> Self {
        Self { rng: LogicRandom::new(seed), slots: time_limited().map(|(id, row)| Slot::new(id, row)).collect() }
    }

    pub fn find(objects: &[Object], level: u32) -> Option<Self> {
        let index = objects.iter().position(|o| super::class(o) == 91)?;
        let mut mailbox = Self::load(&objects[index].value);
        for parcel in objects[index..].iter().filter(|o| super::class(o) == 92) {
            gifts::load_parcel(parcel.value["ID"].as_u64()? as u32, level, &mut mailbox.rng);
        }
        Some(mailbox)
    }

    pub fn load(value: &Value) -> Self {
        let mut mailbox = Self::new(value["RandomSeed"].as_i64().unwrap_or(0) as i32);
        for slot in &mut mailbox.slots {
            let saved = &value[slot.name.as_str()];
            if !saved.is_object() { continue; }
            slot.index = saved["GiftIndex"].as_u64().unwrap_or(0) as usize;
            slot.waiting = saved["GiftState"].as_i64().unwrap_or(0) != 0;
            slot.left = timers::remaining(&saved["GiftTimer"]);
            slot.start = saved["GiftTimer"]["StartSeconds"].as_u64().unwrap_or(0) as u32;
        }
        mailbox
    }

    pub fn save(&self) -> Value {
        let mut value = json!({"ID": ID, "RandomSeed": self.rng.state});
        crate::game::special_objects::normalize(&mut value);
        for slot in &self.slots {
            value[slot.name.as_str()] = json!({
                "GiftState": u8::from(slot.waiting), "GiftIndex": slot.index,
                "GiftTimer": {"TicksLeft": slot.left, "StartSeconds": slot.start},
            });
        }
        value
    }

    /// Runs on odd ticks (0x69c068).
    pub fn tick(&mut self, level: u32, reputation: u32, rng: &mut LogicRandom) {
        for slot in &mut self.slots {
            slot.left = slot.left.saturating_sub(1);
            if slot.left > 0 { continue; }
            if slot.waiting { slot.renew(level, reputation, rng); } else { slot.wait("CooldownExpiredHours"); }
        }
    }
}

/// Time away from the farm. The client changes the offer itself on its first
/// odd tick, so an expired timer keeps one unit.
pub(in crate::replay) fn age(mailbox: &mut Value, units: u64) {
    for slot in mailbox.as_object_mut().into_iter().flat_map(|object| object.values_mut()) {
        let left = timers::remaining(&slot["GiftTimer"]);
        if left > 0 { slot["GiftTimer"]["TicksLeft"] = json!(left.saturating_sub(units).max(1)); }
    }
}
