//! Order contents and payouts, drawn from the board's saved seed.
use super::*;
use serde::Deserialize;

#[derive(Clone, Copy, Debug)]
pub(super) struct LogicRandom(pub(super) i32);

impl LogicRandom {
    pub(super) fn rand(&mut self, max: i32) -> i32 {
        if max <= 0 {
            return 0;
        }
        let mut s = if self.0 == 0 { -1 } else { self.0 };
        s ^= s.wrapping_shl(13);
        s ^= s >> 17; // Signed arithmetic shift, deliberately not logical.
        s ^= s.wrapping_shl(5);
        self.0 = s;
        (if s < 0 { s.wrapping_neg() } else { s }) % max
    }
    pub(super) fn index(&mut self, len: usize) -> Result<usize> {
        let index = self.rand(i32::try_from(len)?);
        ensure!(
            index >= 0,
            " RNG INT_MIN yields a negative index; behavior unmodeled"
        );
        Ok(index as usize)
    }
}

#[derive(Deserialize)]
pub(super) struct Resource {
    pub(super) id: u32,
    #[serde(rename = "type")]
    pub(super) kind: u32,
    ov: i64,
    op: i64,
    oe: i64,
    ul: u32,
}

pub(super) fn resources() -> &'static [Resource] {
    static DATA: OnceLock<Vec<Resource>> = OnceLock::new();
    DATA.get_or_init(|| {
        serde_json::from_str(&crate::data::resource_data::load("order-resources.json")).unwrap()
    })
}

fn groups(table: &str) -> Vec<(&Row, Vec<&Row>)> {
    let mut out: Vec<(&Row, Vec<&Row>)> = Vec::new();
    for row in &tables()[table] {
        if row.get("Name").is_some_and(|s| !s.is_empty()) {
            out.push((row, vec![row]));
        } else if let Some((_, rows)) = out.last_mut() {
            rows.push(row);
        }
    }
    out
}

pub(super) fn excluded(kind: u32) -> bool {
    (kind | 1) == 0xb9
        || [0x96, 0x4d, 0x4b, 0x26, 0x10, 0x16].contains(&kind)
        || (kind | 1) == 0x41
        || (kind | 2) == 0x13
}

pub(super) fn receiver(row: &Row) -> Result<Option<usize>> {
    row.get("OrderReceiver")
        .filter(|s| !s.is_empty())
        .map(|name| {
            groups("orders")
                .iter()
                .position(|(r, _)| r.get("Name") == Some(name))
                .context("unknown order receiver")
        })
        .transpose()
}

fn goods(rows: &[&Row]) -> Result<Vec<(u32, u32)>> {
    rows.iter()
        .filter(|r| r.get("Goods").is_some_and(|s| !s.is_empty()))
        .map(|r| {
            Ok((
                crate::game::starter::resolve(&r["Goods"])?.0,
                number(r, "GoodAmounts")?,
            ))
        })
        .collect()
}

