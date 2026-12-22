use std::collections::BTreeMap;

use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};

use super::{db_id, decode, rows};
use crate::storage::model::{Farm, FarmMap, FarmObject, Player, Stand};

pub(super) fn load(db: &Connection, key: i64) -> Result<Farm> {
    let (mut farm, has_objects) = db.query_row(
        "SELECT name, farm_settings, seasonal_state, map_properties, has_object_list, map_width,
                map_height, object_version, replay FROM farms WHERE account_id = ?1",
        [key], |row| {
            Ok((Farm {
                player: Player { name: row.get(0)?, ..Default::default() },
                roadside: Vec::new(),
                farm_settings: decode(row, 1)?,
                seasonal_state: decode(row, 2)?,
                map: FarmMap {
                    width_tiles: row.get(5)?,
                    height_tiles: row.get(6)?,
                    object_version: row.get(7)?,
                    properties: decode(row, 3)?,
                    objects: None,
                },
                replay: decode(row, 8)?,
            }, row.get::<_, bool>(4)?))
        },
    ).optional()?.context("saved farm does not exist")?;

    for (holder, kind, quantity) in rows(
        db,
        "SELECT holder, kind, quantity FROM counters WHERE account_id = ?1",
        [key],
        |row| {
            Ok((
                row.get::<_, i32>(0)?,
                row.get::<_, u32>(1)?,
                row.get::<_, u32>(2)?,
            ))
        },
    )? {
        let map = match holder {
            -1 => &mut farm.player.stats,
            0 => &mut farm.player.inventory,
            1 => &mut farm.player.helpers[0],
            2 => &mut farm.player.helpers[1],
            _ => anyhow::bail!("invalid saved inventory holder"),
        };
        map.insert(kind, quantity);
    }

    let mut objects = Vec::new();
    for (position, object) in rows(
        db,
        "SELECT position, kind, x, y, properties FROM farm_objects WHERE account_id = ?1 ORDER BY position",
        [key],
        |row| {
            Ok((
                row.get::<_, i64>(0)?,
                FarmObject {
                    kind: row.get(1)?,
                    x: row.get(2)?,
                    y: row.get(3)?,
                    properties: decode(row, 4)?,
                },
            ))
        },
    )? {
        ensure!(
            position == objects.len() as i64,
            "non-contiguous saved farm object positions"
        );
        ensure!(
            object.properties.is_object()
                || (object.kind.is_none() && object.x.is_none() && object.y.is_none()),
            "typed farm object must have a properties object"
        );
        objects.push(object);
    }
    ensure!(
        has_objects || objects.is_empty(),
        "farm objects exist without a map object list"
    );
    farm.map.objects = has_objects.then_some(objects);

    for (position, stand) in rows(
        db,
        "SELECT position, item, quantity, price, buyer, advertised FROM roadside_stands
         WHERE account_id = ?1 ORDER BY position",
        [key],
        |row| {
            Ok((
                row.get::<_, i64>(0)?,
                Stand {
                    item: row.get(1)?,
                    quantity: row.get(2)?,
                    price: row.get(3)?,
                    buyer: row.get::<_, Option<i64>>(4)?.map(|id| id as u64),
                    advertised: row.get(5)?,
                },
            ))
        },
    )? {
        ensure!(
            position == farm.roadside.len() as i64,
            "non-contiguous roadside stand positions"
        );
        farm.roadside.push(stand);
    }
    Ok(farm)
}

