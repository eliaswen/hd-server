//! SQLite persistence with one embedded database and native transactions.
mod farms;
mod social;
#[cfg(test)]
mod tests;

use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::ErrorKind,
    os::unix::fs::OpenOptionsExt,
    path::Path,
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Params, Row, TransactionBehavior, params,
};
use serde::de::DeserializeOwned;

use super::{
    Account, Backend, PlayerProgress,
    migration::{Archive, ArchiveAccount, verify_farm},
    model::{Counter, Farm, TurnRecord, adjusted_quantity},
};
use crate::game::{neighborhood::Neighborhoods, progression::EXP_LEVEL};

const APPLICATION_ID: i32 = 0x4844_5356; // HDSV
const SCHEMA: &[&str] = &[include_str!("001_initial.sql"), include_str!("002_coin_balance.sql"), include_str!("003_player_social.sql")];

pub(super) struct SqliteBackend {
    db: Connection,
}

impl SqliteBackend {
    /// Open an existing database without initializing or upgrading it.
    pub(super) fn open_export(path: &Path) -> Result<Self> {
        ensure!(path.is_file(), "SQLite source does not exist: {}", path.display());
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
        db.busy_timeout(Duration::from_secs(1))?;
        db.execute_batch("PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE;")
            .context("acquiring exclusive SQLite source lock")?;
        let application: i32 = db.pragma_query_value(None, "application_id", |row| row.get(0))?;
        let version: u32 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
        ensure!(application == APPLICATION_ID && version as usize == SCHEMA.len(),
            "SQLite source is not a current hd-server save database");
        let integrity: String = db.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
        ensure!(integrity == "ok", "SQLite source integrity check failed: {integrity}");
        let violations = db.prepare("PRAGMA foreign_key_check")?.query([])?.next()?.is_some();
        ensure!(!violations, "SQLite source has foreign key violations");
        Ok(Self { db })
    }

    pub(super) fn archive(&self) -> Result<Archive> {
        let accounts = self.accounts()?.into_iter().map(|account| {
            ensure!(account.id > 0 && !account.pass_token.is_empty(), "invalid stored account");
            let id = account.id;
            Ok(ArchiveAccount { account, farm: self.load_farm(id)?, turns: read_turns(&self.db, db_id(id), -1)? })
        }).collect::<Result<Vec<_>>>()?;
        Ok(Archive { accounts, neighborhoods: self.load_neighborhoods()?, resets: reset_times(&self.db)? })
    }

    pub fn open(path: &Path) -> Result<Self> {
        Self::open_database(path)
            .with_context(|| format!("opening SQLite save database {}", path.display()))
    }

    fn open_database(path: &Path) -> Result<Self> {
        let filename = path
            .file_name()
            .context("missing SQLite database filename")?;
        let parent = path
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        fs::create_dir_all(parent)?;
        let path = parent.canonicalize()?.join(filename);
        // Pre-create new saves with restrictive permissions before SQLite
        // writes credentials. An existing file keeps its current permissions.
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
        let mut db = Connection::open_with_flags(
            path.canonicalize()?,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        db.busy_timeout(Duration::from_secs(1))?;
        db.execute_batch(
            "PRAGMA foreign_keys = ON; PRAGMA synchronous = FULL; PRAGMA locking_mode = EXCLUSIVE;",
        )?;
        // Acquiring this lock before inspecting the schema also protects
        // compound Store reads and writes across server processes. In
        // exclusive locking mode SQLite retains it after committing.
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Exclusive)
            .context("acquiring exclusive SQLite save lock")?;
        let application: i32 = tx.pragma_query_value(None, "application_id", |row| row.get(0))?;
        let version: u32 = tx.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if application == 0 {
            let empty = tx.query_row(
                "SELECT NOT EXISTS(SELECT 1 FROM sqlite_schema)",
                [],
                |row| row.get::<_, bool>(0),
            )?;
            ensure!(
                version == 0 && empty,
                "SQLite database belongs to another application"
            );
            tx.pragma_update(None, "application_id", APPLICATION_ID)?;
        } else {
            ensure!(
                application == APPLICATION_ID,
                "SQLite database belongs to another application"
            );
            ensure!(version > 0, "missing SQLite save schema version");
        }
        ensure!(
            version as usize <= SCHEMA.len(),
            "SQLite save schema is newer than this server"
        );
        for (index, sql) in SCHEMA.iter().enumerate().skip(version as usize) {
            tx.execute_batch(sql)
                .with_context(|| format!("applying SQLite save migration {}", index + 1))?;
            tx.pragma_update(None, "user_version", (index + 1) as u32)?;
        }
        tx.commit()?;
        Ok(Self { db })
    }

