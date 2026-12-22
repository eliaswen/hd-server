use std::collections::BTreeMap;

use anyhow::{Context, Result, ensure};
use postgres::GenericClient;
use serde_json::{Map, Value, json};

use super::db_id;
use crate::storage::model::{Farm, FarmMap, FarmObject, Player, ReplayState, Stand};

pub(super) fn load(client: &mut impl GenericClient, key: i64) -> Result<Farm> {
    let farm = client
        .query_opt(
            "SELECT name, farm_settings, seasonal_state, map_properties, has_object_list,
                map_width, map_height, object_version
         FROM farms WHERE account_id = $1",
            &[&key],
        )?
        .context("saved farm does not exist")?;
    let replay = client.query_one(
        "SELECT command_replay, table_unlocks, order_board_unlocked, completed_predefined_orders,
                active_special_order_slots, completed_tutorial_rows, farm_clock_ms, roadside_clock_ms,
                legacy_construction_costs, extensions FROM replay_state WHERE account_id = $1",
        &[&key],
    )?;
    let stats = client
        .query(
            "SELECT statistic, quantity FROM player_statistics WHERE account_id = $1",
            &[&key],
        )?
        .into_iter()
        .map(|row| (row.get::<_, i32>(0) as u32, row.get::<_, i32>(1) as u32))
        .collect();
    let mut inventory = [BTreeMap::new(), BTreeMap::new(), BTreeMap::new()];
    for row in client.query(
        "SELECT holder, item, quantity FROM inventory WHERE account_id = $1",
        &[&key],
    )? {
        inventory[row.get::<_, i16>(0) as usize]
            .insert(row.get::<_, i32>(1) as u32, row.get::<_, i32>(2) as u32);
    }
    let [inventory, first, second] = inventory;
    let mut objects = Vec::new();
    for row in client.query(
        "SELECT position, kind, x, y, properties FROM farm_objects WHERE account_id = $1 ORDER BY position",
        &[&key],
    )? {
        ensure!(row.get::<_, i32>(0) as usize == objects.len(), "non-contiguous saved farm object positions");
        let object = FarmObject {
            kind: row.get::<_, Option<i64>>(1).map(|id| id as u32),
            x: row.get(2),
            y: row.get(3),
            properties: row.get(4),
        };
        ensure!(
            (object.kind.is_none() && object.x.is_none() && object.y.is_none()) || object.properties.is_object(),
            "typed farm object must have a properties object"
        );
        objects.push(object);
    }
    let has_objects = farm.get(4);
    ensure!(
        has_objects || objects.is_empty(),
        "farm objects exist without a map object list"
    );
    let mut roadside = Vec::new();
    for row in client.query(
        "SELECT position, item, quantity, price, buyer, advertised
         FROM roadside_stands WHERE account_id = $1 ORDER BY position",
        &[&key],
    )? {
        ensure!(
            row.get::<_, i32>(0) as usize == roadside.len(),
            "non-contiguous roadside stand positions"
        );
        roadside.push(Stand {
            item: row.get::<_, i64>(1) as u32,
            quantity: row.get::<_, i64>(2) as u32,
            price: row.get::<_, i64>(3) as u32,
            buyer: row.get::<_, Option<i64>>(4).map(|id| id as u64),
            advertised: row.get(5),
        });
    }
    let name = farm
        .get::<_, Option<Vec<u8>>>(0)
        .map(String::from_utf8)
        .transpose()
        .context("saved farm name is invalid UTF-8")?;
    Ok(Farm {
        player: Player {
            name,
            stats,
            inventory,
            helpers: [first, second],
        },
        roadside,
        farm_settings: map(farm.get(1), "farm settings")?,
        seasonal_state: map(farm.get(2), "seasonal state")?,
        map: FarmMap {
            width_tiles: farm.get::<_, Option<i64>>(5).map(|value| value as u32),
            height_tiles: farm.get::<_, Option<i64>>(6).map(|value| value as u32),
            object_version: farm.get::<_, Option<i64>>(7).map(|value| value as u32),
            properties: map(farm.get(3), "map properties")?,
            objects: has_objects.then_some(objects),
        },
        replay: ReplayState {
            command_replay: replay.get(0),
            table_unlocks: replay.get(1),
            order_board_unlocked: replay.get(2),
            completed_predefined_orders: replay
                .get::<_, Vec<i16>>(3)
                .into_iter()
                .map(u8::try_from)
                .collect::<Result<_, _>>()
                .context("invalid completed predefined orders")?,
            active_special_order_slots: replay
                .get::<_, Vec<i64>>(4)
                .into_iter()
                .map(|slot| usize::try_from(slot as u64))
                .collect::<Result<_, _>>()
                .context("invalid active order slot")?,
            completed_tutorial_rows: replay
                .get::<_, Vec<i16>>(5)
                .into_iter()
                .map(u8::try_from)
                .collect::<Result<_, _>>()
                .context("invalid completed tutorial rows")?,
            farm_clock_ms: replay.get::<_, Option<i64>>(6).map(|time| time as u64),
            roadside_clock_ms: replay.get::<_, Option<i64>>(7).map(|time| time as u64),
            legacy_construction_costs: serde_json::from_value(replay.get(8))?,
            extensions: replay.get(9),
        },
    })
}