pub(super) fn save(db: &Connection, key: i64, farm: &Farm) -> Result<()> {
    db.prepare_cached(
        "INSERT INTO farms VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT (account_id) DO UPDATE SET
             (name, farm_settings, seasonal_state, map_properties, has_object_list, map_width, map_height, object_version, replay) =
             (excluded.name, excluded.farm_settings, excluded.seasonal_state, excluded.map_properties, excluded.has_object_list,
              excluded.map_width, excluded.map_height, excluded.object_version, excluded.replay)
         WHERE (farms.name, farms.farm_settings, farms.seasonal_state, farms.map_properties, farms.has_object_list,
                farms.map_width, farms.map_height, farms.object_version, farms.replay)
            IS NOT (excluded.name, excluded.farm_settings, excluded.seasonal_state, excluded.map_properties, excluded.has_object_list,
                    excluded.map_width, excluded.map_height, excluded.object_version, excluded.replay)",
    )?.execute(params![
        key, farm.player.name, serde_json::to_string(&farm.farm_settings)?,
        serde_json::to_string(&farm.seasonal_state)?, serde_json::to_string(&farm.map.properties)?,
        farm.map.objects.is_some(), farm.map.width_tiles, farm.map.height_tiles, farm.map.object_version,
        serde_json::to_string(&farm.replay)?,
    ])?;

    write_counters(db, key, -1, &farm.player.stats)?;
    write_counters(db, key, 0, &farm.player.inventory)?;
    for (index, inventory) in farm.player.helpers.iter().enumerate() {
        write_counters(db, key, index as i32 + 1, inventory)?;
    }

    let objects = farm.map.objects.as_deref().unwrap_or_default();
    db.execute(
        "DELETE FROM farm_objects WHERE account_id = ?1 AND position >= ?2",
        params![key, objects.len() as i64],
    )?;
    let mut write_object = db.prepare_cached(
        "INSERT INTO farm_objects VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT (account_id, position) DO UPDATE SET
             (kind, x, y, properties) = (excluded.kind, excluded.x, excluded.y, excluded.properties)
         WHERE (farm_objects.kind, farm_objects.x, farm_objects.y, farm_objects.properties)
         IS NOT (excluded.kind, excluded.x, excluded.y, excluded.properties)",
    )?;
    for (position, object) in objects.iter().enumerate() {
        write_object.execute(params![
            key,
            position as i64,
            object.kind,
            object.x,
            object.y,
            serde_json::to_string(&object.properties)?
        ])?;
    }

    db.execute(
        "DELETE FROM roadside_stands WHERE account_id = ?1 AND position >= ?2",
        params![key, farm.roadside.len() as i64],
    )?;
    let mut write_stand = db.prepare_cached(
        "INSERT INTO roadside_stands VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT (account_id, position) DO UPDATE SET
             (item, quantity, price, buyer, advertised) = (excluded.item, excluded.quantity, excluded.price, excluded.buyer, excluded.advertised)
         WHERE (roadside_stands.item, roadside_stands.quantity, roadside_stands.price, roadside_stands.buyer, roadside_stands.advertised)
         IS NOT (excluded.item, excluded.quantity, excluded.price, excluded.buyer, excluded.advertised)",
    )?;
    for (position, stand) in farm.roadside.iter().enumerate() {
        write_stand.execute(params![
            key,
            position as i64,
            stand.item,
            stand.quantity,
            stand.price,
            stand.buyer.map(db_id),
            stand.advertised
        ])?;
    }
    Ok(())
}

fn write_counters(
    db: &Connection,
    key: i64,
    holder: i32,
    counters: &BTreeMap<u32, u32>,
) -> Result<()> {
    let entries = serde_json::to_string(counters)?;
    db.prepare_cached(
        "DELETE FROM counters WHERE account_id = ?1 AND holder = ?2
         AND kind NOT IN (SELECT CAST(key AS INTEGER) FROM json_each(?3))",
    )?
    .execute(params![key, holder, entries])?;
    db.prepare_cached(
        "INSERT INTO counters SELECT ?1, ?2, CAST(key AS INTEGER), value FROM json_each(?3) WHERE true
         ON CONFLICT (account_id, holder, kind) DO UPDATE SET quantity = excluded.quantity
         WHERE counters.quantity <> excluded.quantity",
    )?.execute(params![key, holder, entries])?;
    Ok(())
}