    pub(super) fn import(&mut self, archive: &Archive) -> Result<()> {
        let tx = self.db.transaction()?;
        let empty = tx.query_row("SELECT NOT EXISTS(SELECT 1 FROM accounts)", [], |row| {
            row.get::<_, bool>(0)
        })?;
        ensure!(
            empty && social::load(&tx)? == Neighborhoods::default() && reset_times(&tx)?.is_empty(),
            "SQLite destination already contains saved state"
        );
        for ArchiveAccount {
            account,
            farm,
            turns,
        } in &archive.accounts
        {
            let key = db_id(account.id);
            write_account(&tx, account)?;
            farms::save(&tx, key, farm)?;
            for turn in turns {
                insert_turn(&tx, key, turn)?;
            }
            verify_farm(farm, farms::load(&tx, key)?)
                .with_context(|| format!("verifying account {}", account.id))?;
            ensure!(
                read_turns(&tx, key, -1)? == *turns
                    && read_account(&tx, key)?.as_ref() == Some(account),
                "account metadata or turn history differs after import for {}",
                account.id
            );
        }
        social::save(&tx, &Neighborhoods::default(), &archive.neighborhoods)?;
        for (&id, &time) in &archive.resets {
            tx.execute(
                "INSERT INTO development_resets VALUES (?1, ?2)",
                [db_id(id), db_id(time)],
            )?;
        }
        ensure!(
            social::load(&tx)? == archive.neighborhoods,
            "neighborhood verification failed"
        );
        ensure!(
            reset_times(&tx)? == archive.resets,
            "development reset verification failed"
        );
        tx.commit()?;
        Ok(())
    }
}

// Store the complete u64 range in SQLite's signed 64-bit integer.
fn db_id(value: u64) -> i64 {
    value as i64
}
fn unsigned(row: &Row<'_>, index: usize) -> rusqlite::Result<u64> {
    Ok(row.get::<_, i64>(index)? as u64)
}

fn rows<T>(
    db: &Connection,
    sql: &str,
    bindings: impl Params,
    read: impl FnMut(&Row<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>> {
    Ok(db
        .prepare_cached(sql)?
        .query_map(bindings, read)?
        .collect::<rusqlite::Result<_>>()?)
}

fn decode<T: DeserializeOwned>(row: &Row<'_>, index: usize) -> rusqlite::Result<T> {
    let value: String = row.get(index)?;
    serde_json::from_str(&value).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            index,
            rusqlite::types::Type::Text,
            Box::new(error),
        )
    })
}

fn account(row: &Row<'_>) -> rusqlite::Result<Account> {
    Ok(Account {
        id: unsigned(row, 0)?,
        pass_token: row.get(1)?,
        created_at: row.get(2)?,
    })
}

fn read_account(db: &Connection, key: i64) -> Result<Option<Account>> {
    Ok(db
        .query_row(
            "SELECT id, pass_token, created_at FROM accounts WHERE id = ?1",
            [key],
            account,
        )
        .optional()?)
}

fn write_account(db: &Connection, account: &Account) -> Result<()> {
    db.execute(
        "INSERT INTO accounts VALUES (?1, ?2, ?3)
         ON CONFLICT (id) DO UPDATE SET pass_token = excluded.pass_token",
        params![db_id(account.id), account.pass_token, account.created_at],
    )?;
    Ok(())
}

fn insert_turn(db: &Connection, key: i64, turn: &TurnRecord) -> Result<()> {
    db.execute(
        "INSERT INTO turns (account_id, record) VALUES (?1, ?2)",
        params![key, serde_json::to_string(turn)?],
    )?;
    Ok(())
}

fn read_turns(db: &Connection, key: i64, limit: i64) -> Result<Vec<TurnRecord>> {
    let mut turns = rows(
        db,
        "SELECT record FROM turns WHERE account_id = ?1 ORDER BY sequence DESC LIMIT ?2",
        params![key, limit],
        |row| decode(row, 0),
    )?;
    turns.reverse();
    Ok(turns)
}