fn map(value: Value, field: &str) -> Result<Map<String, Value>> {
    match value {
        Value::Object(map) => Ok(map),
        _ => anyhow::bail!("saved {field} must be an object"),
    }
}

pub(super) fn save(client: &mut impl GenericClient, key: i64, farm: &Farm) -> Result<()> {
    client.execute(
        "INSERT INTO farms VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
         ON CONFLICT (account_id) DO UPDATE SET
             (name, farm_settings, seasonal_state, map_properties, has_object_list, map_width, map_height, object_version) =
             (EXCLUDED.name, EXCLUDED.farm_settings, EXCLUDED.seasonal_state, EXCLUDED.map_properties, EXCLUDED.has_object_list,
              EXCLUDED.map_width, EXCLUDED.map_height, EXCLUDED.object_version)
         WHERE (farms.name, farms.farm_settings::text, farms.seasonal_state::text, farms.map_properties::text, farms.has_object_list,
                farms.map_width, farms.map_height, farms.object_version)
            IS DISTINCT FROM
             (EXCLUDED.name, EXCLUDED.farm_settings::text, EXCLUDED.seasonal_state::text, EXCLUDED.map_properties::text,
              EXCLUDED.has_object_list, EXCLUDED.map_width, EXCLUDED.map_height, EXCLUDED.object_version)",
        &[&key, &farm.player.name.as_deref().map(str::as_bytes),
          &Value::Object(farm.farm_settings.clone()), &Value::Object(farm.seasonal_state.clone()),
          &Value::Object(farm.map.properties.clone()), &farm.map.objects.is_some(), &farm.map.width_tiles.map(i64::from),
          &farm.map.height_tiles.map(i64::from), &farm.map.object_version.map(i64::from)],
    )?;
    write_replay(client, key, &farm.replay)?;
    write_counters(client, key, &farm.player)?;
    write_objects(client, key, farm.map.objects.as_deref().unwrap_or_default())?;
    write_roadside(client, key, &farm.roadside)?;
    Ok(())
}

fn write_replay(client: &mut impl GenericClient, key: i64, replay: &ReplayState) -> Result<()> {
    let predefined: Vec<i16> = replay
        .completed_predefined_orders
        .iter()
        .copied()
        .map(i16::from)
        .collect();
    let tutorial: Vec<i16> = replay
        .completed_tutorial_rows
        .iter()
        .copied()
        .map(i16::from)
        .collect();
    let slots: Vec<i64> = replay
        .active_special_order_slots
        .iter()
        .map(|&slot| db_id(slot as u64))
        .collect();
    client.execute(
        "INSERT INTO replay_state VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
         ON CONFLICT (account_id) DO UPDATE SET
             (command_replay, table_unlocks, order_board_unlocked, completed_predefined_orders, active_special_order_slots,
              completed_tutorial_rows, farm_clock_ms, roadside_clock_ms, legacy_construction_costs, extensions) =
             (EXCLUDED.command_replay, EXCLUDED.table_unlocks, EXCLUDED.order_board_unlocked,
              EXCLUDED.completed_predefined_orders, EXCLUDED.active_special_order_slots, EXCLUDED.completed_tutorial_rows,
              EXCLUDED.farm_clock_ms, EXCLUDED.roadside_clock_ms, EXCLUDED.legacy_construction_costs, EXCLUDED.extensions)
         WHERE (replay_state.command_replay, replay_state.table_unlocks, replay_state.order_board_unlocked,
                replay_state.completed_predefined_orders, replay_state.active_special_order_slots, replay_state.completed_tutorial_rows,
                replay_state.farm_clock_ms, replay_state.roadside_clock_ms, replay_state.legacy_construction_costs::text, replay_state.extensions::text)
            IS DISTINCT FROM
               (EXCLUDED.command_replay, EXCLUDED.table_unlocks, EXCLUDED.order_board_unlocked,
                EXCLUDED.completed_predefined_orders, EXCLUDED.active_special_order_slots, EXCLUDED.completed_tutorial_rows,
                EXCLUDED.farm_clock_ms, EXCLUDED.roadside_clock_ms, EXCLUDED.legacy_construction_costs::text, EXCLUDED.extensions::text)",
        &[&key, &replay.command_replay, &replay.table_unlocks, &replay.order_board_unlocked,
          &predefined, &slots, &tutorial, &replay.farm_clock_ms.map(db_id),
          &replay.roadside_clock_ms.map(db_id), &super::json(&replay.legacy_construction_costs)?, &replay.extensions],
    )?;
    Ok(())
}

