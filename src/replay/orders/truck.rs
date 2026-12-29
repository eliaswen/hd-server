//! The delivery truck: its trip and the uncollected reward it carries.
use super::*;

/// The client keeps the uncollected truck reward on the truck (object
/// 200000), in `Cash`/`Exp`, `BonusCash`/`BonusExp` for mastery and, for a voucher, `ItemGlobalID` (native
/// save/load 0x71ba3a / 0xe206e).
/// Movement is applied separately; collecting a reward does not stop the truck.
pub(super) fn set_truck_reward(objects: &mut Vec<Value>, reward: Option<&Value>) {
    // Stored farms usually lack the truck: the client creates it at load at
    // this position (live dumps). A pending reward needs it present.
    if reward.is_some() && !objects.iter().any(|o| o["ID"] == 200000) {
        objects.push(json!({"ID":200000,"X":17,"Y":21,"State":1,"VoucherCount":1}));
    }
    for truck in objects.iter_mut().filter(|o| o["ID"] == 200000) {
        let Some(truck) = truck.as_object_mut() else { continue };
        match reward {
            Some(r) => {
                if let Some(helper) = r.get("HelperAvatarID") {
                    truck.insert("HelperAvatarID".into(), helper.clone());
                    for key in ["BonusCash", "BonusExp", "ItemGlobalID", "VoucherCount", "BonusCount"] {
                        truck.insert(key.into(), json!(0));
                    }
                    truck.remove("BonusGlobalID");
                } else {
                    truck.remove("HelperAvatarID");
                    truck.remove("ItemGlobalID");
                    for key in ["BonusCash", "BonusExp"] {
                        truck.insert(key.into(), json!(r[key].as_u64().unwrap_or(0)));
                    }
                    if r["ItemGlobalID"].as_u64().unwrap_or(0) > 0 {
                        truck.insert("ItemGlobalID".into(), r["ItemGlobalID"].clone());
                        truck.insert("VoucherCount".into(), json!(1));
                    }
                }
                truck.insert("Cash".into(), r["Cash"].clone());
                truck.insert("Exp".into(), r["Exp"].clone());
            }
            None => {
                truck.remove("Cash");
                truck.remove("Exp");
                truck.remove("BonusCash");
                truck.remove("BonusExp");
                truck.remove("ItemGlobalID");
                truck.remove("HelperAvatarID");
            }
        }
    }
}

// Measured on the standard farm: 9*49 outbound and 9*64 return ticks at
// 30 Hz. Units are 1/30 ms, so command ticks and offline milliseconds can
// both advance the trip without rounding to the 66 ms crop timer.
pub(super) const RETURN_TRAVEL: u64 = 576 * 1000;

pub(super) const FULL_TRAVEL: u64 = (441 + 576) * 1000;

pub(in crate::replay) fn advance_travel(extra: &mut Value, elapsed: u64) {
    if let Some(left) = extra.get_mut("TruckTravel") {
        *left = json!(left.as_u64().unwrap_or(0).saturating_sub(elapsed));
    }
}

pub(in crate::replay) fn apply_travel(value: &mut Value, left: u64) {
    if value["ID"] != 200000 {
        return;
    }
    value["State"] = json!(if left > RETURN_TRAVEL {
        2
    } else if left > 0 {
        3
    } else {
        1
    });
}

impl Replay {
    /// Mirror the server's pending reward onto the truck object.
    pub(super) fn sync_truck(&mut self) -> Result<()> {
        let reward = self.extra.get("OrderReward").filter(|v| v.is_object()).cloned();
        if reward.is_some() && !self.objects.iter().any(|o| o.value["ID"] == 200000) {
            self.create(json!({"ID":200000,"X":17,"Y":21,"State":1,"VoucherCount":1}))?;
        }
        for o in self.objects.iter_mut().filter(|o| o.value["ID"] == 200000) {
            let mut one = vec![o.value.clone()];
            set_truck_reward(&mut one, reward.as_ref());
            o.value = one.pop().unwrap();
            apply_travel(&mut o.value, self.extra["TruckTravel"].as_u64().unwrap_or(0));
        }
        Ok(())
    }
}
