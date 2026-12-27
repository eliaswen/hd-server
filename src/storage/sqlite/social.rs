use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};

use super::{db_id, decode, rows, unsigned};
use crate::game::neighborhood::{Member, Neighborhood, Neighborhoods, Report};

pub(super) fn load(db: &Connection) -> Result<Neighborhoods> {
    let next_id = db
        .query_row(
            "SELECT last_id FROM neighborhood_sequence WHERE singleton = 1",
            [],
            |row| unsigned(row, 0),
        )
        .optional()?
        .unwrap_or_default();
    let groups = rows(db, "SELECT id, settings FROM neighborhoods", [], |row| {
        let id = unsigned(row, 0)?;
        Ok((
            id,
            Neighborhood {
                id,
                settings: decode(row, 1)?,
                members: BTreeMap::new(),
                stream: Vec::new(),
                requests: BTreeMap::new(),
            },
        ))
    })?
    .into_iter()
    .collect();
    let mut state = Neighborhoods {
        next_id,
        groups,
        ..Default::default()
    };

    for (group, player, member) in rows(
        db,
        "SELECT neighborhood_id, player_id, name, role, level, joined_at FROM neighborhood_members",
        [],
        |row| {
            Ok((
                unsigned(row, 0)?,
                unsigned(row, 1)?,
                Member {
                    name: row.get(2)?,
                    role: row.get(3)?,
                    level: row.get(4)?,
                    joined_at: unsigned(row, 5)?,
                },
            ))
        },
    )? {
        state
            .groups
            .get_mut(&group)
            .context("missing neighborhood")?
            .members
            .insert(player, member);
    }
    for (group, position, entry) in rows(
        db,
        "SELECT neighborhood_id, position, entry FROM neighborhood_stream ORDER BY neighborhood_id, position",
        [],
        |row| Ok((unsigned(row, 0)?, row.get::<_, i64>(1)?, decode(row, 2)?)),
    )? {
        let stream = &mut state
            .groups
            .get_mut(&group)
            .context("missing neighborhood")?
            .stream;
        ensure!(
            position == stream.len() as i64,
            "non-contiguous neighborhood stream positions"
        );
        stream.push(entry);
    }
    for (group, player, entry) in rows(
        db,
        "SELECT neighborhood_id, player_id, stream_entry FROM neighborhood_requests",
        [],
        |row| Ok((unsigned(row, 0)?, unsigned(row, 1)?, unsigned(row, 2)?)),
    )? {
        state
            .groups
            .get_mut(&group)
            .context("missing neighborhood")?
            .requests
            .insert(player, entry);
    }
    state.inbox = rows(
        db,
        "SELECT player_id, entries FROM neighborhood_inbox",
        [],
        |row| Ok((unsigned(row, 0)?, decode(row, 1)?)),
    )?
    .into_iter()
    .collect();
    for (player, time, level) in rows(
        db,
        "SELECT player_id, join_at, level FROM neighborhood_join_delay",
        [],
        |row| {
            Ok((
                unsigned(row, 0)?,
                row.get::<_, Option<i64>>(1)?,
                row.get::<_, Option<u32>>(2)?,
            ))
        },
    )? {
        if let Some(time) = time {
            state.next_join_at.insert(player, time as u64);
        }
        if let Some(level) = level {
            state.join_delay_level.insert(player, level);
        }
    }
    state.reports = rows(
        db,
        "SELECT reporter, target, entry, reason FROM neighborhood_reports ORDER BY position",
        [],
        |row| {
            Ok(Report {
                reporter: unsigned(row, 0)?,
                target: unsigned(row, 1)?,
                entry: unsigned(row, 2)?,
                reason: row.get(3)?,
            })
        },
    )?;
    state.player_social = db
        .query_row("SELECT state FROM player_social WHERE singleton = 1", [], |row| decode(row, 0))
        .optional()?
        .unwrap_or_default();
    state.validate()?;
    Ok(state)
}