fn counters(map: &BTreeMap<u32, u32>) -> Result<(Vec<i32>, Vec<i32>)> {
    let mut ids = Vec::with_capacity(map.len());
    let mut quantities = Vec::with_capacity(map.len());
    for (&id, &quantity) in map {
        ids.push(i32::try_from(id)?);
        quantities.push(i32::try_from(quantity)?);
    }
    Ok((ids, quantities))
}

fn write_counters(client: &mut impl GenericClient, key: i64, player: &Player) -> Result<()> {
    let (ids, quantities) = counters(&player.stats)?;
    client.execute(
        "DELETE FROM player_statistics WHERE account_id = $1 AND NOT (statistic = ANY($2))",
        &[&key, &ids],
    )?;
    client.execute(
        "INSERT INTO player_statistics SELECT $1, * FROM unnest($2::integer[], $3::integer[])
         ON CONFLICT (account_id, statistic) DO UPDATE SET quantity = EXCLUDED.quantity
         WHERE player_statistics.quantity <> EXCLUDED.quantity",
        &[&key, &ids, &quantities],
    )?;
    let mut holders = Vec::new();
    let mut ids = Vec::new();
    let mut quantities = Vec::new();
    for (holder, values) in
        [0_i16, 1, 2]
            .into_iter()
            .zip([&player.inventory, &player.helpers[0], &player.helpers[1]])
    {
        let (items, counts) = counters(values)?;
        holders.extend(std::iter::repeat_n(holder, items.len()));
        ids.extend(items);
        quantities.extend(counts);
    }
    client.execute(
        "DELETE FROM inventory WHERE account_id = $1 AND NOT EXISTS (
             SELECT 1 FROM unnest($2::smallint[], $3::integer[]) AS next(holder, item)
             WHERE next.holder = inventory.holder AND next.item = inventory.item
         )",
        &[&key, &holders, &ids],
    )?;
    client.execute(
        "INSERT INTO inventory SELECT $1, * FROM unnest($2::smallint[], $3::integer[], $4::integer[])
         ON CONFLICT (account_id, holder, item) DO UPDATE SET quantity = EXCLUDED.quantity
         WHERE inventory.quantity <> EXCLUDED.quantity",
        &[&key, &holders, &ids, &quantities],
    )?;
    Ok(())
}

fn write_objects(client: &mut impl GenericClient, key: i64, objects: &[FarmObject]) -> Result<()> {
    let length = i32::try_from(objects.len())?;
    client.execute(
        "DELETE FROM farm_objects WHERE account_id = $1 AND position >= $2",
        &[&key, &length],
    )?;
    let positions: Vec<_> = (0..length).collect();
    let kinds: Vec<_> = objects
        .iter()
        .map(|object| object.kind.map(i64::from))
        .collect();
    let xs: Vec<_> = objects.iter().map(|object| object.x).collect();
    let ys: Vec<_> = objects.iter().map(|object| object.y).collect();
    let properties: Vec<_> = objects.iter().map(|object| &object.properties).collect();
    client.execute(
        "INSERT INTO farm_objects
         SELECT $1, * FROM unnest($2::integer[], $3::bigint[], $4::integer[], $5::integer[], $6::json[])
         ON CONFLICT (account_id, position) DO UPDATE SET (kind, x, y, properties) =
             (EXCLUDED.kind, EXCLUDED.x, EXCLUDED.y, EXCLUDED.properties)
         WHERE (farm_objects.kind, farm_objects.x, farm_objects.y, farm_objects.properties::text)
            IS DISTINCT FROM (EXCLUDED.kind, EXCLUDED.x, EXCLUDED.y, EXCLUDED.properties::text)",
        &[&key, &positions, &kinds, &xs, &ys, &properties],
    )?;
    Ok(())
}

fn write_roadside(client: &mut impl GenericClient, key: i64, stands: &[Stand]) -> Result<()> {
    let length = i32::try_from(stands.len())?;
    client.execute(
        "DELETE FROM roadside_stands WHERE account_id = $1 AND position >= $2",
        &[&key, &length],
    )?;
    let rows = Value::Array(stands.iter().enumerate().map(|(position, stand)| json!({
        "position": position, "item": stand.item, "quantity": stand.quantity,
        "price": stand.price, "buyer": stand.buyer.map(db_id), "advertised": stand.advertised,
    })).collect());
    client.execute(
        "INSERT INTO roadside_stands SELECT $1, * FROM json_to_recordset($2::json)
             AS next(position integer, item bigint, quantity bigint, price bigint, buyer bigint, advertised boolean)
         ON CONFLICT (account_id, position) DO UPDATE SET (item, quantity, price, buyer, advertised) =
             (EXCLUDED.item, EXCLUDED.quantity, EXCLUDED.price, EXCLUDED.buyer, EXCLUDED.advertised)
         WHERE (roadside_stands.item, roadside_stands.quantity, roadside_stands.price,
                roadside_stands.buyer, roadside_stands.advertised)
            IS DISTINCT FROM (EXCLUDED.item, EXCLUDED.quantity, EXCLUDED.price, EXCLUDED.buyer, EXCLUDED.advertised)",
        &[&key, &rows],
    )?;
    Ok(())
}
