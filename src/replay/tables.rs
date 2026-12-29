//! Replay data tables and lookups in them.
use super::*;

pub(super) type Row = BTreeMap<String, String>;

pub(super) fn tables() -> &'static BTreeMap<String, Vec<Row>> {
    static DATA: OnceLock<BTreeMap<String, Vec<Row>>> = OnceLock::new();
    DATA.get_or_init(|| {
        serde_json::from_str(&crate::data::resource_data::load("replay-tables.json")).unwrap()
    })
}

pub(super) fn number(row: &Row, key: &str) -> Result<u32> {
    match row.get(key).map(|v| v.trim()).filter(|s| !s.is_empty()) {
        Some(s) => s.parse().with_context(|| format!("invalid {key}: {s}")),
        None => Ok(0),
    }
}

pub(crate) fn neighborhood_language(code: &str) -> i32 {
    tables().get("languages")
        .and_then(|rows| rows.iter().position(|row| row["Name"].eq_ignore_ascii_case(code)))
        .map_or(-1, |index| index as i32)
}

pub(crate) fn neighborhood_join_delay(level: u32) -> Result<(u64, u64)> {
    let rows = tables().get("neighborhood_join_delays").context("neighborhood join delays missing")?;
    let row = rows.iter().find(|r| r.get("Level").and_then(|s| s.parse::<u32>().ok()) == Some(level))
        .context("neighborhood join delay level missing")?;
    Ok((u64::from(number(row, "JoinDelayMinutes")?), u64::from(number(row, "LevelStayTimeMinutes")?)))
}

/// Whether a badge from the client's editor has a background, a pattern and a
/// symbol, in that order. Each part is `colour << 24 | data ID`. The client
/// only packs 7-bit colours (`0x187ec2`, `0x42b286`) and never colours the
/// pattern.
pub(crate) fn valid_neighborhood_badge(badge: [u32; 3]) -> bool {
    badge.into_iter().zip([("Background", 127), ("Pattern", 0), ("Symbol", 127)]).all(|(part, (kind, max_colour))| {
        let id = part & 0xff_ffff;
        part >> 24 <= max_colour
            && id / 100000 == 125
            && definition(id).is_ok_and(|row| row.get("Type").is_some_and(|t| t == kind))
    })
}

pub(super) fn type_tables() -> &'static BTreeMap<u32, String> {
    static DATA: OnceLock<BTreeMap<u32, String>> = OnceLock::new();
    DATA.get_or_init(|| {
        serde_json::from_str(&crate::data::resource_data::load("replay-type-tables.json")).unwrap()
    })
}

pub(super) fn replay_config() -> &'static BTreeMap<String, u32> {
    static CONFIG: OnceLock<BTreeMap<String, u32>> = OnceLock::new();
    CONFIG.get_or_init(|| {
        serde_json::from_str(&crate::data::resource_data::load("replay-config.json")).unwrap()
    })
}

pub(crate) fn feature_enabled(name: &str, home: &HomeData) -> Result<bool> {
    feature_unlocked(name, &home.avatar_stats)
}

pub(super) fn feature_unlocked(name: &str, stats: &BTreeMap<u32, u32>) -> Result<bool> {
    let rows = tables().get("features").context("features table missing")?;
    let row = rows.iter().find(|r| r.get("Name").is_some_and(|n| n == name)).context("feature missing")?;
    let balance = |id| stats.get(&id).copied().unwrap_or(0);
    // The points are the number of claimed achievements (0x4ba180).
    let claimed = stats.range(5900000..6000000).filter(|&(_, &state)| state > 1).count() as u32;
    Ok(row.get("Enabled").is_some_and(|v| v.eq_ignore_ascii_case("true"))
        && balance(1900002).max(1) >= number(row, "UnlockLevel")?
        && balance(1900105) >= number(row, "ReputationUnlockLevel")?
        && claimed >= number(row, "AchievementUnlockPoints")?)
}

pub(super) fn storable_decoration(id: u32) -> bool {
    matches!(id / 100000, 3 | 48 | 170)
}

/// Placing such a decoration (command 4) takes it from storage for free.
pub(super) fn has_stored_decoration(id: u32, home: &HomeData) -> Result<bool> {
    Ok(storable_decoration(id)
        && home.avatar_stats.get(&id).copied().unwrap_or(0) > 0
        && feature_enabled("DecoStorage", home)?)
}

