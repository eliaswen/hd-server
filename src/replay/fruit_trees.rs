//! Client-visible class-62 growth, harvest and help state.
use super::*;

fn is_tree(value: &Value) -> bool {
    value["ID"].as_u64().is_some_and(|id| id / 100000 == 62)
}

fn phase_rows(id: u32) -> Result<&'static [Row]> {
    let rows = tables().get("fruit_trees").context("fruit tree table missing")?;
    let base = definition(id)?;
    let start = rows.iter()
        .position(|row| std::ptr::eq(row, base))
        .context("tree definition missing")?;
    let count = 1 + rows[start + 1..].iter()
        .take_while(|row| row.get("Name").is_none_or(String::is_empty))
        .count();
    Ok(&rows[start..start + count])
}

fn data_id(value: &Value) -> u32 {
    value["ID"].as_u64().unwrap_or_default() as u32
}

fn phase(value: &Value) -> usize {
    value["Phase"].as_u64().unwrap_or_default() as usize
}

pub(super) fn phase_row(value: &Value) -> Result<&'static Row> {
    phase_rows(data_id(value))?
        .get(phase(value))
        .context("invalid tree phase")
}

fn last_phase(value: &Value) -> Result<usize> {
    Ok(phase_rows(data_id(value))?.len() - 1)
}

fn fruit_count(value: &Value) -> Result<usize> {
    Ok(number(phase_row(value)?, "FruitCount")? as usize)
}

pub(super) fn fruit_row(id: u32) -> Result<&'static Row> {
    let tree = definition(id)?;
    tables()["fruits"].iter()
        .find(|row| row.get("ProcessingBuilding") == tree.get("Name"))
        .context("no fruit matches tree")
}

pub(super) fn ripen(value: &mut Value) -> Result<()> {
    let count = fruit_count(value)?;
    value.as_object_mut().unwrap().remove("GrowTimer");
    value["Fruits"] = json!(vec![false; count]);
    Ok(())
}

pub(super) fn start_growth(value: &mut Value) -> Result<()> {
    let seconds = duration(phase_row(value)?)?;
    value.as_object_mut().unwrap().remove("Fruits");
    value["GrowTimer"] = timers::new(seconds);
    if timers::remaining(&value["GrowTimer"]) == 0 {
        ripen(value)?;
    }
    Ok(())
}

pub(super) fn plant(value: &mut Value) -> Result<()> {
    value["Phase"] = json!(0);
    value["RState"] = json!(0);
    value["HID"] = json!(0);
    value["DestructionStarted"] = json!(false);
    value["Gifted"] = json!(false);
    start_growth(value)
}

pub(super) fn exhausted(value: &Value) -> Result<bool> {
    Ok(timers::remaining(&value["GrowTimer"]) == 0
        && phase(value) == last_phase(value)?
        && !has_fruit(value))
}

fn has_fruit(value: &Value) -> bool {
    value["Fruits"].as_array().is_some_and(|slots| slots.contains(&json!(false)))
}

pub(super) fn advance_harvest(value: &mut Value) -> Result<()> {
    if timers::remaining(&value["GrowTimer"]) > 0 || has_fruit(value)
        || value["DestructionStarted"] == true
    {
        return Ok(());
    }
    value.as_object_mut().unwrap().remove("Fruits");
    if phase(value) < last_phase(value)? {
        value["Phase"] = json!(phase(value) + 1);
        start_growth(value)?;
    }
    Ok(())
}

/// Convert the old server's inverted slots and private growth timer once.
/// Legacy trees only replayed the first harvest. Slot counts can identify a
/// later phase when a tree was imported, but an absent count cannot.
fn normalize(value: &mut Value, state: &mut Value) -> Result<()> {
    let legacy_keys = ["Timer", "RefillFruits", "FruitSlots"];
    let legacy = legacy_keys.iter().any(|key| state.get(key).is_some());
    let last = last_phase(value)?;
    if legacy {
        let slots = value["Fruits"].as_array()
            .or_else(|| state["FruitSlots"].as_array())
            .cloned();
        if value.get("Phase").is_none() {
            let phase = slots.as_ref().and_then(|slots| {
                phase_rows(data_id(value)).ok()?.iter().position(|row| {
                    number(row, "FruitCount").ok() == Some(slots.len() as u32)
                })
            }).unwrap_or(0);
            value["Phase"] = json!(phase);
        }
        value["Phase"] = json!(phase(value).min(last));
        if timers::remaining(&state["Timer"]) > 0 {
            value["GrowTimer"] = state["Timer"].clone();
        } else if state["RefillFruits"] == true {
            ripen(value)?;
        } else if let Some(slots) = slots {
            let picked: Vec<bool> = slots.iter()
                .map(|slot| slot.as_bool().map(|available| !available).unwrap_or(true))
                .collect();
            value["Fruits"] = json!(picked);
        }
        if let Some(state) = state.as_object_mut() {
            for key in legacy_keys {
                state.remove(key);
            }
        }
    }
    if let Some(state) = state.as_object_mut() {
        // The old own-farm revival marker did not identify an actual helper.
        state.remove("Revived");
    }
    value["Phase"] = json!(phase(value).min(last));
    for (key, default) in [
        ("RState", json!(0)),
        ("HID", json!(0)),
        ("DestructionStarted", json!(false)),
        ("Gifted", json!(false)),
    ] {
        if value.get(key).is_none() {
            value[key] = default;
        }
    }
    if timers::remaining(&value["GiftTimer"]) == 0 || value["Gifted"] == true {
        value.as_object_mut().unwrap().remove("GiftTimer");
        if value["RState"] != 2 {
            value.as_object_mut().unwrap().remove("RH");
            value.as_object_mut().unwrap().remove("RL");
        }
    }
    if value["DestructionStarted"] == true {
        value.as_object_mut().unwrap().remove("GrowTimer");
        value.as_object_mut().unwrap().remove("Fruits");
        return Ok(());
    }
    if timers::remaining(&value["GrowTimer"]) > 0 {
        value.as_object_mut().unwrap().remove("Fruits");
    } else {
        value.as_object_mut().unwrap().remove("GrowTimer");
        let count = fruit_count(value)?;
        let slots: Vec<bool> = (0..count)
            .map(|i| value["Fruits"][i].as_bool().unwrap_or(true))
            .collect();
        value["Fruits"] = json!(slots);
        advance_harvest(value)?;
    }
    Ok(())
}

pub(super) fn normalize_saved(value: &mut Value, state: &mut Value) {
    if is_tree(value) && let Err(error) = normalize(value, state) {
        tracing::warn!(%error, "could not normalize fruit tree");
    }
}

pub(super) fn advance(value: &mut Value, elapsed: u64) {
    if timers::remaining(&value["GrowTimer"]) > 0 {
        timers::decrement(&mut value["GrowTimer"], elapsed);
        if value["GrowTimer"].is_null() && let Err(error) = ripen(value) {
            tracing::warn!(%error, "could not ripen fruit tree");
        }
    }
    if let Some(timer) = value.get_mut("GiftTimer") {
        timers::decrement(timer, elapsed);
        if timers::remaining(timer) == 0 {
            let object = value.as_object_mut().unwrap();
            object.remove("GiftTimer");
            if object.get("RState") != Some(&json!(2)) {
                object.remove("RH");
                object.remove("RL");
            }
        }
    }
}