fn reset_times(db: &Connection) -> Result<BTreeMap<u64, u64>> {
    Ok(rows(
        db,
        "SELECT account_id, time_ms FROM development_resets",
        [],
        |row| Ok((unsigned(row, 0)?, unsigned(row, 1)?)),
    )?
    .into_iter()
    .collect())
}

fn adjust(db: &Connection, key: i64, changes: &[(Counter, i64)]) -> Result<Vec<u32>> {
    changes
        .iter()
        .map(|&(counter, delta)| {
            let (holder, kind) = match counter {
                Counter::Balance(balance) => (-1, balance.id()),
                Counter::Inventory(item) => (0, item),
            };
            let next = adjusted_quantity(quantity(db, key, holder, kind)?, delta)?;
            db.execute(
                "INSERT INTO counters VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (account_id, holder, kind) DO UPDATE SET quantity = excluded.quantity",
                params![key, holder, kind, next],
            )?;
            Ok(next)
        })
        .collect()
}

fn quantity(db: &Connection, key: i64, holder: i32, kind: u32) -> Result<u32> {
    Ok(db
        .query_row(
            "SELECT quantity FROM counters WHERE account_id = ?1 AND holder = ?2 AND kind = ?3",
            params![key, holder, kind],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(0))
}

impl Backend for SqliteBackend {
    fn accounts(&self) -> Result<Vec<Account>> {
        rows(
            &self.db,
            "SELECT id, pass_token, created_at FROM accounts ORDER BY (id < 0), id",
            [],
            account,
        )
    }

    fn account(&self, id: u64) -> Result<Option<Account>> {
        read_account(&self.db, db_id(id))
    }

    fn next_account_id(&self) -> Result<u64> {
        let last = self
            .db
            .query_row(
                "SELECT id FROM accounts ORDER BY (id < 0) DESC, id DESC LIMIT 1",
                [],
                |row| unsigned(row, 0),
            )
            .optional()?
            .unwrap_or(0);
        last.checked_add(1).context("account IDs exhausted")
    }

    fn save_account(&mut self, account: &Account, initial: &Farm) -> Result<()> {
        let tx = self.db.transaction()?;
        let key = db_id(account.id);
        write_account(&tx, account)?;
        let exists = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM farms WHERE account_id = ?1)",
            [key],
            |row| row.get::<_, bool>(0),
        )?;
        if !exists {
            farms::save(&tx, key, initial)?;
        }
        tx.commit()?;
        Ok(())
    }

    fn load_farm(&self, id: u64) -> Result<Farm> {
        farms::load(&self.db, db_id(id))
    }

    fn save_farm(&mut self, id: u64, farm: &Farm) -> Result<()> {
        let tx = self.db.transaction()?;
        farms::save(&tx, db_id(id), farm)?;
        tx.commit()?;
        Ok(())
    }

    fn save_farm_and_social(&mut self, id: u64, farm: &Farm, (previous, next): super::SocialChange<'_>) -> Result<()> {
        let tx = self.db.transaction()?;
        farms::save(&tx, db_id(id), farm)?;
        social::save(&tx, previous, next)?;
        tx.commit()?;
        Ok(())
    }

    fn save_farm_pair_with_social(&mut self, first: (u64, &Farm), second: (u64, &Farm), state: Option<super::SocialChange<'_>>) -> Result<()> {
        let tx = self.db.transaction()?;
        farms::save(&tx, db_id(first.0), first.1)?;
        farms::save(&tx, db_id(second.0), second.1)?;
        if let Some((previous, next)) = state {
            social::save(&tx, previous, next)?;
        }
        tx.commit()?;
        Ok(())
    }

    fn progress(&self, id: u64) -> Result<PlayerProgress> {
        let stats = rows(
            &self.db,
            "SELECT kind, quantity FROM counters WHERE account_id = ?1 AND holder = -1
             AND kind IN (1900000, 1900001, 1900002, 1900003, 1900131)",
            [db_id(id)],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?
        .into_iter()
        .collect();
        Ok(PlayerProgress::from_stats(&stats))
    }

    fn player_identity(&self, id: u64) -> Result<(Option<String>, u32)> {
        Ok(self.db.query_row(
            "SELECT farms.name, COALESCE(level.quantity, 1) FROM farms
             LEFT JOIN counters AS level ON level.account_id = farms.account_id AND level.holder = -1 AND level.kind = ?2
             WHERE farms.account_id = ?1",
            params![db_id(id), EXP_LEVEL], |row| Ok((row.get(0)?, row.get(1)?)))?)
    }

    fn inventory_quantity(&self, id: u64, item: u32) -> Result<u32> {
        quantity(&self.db, db_id(id), 0, item)
    }

    fn adjust_counters(&mut self, id: u64, changes: &[(Counter, i64)]) -> Result<Vec<u32>> {
        let tx = self.db.transaction()?;
        let totals = adjust(&tx, db_id(id), changes)?;
        tx.commit()?;
        Ok(totals)
    }

    fn rename_farm(&mut self, id: u64, name: String) -> Result<()> {
        self.db.execute(
            "UPDATE farms SET name = ?2 WHERE account_id = ?1 AND name IS NOT ?2",
            params![db_id(id), name],
        )?;
        Ok(())
    }

    fn move_object(&mut self, id: u64, position: usize, x: i32, y: i32) -> Result<()> {
        let position = i64::try_from(position).context("farm object does not exist")?;
        let key = db_id(id);
        let situated = self
            .db
            .query_row(
                "SELECT x IS NOT NULL AND y IS NOT NULL FROM farm_objects
            WHERE account_id = ?1 AND position = ?2",
                params![key, position],
                |row| row.get::<_, bool>(0),
            )
            .optional()?
            .context("farm object does not exist")?;
        ensure!(situated, "farm object has no position");
        self.db.execute(
            "UPDATE farm_objects SET x = ?3, y = ?4 WHERE account_id = ?1 AND position = ?2",
            params![key, position, x, y],
        )?;
        Ok(())
    }

    fn load_neighborhoods(&self) -> Result<Neighborhoods> {
        social::load(&self.db)
    }

    fn save_neighborhoods(
        &mut self,
        previous: &Neighborhoods,
        state: &Neighborhoods,
    ) -> Result<()> {
        let tx = self.db.transaction()?;
        social::save(&tx, previous, state)?;
        tx.commit()?;
        Ok(())
    }

    fn save_neighborhood_creation(
        &mut self,
        previous: &Neighborhoods,
        state: &Neighborhoods,
        id: u64,
        changes: &[(Counter, i64)],
    ) -> Result<()> {
        let tx = self.db.transaction()?;
        adjust(&tx, db_id(id), changes)?;
        social::save(&tx, previous, state)?;
        tx.commit()?;
        Ok(())
    }

    fn reset_home(&mut self, id: u64, initial: &Farm, now_ms: u64) -> Result<bool> {
        let tx = self.db.transaction()?;
        let resets = reset_times(&tx)?;
        if resets
            .get(&id)
            .is_some_and(|&last| now_ms.saturating_sub(last) < 30_000)
        {
            return Ok(false);
        }
        for (id, time) in resets {
            if now_ms.saturating_sub(time) >= 30_000 {
                tx.execute(
                    "DELETE FROM development_resets WHERE account_id = ?1",
                    [db_id(id)],
                )?;
            }
        }
        let key = db_id(id);
        farms::save(&tx, key, initial)?;
        tx.execute("DELETE FROM turns WHERE account_id = ?1", [key])?;
        tx.execute(
            "INSERT INTO development_resets VALUES (?1, ?2)
            ON CONFLICT (account_id) DO UPDATE SET time_ms = excluded.time_ms",
            [key, db_id(now_ms)],
        )?;
        tx.commit()?;
        Ok(true)
    }

    fn commit_turn(&mut self, id: u64, farm: Option<&Farm>, row: &TurnRecord, state: Option<super::SocialChange<'_>>) -> Result<()> {
        let tx = self.db.transaction()?;
        let key = db_id(id);
        if let Some(farm) = farm {
            farms::save(&tx, key, farm)?;
        }
        insert_turn(&tx, key, row)?;
        if let Some((previous, next)) = state {
            social::save(&tx, previous, next)?;
        }
        tx.commit()?;
        Ok(())
    }

    fn turns(&self, id: u64) -> Result<Vec<TurnRecord>> {
        read_turns(&self.db, db_id(id), 100)
    }
}