pub(super) fn save(db: &Connection, previous: &Neighborhoods, next: &Neighborhoods) -> Result<()> {
    next.validate()?;
    if next.player_social != previous.player_social {
        db.execute(
            "INSERT INTO player_social VALUES (1, ?1)
             ON CONFLICT (singleton) DO UPDATE SET state = excluded.state",
            [serde_json::to_string(&next.player_social)?],
        )?;
    }
    if previous.next_id != next.next_id {
        db.execute(
            "INSERT INTO neighborhood_sequence VALUES (1, ?1)
             ON CONFLICT (singleton) DO UPDATE SET last_id = excluded.last_id",
            [db_id(next.next_id)],
        )?;
    }
    // Remove the previous rows for changed groups first so that a player
    // can move between groups under the unique membership constraint.
    for (&id, group) in &previous.groups {
        if next.groups.get(&id) != Some(group) {
            db.execute("DELETE FROM neighborhoods WHERE id = ?1", [db_id(id)])?;
        }
    }
    for (&id, group) in &next.groups {
        if previous.groups.get(&id) != Some(group) {
            save_group(db, group)?;
        }
    }
    for &id in previous.inbox.keys() {
        if !next.inbox.contains_key(&id) {
            db.execute(
                "DELETE FROM neighborhood_inbox WHERE player_id = ?1",
                [db_id(id)],
            )?;
        }
    }
    for (&id, entries) in &next.inbox {
        if previous.inbox.get(&id) != Some(entries) {
            db.execute(
                "INSERT INTO neighborhood_inbox VALUES (?1, ?2)
                ON CONFLICT (player_id) DO UPDATE SET entries = excluded.entries",
                params![db_id(id), serde_json::to_string(entries)?],
            )?;
        }
    }
    let players: BTreeSet<_> = previous
        .next_join_at
        .keys()
        .chain(previous.join_delay_level.keys())
        .chain(next.next_join_at.keys())
        .chain(next.join_delay_level.keys())
        .copied()
        .collect();
    for id in players {
        let time = next.next_join_at.get(&id).copied();
        let level = next.join_delay_level.get(&id);
        if time == previous.next_join_at.get(&id).copied()
            && level == previous.join_delay_level.get(&id)
        {
            continue;
        }
        if time.is_none() && level.is_none() {
            db.execute(
                "DELETE FROM neighborhood_join_delay WHERE player_id = ?1",
                [db_id(id)],
            )?;
        } else {
            db.execute("INSERT INTO neighborhood_join_delay VALUES (?1, ?2, ?3)
                ON CONFLICT (player_id) DO UPDATE SET (join_at, level) = (excluded.join_at, excluded.level)",
                params![db_id(id), time.map(db_id), level])?;
        }
    }
    let shared = previous
        .reports
        .iter()
        .zip(&next.reports)
        .take_while(|(old, new)| old == new)
        .count();
    if shared != previous.reports.len() {
        db.execute(
            "DELETE FROM neighborhood_reports WHERE position >= ?1",
            [shared as i64],
        )?;
    }
    for (position, report) in next.reports.iter().enumerate().skip(shared) {
        db.execute(
            "INSERT INTO neighborhood_reports VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                position as i64,
                db_id(report.reporter),
                db_id(report.target),
                db_id(report.entry),
                report.reason
            ],
        )?;
    }
    Ok(())
}

fn save_group(db: &Connection, group: &Neighborhood) -> Result<()> {
    let key = db_id(group.id);
    db.execute(
        "INSERT INTO neighborhoods VALUES (?1, ?2)",
        params![key, serde_json::to_string(&group.settings)?],
    )?;
    let mut member =
        db.prepare_cached("INSERT INTO neighborhood_members VALUES (?1, ?2, ?3, ?4, ?5, ?6)")?;
    for (&player, m) in &group.members {
        member.execute(params![
            key,
            db_id(player),
            m.name,
            m.role,
            m.level,
            db_id(m.joined_at)
        ])?;
    }
    let mut entry = db.prepare_cached("INSERT INTO neighborhood_stream VALUES (?1, ?2, ?3)")?;
    for (position, record) in group.stream.iter().enumerate() {
        entry.execute(params![
            key,
            position as i64,
            serde_json::to_string(record)?
        ])?;
    }
    let mut request = db.prepare_cached("INSERT INTO neighborhood_requests VALUES (?1, ?2, ?3)")?;
    for (&player, &stream_entry) in &group.requests {
        request.execute(params![key, db_id(player), db_id(stream_entry)])?;
    }
    Ok(())
}