pub(super) fn generate(
    rng: &mut LogicRandom,
    level: u32,
    orders: &[Value],
    done: &mut u32,
    special_count: usize,
) -> Result<(Value, bool)> {
    let lv = level_row(level)?;
    let receivers = groups("orders").len();
    ensure!(receivers > 0, "no order receivers");
    let mut available: Vec<usize> = (0..receivers).collect();
    for order in orders.iter().filter(|o| active(o)) {
        if let Some(id) = order["Receiver"].as_u64() {
            available.retain(|&r| r != id as usize % receivers);
        }
    }
    let mut recv = if available.is_empty() {
        0
    } else {
        // 0x63bacc passes the random index itself to the receiver table, not
        // the free receiver at that index: the free list only sets the bound
        // (live-verified with GDB). The pick can repeat an active receiver.
        rng.index(available.len())?
    };
    let cem = number(lv, "CashExpMultiplier")? as i32;
    let shift = if cem > 0 {
        rng.rand(cem.checked_mul(2).context("order split overflow")?) - cem
    } else {
        cem
    };
    let mut items = Vec::new();
    let mut is_special = false;
    for (i, (row, rows)) in groups("predefined_orders").iter().enumerate() {
        ensure!(i < 32, "predefined order bitset exceeds one word");
        if *done & (1 << i) == 0 {
            *done |= 1 << i;
            items = goods(rows)?;
            if let Some(r) = receiver(row)? {
                recv = r;
            }
            break;
        }
    }
    if items.is_empty()
        && special_count < number(lv, "SpecialOrderMaxCount")? as usize
        && rng.rand(100) <= number(lv, "SpecialOrderProbablity")? as i32
    {
        let eligible: Vec<_> = groups("special_orders")
            .into_iter()
            .filter(|(r, _)| {
                r.get("Probability").is_some_and(|s| !s.is_empty())
                    && number(r, "UnlockLevel").is_ok_and(|n| n <= level)
            })
            .collect();
        let total = eligible.iter().try_fold(0u32, |s, (r, _)| -> Result<u32> {
            s.checked_add(number(r, "Probability")?)
                .context("special probability overflow")
        })?;
        if total > 0 {
            let pick = rng.rand(i32::try_from(total)?) as u32;
            let mut cumulative = 0;
            for (row, rows) in eligible {
                cumulative += number(row, "Probability")?;
                if pick >= cumulative {
                    continue;
                }
                let choices = goods(&rows)?;
                ensure!(!choices.is_empty(), "empty special order goods");
                let target = i64::from(number(lv, "OrderMaxValue")?)
                    * i64::from(number(row, "OrderValueMultiplier")?)
                    / 100;
                let mut value = 0;
                for attempt in 0..100_000 {
                    let id = choices[rng.index(choices.len())?].0;
                    let resource = resources()
                        .iter()
                        .find(|r| r.id == id)
                        .context("special good missing from resource table")?;
                    ensure!(resource.ov > 0, "special order good has no value");
                    if let Some((_, amount)) = items.iter_mut().find(|(d, _)| *d == id) {
                        *amount += 1;
                    } else {
                        items.push((id, 1));
                    }
                    value += resource.ov;
                    if value >= target {
                        break;
                    }
                    ensure!(attempt < 99_999, "special order amount limit");
                }
                if let Some(r) = receiver(row)? {
                    recv = r;
                }
                is_special = true;
                break;
            }
        }
    }
    if items.is_empty() {
        let min = number(lv, "MinGoodsInOrderDelivery")?;
        let max = number(lv, "MaxGoodsInOrderDelivery")?;
        let count = min + rng.rand(i32::try_from(max.saturating_sub(min))?) as u32;
        let min_value = number(lv, "OrderMinValue")?;
        let max_value = number(lv, "OrderMaxValue")?;
        let target =
            min_value + rng.rand(i32::try_from(max_value.saturating_sub(min_value))?) as u32;
        let mut candidates: Vec<_> = resources()
            .iter()
            .filter(|r| !excluded(r.kind) && r.id != 400000 && r.ul <= level)
            .collect();
        ensure!(
            !candidates.is_empty() && count > 0,
            "unable to generate order"
        );
        for _ in 0..count {
            let r = candidates.remove(rng.index(candidates.len())?);
            items.push((r.id, 0));
            if candidates.is_empty() {
                break;
            }
        }
        let per_pass: i64 = items
            .iter()
            .map(|(id, _)| resources().iter().find(|r| r.id == *id).unwrap().ov)
            .sum();
        ensure!(per_pass > 0, "order candidates have zero total value");
        let amount = ((i64::from(target) + per_pass - 1) / per_pass).max(1);
        for (_, n) in &mut items {
            *n = u32::try_from(amount)?;
        }
    }
    let mut cash = 0i64;
    let mut xp = 0i64;
    for (id, amount) in &items {
        let r = resources()
            .iter()
            .find(|r| r.id == *id)
            .context("order good missing from resource table")?;
        cash += r.op * i64::from(*amount);
        xp += r.oe * i64::from(*amount);
    }
    let split = |base: i64, percent: i32| -> Result<u32> {
        let product = base
            .checked_mul(i64::from(percent))
            .context("order reward overflow")?;
        u32::try_from(if product < 100 { 1 } else { product / 100 })
            .context("order reward outside uint32")
    };
    Ok((
        json!({"Lvl":level,"New":true,"Cash":split(cash,100+shift)?,"Exp":split(xp,100-shift)?,
        "CashExpMultiplier":shift,"Datas":items.iter().map(|(id,_)| id).collect::<Vec<_>>(),
        "Amounts":items.iter().map(|(_,n)| n).collect::<Vec<_>>(),"Receiver":RECEIVER_BASE+recv as u64}),
        is_special,
    ))
}
