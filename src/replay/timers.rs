//! Timer model (static only): 66 ms per TicksLeft, distinct from 30 Hz turns.
//! Queue nesting and start-at-head behavior remain hypotheses pending a dump.
use super::mastery;
use serde_json::{json, Value};

pub(super) fn new(seconds: u32) -> Value {
    let ticks = u64::from(seconds) * 1000 / 66;
    if ticks == 0 {
        Value::Null
    } else {
        json!({"StartSeconds":seconds,"TicksLeft":ticks})
    }
}
pub(super) fn remaining(timer: &Value) -> u64 {
    timer.get("TicksLeft").and_then(Value::as_u64).unwrap_or(0)
}
pub(super) fn decrement(timer: &mut Value, elapsed: u64) {
    if !timer.is_object() {
        return;
    }
    let left = remaining(timer).saturating_sub(elapsed);
    if left == 0 {
        *timer = Value::Null;
    } else {
        timer["TicksLeft"] = json!(left);
    }
}
pub(super) fn advance_state(state: &mut Value, elapsed: u64) {
    if let Some(timer) = state.get_mut("Timer") {
        decrement(timer, elapsed);
    }
}
pub(super) fn advance_object(value: &mut Value, elapsed: u64, mastery: &mut mastery::Progress) {
    advance_object_with_odd(value, elapsed, elapsed, mastery);
}

pub(super) fn advance_object_with_odd(value: &mut Value, elapsed: u64, odd_units: u64, mastery: &mut mastery::Progress) {
    super::boosters::age_object(value, odd_units);
    if value["ID"] == 17800000 {
        if odd_units > 0 { super::helpers::advance_house(value, odd_units); }
    } else if value["ID"] == super::world_rng::mailbox::ID {
        super::world_rng::mailbox::age(value, odd_units);
    }
    let kind = value["ID"].as_u64().unwrap_or(0) / 100000;
    if kind == 62 {
        super::fruit_trees::advance(value, elapsed);
    } else if kind == 78 && value["State"] != 5 {
        if let Some(timer) = value.get_mut("T") {
            decrement(timer, odd_units);
            if timer.is_null() { value.as_object_mut().unwrap().remove("T"); }
        }
    } else if kind == 54 {
        for key in ["OpenedBoxTimer", "OpenedBoxTimerFriend"] {
            if let Some(timer) = value.get_mut(key) {
                decrement(timer, elapsed);
                if timer.is_null() {
                    value.as_object_mut().unwrap().remove(key);
                }
            }
        }
    } else if kind == 13 || kind == 4 {
        if let Some(timer) = value.get_mut("Timer") {
            decrement(timer, elapsed);
        }
    } else if kind == 21 {
        if let Some(timer) = value.get_mut("ConstructionTimer") {
            decrement(timer, elapsed);
        }
    } else if kind == 32 {
        if let Some(orders) = value.get_mut("Orders").and_then(Value::as_array_mut) {
            for order in orders.iter_mut() {
                if let Some(timer) = order.get_mut("Timer") {
                    decrement(timer, odd_units);
                }
            }
            // An expired order timer must stay an object, never null.
            super::orders::normalize_empty_timers(orders);
        }
    }
    let Some(list) = value
        .get_mut("ProductionList")
        .and_then(Value::as_object_mut)
    else {
        return;
    };
    // Preserve unrelated and unrecognized JSON rather than reinterpreting it.
    if !list.get("Productions").is_some_and(Value::is_array) {
        return;
    }
    if list
        .get("FinishedProductions")
        .is_some_and(|v| !v.is_array())
    {
        return;
    }
    let mut active = list
        .remove("Productions")
        .unwrap()
        .as_array()
        .unwrap()
        .clone();
    let mut finished = list
        .remove("FinishedProductions")
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default();
    let mut budget = elapsed;
    while let Some(head) = active.first_mut() {
        if !head.is_object() {
            break;
        } // Unknown saved nesting is not a new format to guess.
        let left = remaining(&head["Timer"]);
        if left > budget {
            decrement(&mut head["Timer"], budget);
            break;
        }
        budget -= left;
        let mut entry = active.remove(0);
        mastery.finish(value, &entry, active.first_mut());
        entry["Timer"] = Value::Null;
        finished.push(entry);
        // The next head begins now; any excess elapsed time advances it too.
    }
    value["ProductionList"]["Productions"] = json!(active);
    value["ProductionList"]["FinishedProductions"] = json!(finished);
}
/// Tom always counts: his walks take time as well. So does the gift mailbox.
pub(super) fn has_running(value: &Value) -> bool {
    [5800000, u64::from(super::world_rng::mailbox::ID)].iter().any(|id| value["ID"] == *id)
        || (value["ID"] == 17800000 && ["Caretaker", "Miller"].iter().any(|name| {
            let helper = &value[*name];
            remaining(&helper["Timer"]) > 0 || remaining(&helper["FreeTimer"]) > 0
        }))
        || (value["ID"].as_u64().is_some_and(|id| id / 100000 == 78)
            && value["State"] != 5 && remaining(&value["T"]) > 0)
        || remaining(&value["GrowTimer"]) > 0
        || remaining(&value["GiftTimer"]) > 0
        || remaining(&value["OpenedBoxTimer"]) > 0
        || remaining(&value["OpenedBoxTimerFriend"]) > 0
        || remaining(&value["Timer"]) > 0
        || remaining(&value["ConstructionTimer"]) > 0
        || value["ID"].as_u64().is_some_and(|id| id / 100000 == 70)
        || value["Orders"]
            .as_array()
            .is_some_and(|orders| orders.iter().any(|o| remaining(&o["Timer"]) > 0))
        || value["ProductionList"]["Productions"]
            .as_array()
            .is_some_and(|items| !items.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn timer_units_and_serial_queue_advance() {
        assert_eq!(new(1), json!({"StartSeconds":1,"TicksLeft":15}));
        let mut animal = json!({"ID":1300000,"Fed":true,"Timer":new(2)});
        advance_object(&mut animal, 15, &mut mastery::Progress::default());
        assert_eq!(remaining(&animal["Timer"]), 15);
        advance_object(&mut animal, 15, &mut mastery::Progress::default());
        assert_eq!(animal["Timer"], Value::Null);
        assert_eq!(animal["Fed"], true);
        let mut building = json!({"ID":600000,"ProductionList":{"Productions":[{"ID":2400000,"Timer":new(1)},{"ID":2400001,"Timer":new(1)}],"FinishedProductions":[]}});
        advance_object(&mut building, 20, &mut mastery::Progress::default());
        assert_eq!(
            building["ProductionList"]["FinishedProductions"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            remaining(&building["ProductionList"]["Productions"][0]["Timer"]),
            10
        );
        advance_object(&mut building, 10, &mut mastery::Progress::default());
        assert!(building["ProductionList"]["Productions"]
            .as_array()
            .unwrap()
            .is_empty());
        assert_eq!(
            building["ProductionList"]["FinishedProductions"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
    }
}