pub(super) fn duration(row: &Row) -> Result<u32> {
    number(row, "TimeMin")?
        .checked_mul(60)
        .and_then(|s| s.checked_add(number(row, "TimeSec").ok()?))
        .context("production duration overflow")
}

pub(super) fn purchase_price(row: &Row, count: u32) -> Result<u32> {
    let every = number(row, "DoPriceIncreaseEveryNObject")?;
    let tiers = count.checked_div(every).unwrap_or(0);
    let increase = tiers
        .checked_mul(number(row, "PriceIncrease")?)
        .context("tiered price overflow")?;
    number(row, "Price")?
        .checked_add(increase)
        .context("price overflow")
}

pub(super) fn named_data_rows(table: &[Row]) -> impl Iterator<Item = &Row> {
    table.iter().filter(|row| row.get("Name").is_some_and(|name| !name.is_empty()))
}

/// Namespaced resource identifiers used in human-editable saves. Ambiguous
/// names retain their numeric IDs so loading a save never guesses a data row.
pub(crate) fn saved_data_names() -> &'static (BTreeMap<u32, String>, BTreeMap<String, u32>) {
    static NAMES: OnceLock<(BTreeMap<u32, String>, BTreeMap<String, u32>)> = OnceLock::new();
    NAMES.get_or_init(|| {
        let mut types = type_tables().clone();
        types.insert(48, "deco_fences".to_owned());
        types.insert(170, "deco_ditches".to_owned());
        let mut by_id = BTreeMap::new();
        let mut by_name = BTreeMap::new();
        let mut ambiguous = BTreeSet::new();
        for (kind, table) in types {
            if let Some(table_rows) = tables().get(&table) {
                for (index, row) in named_data_rows(table_rows).enumerate() {
                    let id = kind * 100_000 + index as u32;
                    let name = format!("{table}/{}", row["Name"]);
                    if by_name.insert(name.clone(), id).is_some() {
                        ambiguous.insert(name.clone());
                    }
                    by_id.insert(id, name);
                }
            }
        }
        for (name, &id) in extended::ids() {
            let name = format!("money/{name}");
            by_name.insert(name.clone(), id);
            by_id.entry(id).or_insert(name);
        }
        by_id.retain(|_, name| !ambiguous.contains(name));
        by_name.retain(|name, _| !ambiguous.contains(name));
        (by_id, by_name)
    })
}

pub(super) fn definition(id: u32) -> Result<&'static Row> {
    let kind = id / 100000;
    // Older exported type maps omit these decoration classes even though
    // their tables are present.
    let table = match kind {
        48 => "deco_fences",
        170 => "deco_ditches",
        _ => type_tables()
            .get(&kind)
            .map(String::as_str)
            .context("no replay definition for data type")?,
    };
    named_data_rows(tables().get(table).context("replay definition table missing")?)
        .nth((id % 100000) as usize)
        .context("data row out of range")
}

pub(super) fn level_row(level: u32) -> Result<&'static Row> {
    tables()["exp_levels"]
        .iter()
        .find(|r| r["Level"].parse::<u32>().ok() == Some(level))
        .context("level missing from table")
}

// Dedicated rows override the smallest fitting generic footprint.
pub(super) fn construction_site(building: &Row) -> Result<u32> {
    let width = number(building, "TileWidth")?;
    let height = number(building, "TileHeight")?;
    let mut best = None;
    for (index, row) in tables()["construction_buildings"]
        .iter()
        .filter(|r| r.get("Name").is_some_and(|s| !s.is_empty()))
        .enumerate()
    {
        let id = 2100000 + index as u32;
        if let Some(target) = row.get("OnlyForBuilding").filter(|s| !s.is_empty()) {
            if building.get("Name") == Some(target) {
                return Ok(id);
            }
            continue;
        }
        let w = number(row, "TileWidth")?;
        let h = number(row, "TileHeight")?;
        if w >= width && h >= height {
            let spare = u64::from(w) * u64::from(h) - u64::from(width) * u64::from(height);
            if best.is_none_or(|(area, _)| spare < area) {
                best = Some((spare, id));
            }
        }
    }
    best.map(|(_, id)| id)
        .context("no construction site fits building")
}
