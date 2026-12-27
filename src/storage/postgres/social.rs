use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, ensure};
use postgres::{GenericClient, Row};

use super::db_id;
use crate::game::neighborhood::{
    Entry, Inbox, InboxKind, Member, Neighborhood, Neighborhoods, Report, Settings, StreamKind,
};

fn id(row: &Row, column: usize) -> u64 {
    row.get::<_, i64>(column) as u64
}

fn text(row: &Row, column: usize) -> Result<String> {
    String::from_utf8(row.get(column)).context("invalid UTF-8 in neighborhood data")
}

fn badge(row: &Row, column: usize) -> Result<[u32; 3]> {
    let values: Vec<u32> = row
        .get::<_, Vec<i64>>(column)
        .into_iter()
        .map(u32::try_from)
        .collect::<Result<_, _>>()?;
    values
        .try_into()
        .map_err(|_| anyhow::anyhow!("invalid neighborhood badge length"))
}

fn group(state: &mut Neighborhoods, group_id: u64) -> Result<&mut Neighborhood> {
    state
        .groups
        .get_mut(&group_id)
        .context("neighborhood does not exist")
}

pub(super) fn load(client: &mut impl GenericClient) -> Result<Neighborhoods> {
    let next_id = client
        .query_opt(
            "SELECT last_id FROM neighborhood_sequence WHERE singleton",
            &[],
        )?
        .map(|row| id(&row, 0))
        .unwrap_or_default();
    let mut state = Neighborhoods {
        next_id,
        ..Default::default()
    };
    for row in client.query(
        "SELECT id, name, motto, description, badge, kind, min_level, flag, language, tags FROM neighborhoods", &[],
    )? {
        let group_id = id(&row, 0);
        state.groups.insert(group_id, Neighborhood {
            id: group_id,
            settings: Settings {
                name: text(&row, 1)?,
                motto: text(&row, 2)?,
                description: text(&row, 3)?,
                badge: badge(&row, 4)?,
                kind: row.get::<_, i32>(5) as u32,
                min_level: row.get::<_, i32>(6) as u32,
                flag: row.get(7),
                language: text(&row, 8)?,
                tags: id(&row, 9),
            },
            members: BTreeMap::new(),
            stream: Vec::new(),
            requests: BTreeMap::new(),
        });
    }
    for row in client.query(
        "SELECT neighborhood_id, player_id, name, role, level, joined_at FROM neighborhood_members",
        &[],
    )? {
        group(&mut state, id(&row, 0))?.members.insert(
            id(&row, 1),
            Member {
                name: text(&row, 2)?,
                role: row.get::<_, i32>(3) as u32,
                level: row.get::<_, i64>(4) as u32,
                joined_at: id(&row, 5),
            },
        );
    }
    for row in client.query(
        "SELECT neighborhood_id, position, entry_id, author, name, role, kind, message, event_kind, other_player, other_name, author_level, created_at
         FROM neighborhood_stream ORDER BY neighborhood_id, position",
        &[],
    )? {
        let stream = &mut group(&mut state, id(&row, 0))?.stream;
        ensure!(stream.len() == row.get::<_, i32>(1) as usize, "non-contiguous neighborhood stream positions");
        let kind = match row.get::<_, &str>(6) {
            "chat" => StreamKind::Chat(text(&row, 7)?),
            "request" => StreamKind::Request(text(&row, 7)?),
            "notice" => StreamKind::Notice(text(&row, 7)?),
            "event" => StreamKind::Event {
                kind: row.get::<_, i64>(8) as u32,
                other_id: id(&row, 9),
                other_name: text(&row, 10)?,
            },
            value => anyhow::bail!("unknown neighborhood stream kind {value}"),
        };
        stream.push(Entry {
            id: id(&row, 2), author: id(&row, 3), name: text(&row, 4)?,
            role: row.get::<_, i64>(5) as u32, level: row.get::<_, i64>(11) as u32,
            created_at: id(&row, 12), kind, seen: BTreeSet::new(),
        });
    }
    for row in client.query(
        "SELECT neighborhood_id, position, player_id FROM neighborhood_stream_seen",
        &[],
    )? {
        group(&mut state, id(&row, 0))?.stream[row.get::<_, i32>(1) as usize]
            .seen
            .insert(id(&row, 2));
    }
    for row in client.query(
        "SELECT neighborhood_id, player_id, stream_entry FROM neighborhood_requests",
        &[],
    )? {
        group(&mut state, id(&row, 0))?
            .requests
            .insert(id(&row, 1), id(&row, 2));
    }
    for row in client.query("SELECT player_id FROM neighborhood_inbox_owners", &[])? {
        state.inbox.insert(id(&row, 0), Vec::new());
    }
    for row in client.query(
        "SELECT player_id, position, entry_id, neighborhood_id, name, badge, actor, actor_name, kind
         FROM neighborhood_inbox ORDER BY player_id, position",
        &[],
    )? {
        let inbox = state.inbox.get_mut(&id(&row, 0)).context("missing neighborhood inbox owner")?;
        ensure!(inbox.len() == row.get::<_, i32>(1) as usize, "non-contiguous neighborhood inbox positions");
        let kind = match row.get::<_, &str>(8) {
            "invitation" => InboxKind::Invitation,
            "kick" => InboxKind::Kick,
            "settings" => InboxKind::Settings,
            "accepted" => InboxKind::Accepted,
            value => anyhow::bail!("unknown neighborhood inbox kind {value}"),
        };
        inbox.push(Inbox {
            id: id(&row, 2), neighborhood: id(&row, 3), name: text(&row, 4)?, badge: badge(&row, 5)?,
            actor: id(&row, 6), actor_name: text(&row, 7)?, kind,
        });
    }
    for row in client.query(
        "SELECT player_id, join_at, level FROM neighborhood_join_delay",
        &[],
    )? {
        let player = id(&row, 0);
        if let Some(time) = row.get::<_, Option<i64>>(1) {
            state.next_join_at.insert(player, time as u64);
        }
        if let Some(level) = row.get::<_, Option<i64>>(2) {
            state.join_delay_level.insert(player, level as u32);
        }
    }
    for row in client.query(
        "SELECT reporter, target, entry, reason FROM neighborhood_reports ORDER BY position",
        &[],
    )? {
        state.reports.push(Report {
            reporter: id(&row, 0),
            target: id(&row, 1),
            entry: id(&row, 2),
            reason: row.get::<_, i64>(3) as u32,
        });
    }
    if let Some(row) = client.query_opt("SELECT state FROM player_social WHERE singleton = 1", &[])? {
        state.player_social = serde_json::from_value(row.get(0))?;
    }
    state.validate()?;
    Ok(state)
}

pub(super) fn save(
    client: &mut impl GenericClient,
    previous: &Neighborhoods,
    next: &Neighborhoods,
) -> Result<()> {

    if next.player_social != previous.player_social {
        client.execute(
            "INSERT INTO player_social VALUES (1, $1)
             ON CONFLICT (singleton) DO UPDATE SET state = excluded.state",
            &[&serde_json::to_value(&next.player_social)?],
        )?;
    }
    if previous.next_id != next.next_id {
        if next.next_id == 0 {
            client.execute("DELETE FROM neighborhood_sequence", &[])?;
        } else {
            client.execute(
                "INSERT INTO neighborhood_sequence VALUES (true, $1)
                 ON CONFLICT (singleton) DO UPDATE SET last_id = EXCLUDED.last_id",
                &[&db_id(next.next_id)],
            )?;
        }
    }
    // Remove old membership rows for all changed groups before inserting any,
    // allowing a player to move between groups under the uniqueness constraint.
    for (&id, old) in &previous.groups {
        if next.groups.get(&id) != Some(old) {
            client.execute("DELETE FROM neighborhoods WHERE id = $1", &[&db_id(id)])?;
        }
    }
    for (&id, group) in &next.groups {
        if previous.groups.get(&id) != Some(group) {
            save_group(client, group)?;
        }
    }
    for (&id, old) in &previous.inbox {
        if next.inbox.get(&id) != Some(old) {
            client.execute(
                "DELETE FROM neighborhood_inbox_owners WHERE player_id = $1",
                &[&db_id(id)],
            )?;
        }
    }
    for (&id, items) in &next.inbox {
        if previous.inbox.get(&id) != Some(items) {
            save_inbox(client, db_id(id), items)?;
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
    for player in players {
        let time = next.next_join_at.get(&player).copied();
        let level = next.join_delay_level.get(&player).copied();
        if time == previous.next_join_at.get(&player).copied()
            && level == previous.join_delay_level.get(&player).copied()
        {
            continue;
        }
        if time.is_none() && level.is_none() {
            client.execute(
                "DELETE FROM neighborhood_join_delay WHERE player_id = $1",
                &[&db_id(player)],
            )?;
        } else {
            client.execute(
                "INSERT INTO neighborhood_join_delay VALUES ($1, $2, $3)
                 ON CONFLICT (player_id) DO UPDATE SET (join_at, level) = (EXCLUDED.join_at, EXCLUDED.level)",
                &[&db_id(player), &time.map(db_id), &level.map(i64::from)],
            )?;
        }
    }
    let shared = previous
        .reports
        .iter()
        .zip(&next.reports)
        .take_while(|(old, new)| old == new)
        .count();
    if shared != previous.reports.len() {
        client.execute(
            "DELETE FROM neighborhood_reports WHERE position >= $1",
            &[&i32::try_from(shared)?],
        )?;
    }
    for (position, report) in next.reports.iter().enumerate().skip(shared) {
        client.execute(
            "INSERT INTO neighborhood_reports VALUES ($1, $2, $3, $4, $5)",
            &[
                &i32::try_from(position)?,
                &db_id(report.reporter),
                &db_id(report.target),
                &db_id(report.entry),
                &i64::from(report.reason),
            ],
        )?;
    }
    Ok(())
}

fn save_group(client: &mut impl GenericClient, group: &Neighborhood) -> Result<()> {
    let key = db_id(group.id);
    let s = &group.settings;
    client.execute(
        "INSERT INTO neighborhoods VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
        &[
            &key,
            &s.name.as_bytes(),
            &s.motto.as_bytes(),
            &s.description.as_bytes(),
            &&s.badge.map(i64::from)[..],
            &(s.kind as i32),
            &(s.min_level as i32),
            &s.flag,
            &s.language.as_bytes(),
            &db_id(s.tags),
        ],
    )?;
    for (&player, m) in &group.members {
        client.execute(
            "INSERT INTO neighborhood_members VALUES ($1, $2, $3, $4, $5, $6)",
            &[
                &key,
                &db_id(player),
                &m.name.as_bytes(),
                &(m.role as i32),
                &i64::from(m.level),
                &db_id(m.joined_at),
            ],
        )?;
    }
    for (position, entry) in group.stream.iter().enumerate() {
        let (kind, message, event_kind, other_player, other_name) = match &entry.kind {
            StreamKind::Chat(value) => ("chat", Some(value.as_bytes()), None, None, None),
            StreamKind::Request(value) => ("request", Some(value.as_bytes()), None, None, None),
            StreamKind::Notice(value) => ("notice", Some(value.as_bytes()), None, None, None),
            StreamKind::Event {
                kind,
                other_id,
                other_name,
            } => (
                "event",
                None,
                Some(i64::from(*kind)),
                Some(db_id(*other_id)),
                Some(other_name.as_bytes()),
            ),
        };
        let position = i32::try_from(position)?;
        client.execute(
            "INSERT INTO neighborhood_stream VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)",
            &[
                &key,
                &position,
                &db_id(entry.id),
                &db_id(entry.author),
                &entry.name.as_bytes(),
                &i64::from(entry.role),
                &kind,
                &message,
                &event_kind,
                &other_player,
                &other_name,
                &i64::from(entry.level),
                &db_id(entry.created_at),
            ],
        )?;
        let seen: Vec<_> = entry.seen.iter().copied().map(db_id).collect();
        client.execute(
            "INSERT INTO neighborhood_stream_seen SELECT $1, $2, * FROM unnest($3::bigint[])",
            &[&key, &position, &seen],
        )?;
    }
    for (&player, &entry) in &group.requests {
        client.execute(
            "INSERT INTO neighborhood_requests VALUES ($1, $2, $3)",
            &[&key, &db_id(player), &db_id(entry)],
        )?;
    }
    Ok(())
}

fn save_inbox(client: &mut impl GenericClient, key: i64, items: &[Inbox]) -> Result<()> {
    client.execute("INSERT INTO neighborhood_inbox_owners VALUES ($1)", &[&key])?;
    for (position, item) in items.iter().enumerate() {
        let kind = match item.kind {
            InboxKind::Invitation => "invitation",
            InboxKind::Kick => "kick",
            InboxKind::Settings => "settings",
            InboxKind::Accepted => "accepted",
        };
        client.execute(
            "INSERT INTO neighborhood_inbox VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
            &[
                &key,
                &i32::try_from(position)?,
                &db_id(item.id),
                &db_id(item.neighborhood),
                &item.name.as_bytes(),
                &&item.badge.map(i64::from)[..],
                &db_id(item.actor),
                &item.actor_name.as_bytes(),
                &kind,
            ],
        )?;
    }
    Ok(())
}
