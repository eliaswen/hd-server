//! PostgreSQL owns a dedicated schema and one connection. A worker thread
//! keeps the synchronous client outside Tokio's runtime while Store serializes
//! logical operations for this save location.

mod farms;
mod social;
#[cfg(test)]
mod tests;

use std::{
    collections::BTreeMap,
    sync::mpsc,
    thread::{self, JoinHandle},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use postgres::{Client, Config, GenericClient, NoTls, config::SslMode};
use serde_json::Value;

use super::{
    Account, Backend, PlayerProgress,
    migration::{Archive, ArchiveAccount},
    model::{Counter, Farm, TurnRecord, adjusted_quantity},
};
use crate::game::neighborhood::Neighborhoods;

type Command = Box<dyn FnOnce(&mut Client) + Send>;

pub(super) struct PostgresBackend {
    commands: Option<mpsc::Sender<Command>>,
    worker: Option<JoinHandle<()>>,
}

impl Drop for PostgresBackend {
    fn drop(&mut self) {
        self.commands.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl PostgresBackend {
    pub fn open(connection: String) -> Result<Self> {
        let (commands, requests) = mpsc::channel::<Command>();
        let (started, ready) = mpsc::sync_channel(0);
        let worker =
            thread::Builder::new()
                .name("hd-postgres".into())
                .spawn(move || {
                    match connect(&connection).and_then(|mut client| {
                        migrate(&mut client)?;
                        Ok(client)
                    }) {
                        Ok(mut client) => {
                            if started.send(Ok(())).is_ok() {
                                for work in requests {
                                    work(&mut client);
                                }
                            }
                        }
                        Err(error) => {
                            let _ = started.send(Err(error));
                        }
                    }
                })?;
        let backend = Self {
            commands: Some(commands),
            worker: Some(worker),
        };
        ready
            .recv()
            .context("PostgreSQL worker exited during startup")??;
        Ok(backend)
    }

    fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Client) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let (done, result) = mpsc::sync_channel(0);
        self.commands
            .as_ref()
            .unwrap()
            .send(Box::new(move |client| {
                let _ = done.send(work(client));
            }))
            .map_err(|_| anyhow::anyhow!("PostgreSQL worker stopped"))?;
        result
            .recv()
            .context("PostgreSQL worker exited while handling a save")?
    }

    pub(super) fn import(&mut self, archive: Archive) -> Result<()> {
        self.run(move |client| {
            let mut tx = client.transaction()?;
            ensure!(
                tx.query_opt("SELECT 1 FROM accounts LIMIT 1", &[])?
                    .is_none(),
                "PostgreSQL destination already contains accounts"
            );
            ensure!(
                social::load(&mut tx)? == Neighborhoods::default(),
                "PostgreSQL destination already contains neighborhood state"
            );
            ensure!(
                reset_times(&mut tx)?.is_empty(),
                "PostgreSQL destination already contains development resets"
            );
            for ArchiveAccount {
                account,
                farm,
                turns,
            } in &archive.accounts
            {
                let key = db_id(account.id);
                upsert_account(&mut tx, account)?;
                farms::save(&mut tx, key, farm)?;
                for turn in turns {
                    insert_turn(&mut tx, key, turn)?;
                }
                let loaded = farms::load(&mut tx, key)?;
                let saved = read_turns(&mut tx, key, i64::MAX)?;
                super::migration::verify_farm(farm, loaded)?;
                ensure!(
                    saved == *turns,
                    "turn log verification failed for account {}",
                    account.id
                );
                ensure!(
                    load_account(&mut tx, key)?.as_ref() == Some(account),
                    "account verification failed for account {}",
                    account.id
                );
            }
            social::save(&mut tx, &Neighborhoods::default(), &archive.neighborhoods)?;
            for (&id, &time) in &archive.resets {
                tx.execute(
                    "INSERT INTO development_resets VALUES ($1, $2)",
                    &[&db_id(id), &db_id(time)],
                )?;
            }
            ensure!(
                social::load(&mut tx)? == archive.neighborhoods,
                "neighborhood verification failed"
            );
            ensure!(
                reset_times(&mut tx)? == archive.resets,
                "development reset verification failed"
            );
            tx.commit()?;
            Ok(())
        })
    }
}

fn connect(connection: &str) -> Result<Client> {
    let mut config: Config = connection
        .parse()
        .context("invalid PostgreSQL connection configuration")?;
    config.connect_timeout(Duration::from_secs(10));
    // Unix sockets use their existing OS protections.
    let sockets_only = config.get_hostaddrs().is_empty()
        && !config.get_hosts().is_empty()
        && config
            .get_hosts()
            .iter()
            .all(|host| matches!(host, postgres::config::Host::Unix(_)));
    let client = if sockets_only || config.get_ssl_mode() == SslMode::Disable {
        config.connect(NoTls)
    } else {
        config.ssl_mode(SslMode::Require);
        let mut roots = rustls::RootCertStore::empty();
        let certificates = rustls_native_certs::load_native_certs();
        roots.add_parsable_certificates(certificates.certs);
        // The ring provider builds on the server's Unix and Android targets.
        #[allow(deprecated)]
        let provider = rustls::crypto::ring::default_provider();
        let tls = rustls::ClientConfig::builder_with_provider(provider.into())
            .with_safe_default_protocol_versions()?
            .with_root_certificates(roots)
            .with_no_client_auth();
        config.connect(tokio_postgres_rustls::MakeRustlsConnect::new(tls))
    };
    client.context("connecting to PostgreSQL storage")
}

fn migrate(client: &mut Client) -> Result<()> {
    let locked: bool = client
        .query_one("SELECT pg_try_advisory_lock(1212437332, 1)", &[])?
        .get(0);
    ensure!(
        locked,
        "PostgreSQL save database is already in use by another server"
    );
    let mut tx = client.transaction()?;
    tx.batch_execute(
        "CREATE SCHEMA IF NOT EXISTS hd_storage;
         SET search_path = hd_storage;
         CREATE TABLE IF NOT EXISTS schema_versions (
             version integer PRIMARY KEY CHECK (version > 0)
         );",
    )?;
    let version: Option<i32> = tx
        .query_one("SELECT max(version) FROM schema_versions", &[])?
        .get(0);
    let known = [include_str!("001_initial.sql"), include_str!("002_coin_balance.sql"), include_str!("003_neighborhood_fields.sql"), include_str!("004_player_social.sql")];
    let latest = i32::try_from(known.len())?;
    ensure!(
        version.unwrap_or(0) <= latest,
        "PostgreSQL storage schema is newer than this server"
    );
    for (index, sql) in known.iter().enumerate().skip(version.unwrap_or(0) as usize) {
        tx.batch_execute(sql)
            .with_context(|| format!("applying PostgreSQL storage migration {}", index + 1))?;
        tx.execute(
            "INSERT INTO schema_versions (version) VALUES ($1)",
            &[&((index + 1) as i32)],
        )?;
    }
    tx.commit()?;
    Ok(())
}

// The wire allows the entire u64 range. Store the bits in PostgreSQL bigint,
// and order signed IDs by sign before comparing within each half.
fn db_id(id: u64) -> i64 {
    id as i64
}

fn load_account(client: &mut impl GenericClient, key: i64) -> Result<Option<Account>> {
    client
        .query_opt(
            "SELECT id, pass_token, created_at FROM accounts WHERE id = $1",
            &[&key],
        )?
        .map(read_account)
        .transpose()
}

fn read_account(row: postgres::Row) -> Result<Account> {
    Ok(Account {
        id: row.get::<_, i64>(0) as u64,
        pass_token: String::from_utf8(row.get(1)).context("invalid stored account token")?,
        created_at: row.get(2),
    })
}

fn upsert_account(client: &mut impl GenericClient, account: &Account) -> Result<()> {
    client.execute(
        "INSERT INTO accounts VALUES ($1, $2, $3)
         ON CONFLICT (id) DO UPDATE SET pass_token = EXCLUDED.pass_token",
        &[
            &db_id(account.id),
            &account.pass_token.as_bytes(),
            &account.created_at,
        ],
    )?;
    Ok(())
}

fn insert_turn(client: &mut impl GenericClient, key: i64, row: &TurnRecord) -> Result<()> {
    client.execute(
        "INSERT INTO turns (account_id, record) VALUES ($1, $2)",
        &[&key, &row.0],
    )?;
    Ok(())
}

fn read_turns(client: &mut impl GenericClient, key: i64, limit: i64) -> Result<Vec<TurnRecord>> {
    let mut rows = client.query(
        "SELECT record FROM turns WHERE account_id = $1 ORDER BY sequence DESC LIMIT $2",
        &[&key, &limit],
    )?;
    rows.reverse();
    Ok(rows.into_iter().map(|row| TurnRecord(row.get(0))).collect())
}

fn reset_times(client: &mut impl GenericClient) -> Result<BTreeMap<u64, u64>> {
    Ok(client
        .query("SELECT account_id, time_ms FROM development_resets", &[])?
        .into_iter()
        .map(|row| (row.get::<_, i64>(0) as u64, row.get::<_, i64>(1) as u64))
        .collect())
}

impl Backend for PostgresBackend {
    fn accounts(&self) -> Result<Vec<Account>> {
        self.run(|client| {
            client
                .query(
                    "SELECT id, pass_token, created_at FROM accounts ORDER BY (id < 0), id",
                    &[],
                )?
                .into_iter()
                .map(read_account)
                .collect()
        })
    }

    fn account(&self, id: u64) -> Result<Option<Account>> {
        self.run(move |client| load_account(client, db_id(id)))
    }

    fn next_account_id(&self) -> Result<u64> {
        self.run(|client| {
            let row = client.query_opt(
                "SELECT id FROM accounts ORDER BY (id < 0) DESC, id DESC LIMIT 1",
                &[],
            )?;
            row.map(|row| row.get::<_, i64>(0) as u64)
                .unwrap_or(0)
                .checked_add(1)
                .context("account IDs exhausted")
        })
    }

    fn save_account(&mut self, account: &Account, initial: &Farm) -> Result<()> {
        let account = account.clone();
        let initial = initial.clone();
        self.run(move |client| {
            let mut tx = client.transaction()?;
            let key = db_id(account.id);
            upsert_account(&mut tx, &account)?;
            if tx
                .query_opt("SELECT 1 FROM farms WHERE account_id = $1", &[&key])?
                .is_none()
            {
                farms::save(&mut tx, key, &initial)?;
            }
            tx.commit()?;
            Ok(())
        })
    }

    fn load_farm(&self, id: u64) -> Result<Farm> {
        self.run(move |client| farms::load(client, db_id(id)))
    }

    fn save_farm(&mut self, id: u64, farm: &Farm) -> Result<()> {
        let farm = farm.clone();
        self.run(move |client| {
            let mut tx = client.transaction()?;
            farms::save(&mut tx, db_id(id), &farm)?;
            tx.commit()?;
            Ok(())
        })
    }

    fn save_farm_and_social(&mut self, id: u64, farm: &Farm, (previous, next): super::SocialChange<'_>) -> Result<()> {
        let (farm, previous, next) = (farm.clone(), previous.clone(), next.clone());
        self.run(move |client| {
            let mut tx = client.transaction()?;
            farms::save(&mut tx, db_id(id), &farm)?;
            social::save(&mut tx, &previous, &next)?;
            tx.commit()?;
            Ok(())
        })
    }

    fn save_farm_pair_with_social(&mut self, first: (u64, &Farm), second: (u64, &Farm), state: Option<super::SocialChange<'_>>) -> Result<()> {
        let first = (first.0, first.1.clone());
        let second = (second.0, second.1.clone());
        let state = state.map(|(previous, next)| (previous.clone(), next.clone()));
        self.run(move |client| {
            let mut tx = client.transaction()?;
            farms::save(&mut tx, db_id(first.0), &first.1)?;
            farms::save(&mut tx, db_id(second.0), &second.1)?;
            if let Some((previous, next)) = state {
                social::save(&mut tx, &previous, &next)?;
            }
            tx.commit()?;
            Ok(())
        })
    }

    fn progress(&self, id: u64) -> Result<PlayerProgress> {
        self.run(move |client| {
            let stats = client
                .query(
                    "SELECT statistic, quantity FROM player_statistics WHERE account_id = $1
                 AND statistic IN (1900000, 1900001, 1900002, 1900003, 1900131)",
                    &[&db_id(id)],
                )?
                .into_iter()
                .map(|row| (row.get::<_, i32>(0) as u32, row.get::<_, i32>(1) as u32))
                .collect();
            Ok(PlayerProgress::from_stats(&stats))
        })
    }

    fn player_identity(&self, id: u64) -> Result<(Option<String>, u32)> {
        self.run(move |client| {
            let row = client.query_one(
                "SELECT farms.name, COALESCE(level.quantity, 1)
                 FROM farms LEFT JOIN player_statistics AS level
                 ON farms.account_id = level.account_id AND level.statistic = $2
                 WHERE farms.account_id = $1",
                &[&db_id(id), &(crate::game::progression::EXP_LEVEL as i32)],
            )?;
            let name = row
                .get::<_, Option<Vec<u8>>>(0)
                .map(String::from_utf8)
                .transpose()
                .context("saved farm name is invalid UTF-8")?;
            Ok((name, row.get::<_, i32>(1) as u32))
        })
    }

    fn inventory_quantity(&self, id: u64, item: u32) -> Result<u32> {
        self.run(move |client| quantity(client, db_id(id), Counter::Inventory(item)))
    }

    fn adjust_counters(&mut self, id: u64, changes: &[(Counter, i64)]) -> Result<Vec<u32>> {
        let changes = changes.to_vec();
        self.run(move |client| {
            let mut tx = client.transaction()?;
            let key = db_id(id);
            let totals = adjust(&mut tx, key, &changes)?;
            tx.commit()?;
            Ok(totals)
        })
    }

    fn rename_farm(&mut self, id: u64, name: String) -> Result<()> {
        self.run(move |client| {
            client.execute(
                "UPDATE farms SET name = $2 WHERE account_id = $1 AND name IS DISTINCT FROM $2",
                &[&db_id(id), &name.as_bytes()],
            )?;
            Ok(())
        })
    }

    fn move_object(&mut self, id: u64, position: usize, x: i32, y: i32) -> Result<()> {
        let position = i32::try_from(position).context("farm object does not exist")?;
        self.run(move |client| {
            let mut tx = client.transaction()?;
            let key = db_id(id);
            let object = tx
                .query_opt(
                    "SELECT x, y FROM farm_objects WHERE account_id = $1 AND position = $2",
                    &[&key, &position],
                )?
                .context("farm object does not exist")?;
            ensure!(
                object.get::<_, Option<i32>>(0).is_some()
                    && object.get::<_, Option<i32>>(1).is_some(),
                "farm object has no position"
            );
            tx.execute(
                "UPDATE farm_objects SET x = $3, y = $4 WHERE account_id = $1 AND position = $2",
                &[&key, &position, &x, &y],
            )?;
            tx.commit()?;
            Ok(())
        })
    }

    fn load_neighborhoods(&self) -> Result<Neighborhoods> {
        self.run(social::load)
    }

    fn save_neighborhoods(
        &mut self,
        previous: &Neighborhoods,
        state: &Neighborhoods,
    ) -> Result<()> {
        state.validate()?;
        let (previous, state) = (previous.clone(), state.clone());
        self.run(move |client| {
            let mut tx = client.transaction()?;
            social::save(&mut tx, &previous, &state)?;
            tx.commit()?;
            Ok(())
        })
    }

    fn save_neighborhood_creation(
        &mut self,
        previous: &Neighborhoods,
        state: &Neighborhoods,
        id: u64,
        changes: &[(Counter, i64)],
    ) -> Result<()> {
        state.validate()?;
        let (previous, state, changes) = (previous.clone(), state.clone(), changes.to_vec());
        self.run(move |client| {
            let mut tx = client.transaction()?;
            adjust(&mut tx, db_id(id), &changes)?;
            social::save(&mut tx, &previous, &state)?;
            tx.commit()?;
            Ok(())
        })
    }

    fn reset_home(&mut self, id: u64, initial: &Farm, now_ms: u64) -> Result<bool> {
        let farm = initial.clone();
        self.run(move |client| {
            let mut tx = client.transaction()?;
            let key = db_id(id);
            let resets = reset_times(&mut tx)?;
            if resets
                .get(&id)
                .is_some_and(|&last| now_ms.saturating_sub(last) < 30_000)
            {
                return Ok(false);
            }
            for (id, time) in resets {
                if now_ms.saturating_sub(time) >= 30_000 {
                    tx.execute(
                        "DELETE FROM development_resets WHERE account_id = $1",
                        &[&db_id(id)],
                    )?;
                }
            }
            farms::save(&mut tx, key, &farm)?;
            tx.execute("DELETE FROM turns WHERE account_id = $1", &[&key])?;
            tx.execute(
                "INSERT INTO development_resets VALUES ($1, $2)
                 ON CONFLICT (account_id) DO UPDATE SET time_ms = EXCLUDED.time_ms",
                &[&key, &db_id(now_ms)],
            )?;
            tx.commit()?;
            Ok(true)
        })
    }

    fn commit_turn(&mut self, id: u64, farm: Option<&Farm>, row: &TurnRecord, state: Option<super::SocialChange<'_>>) -> Result<()> {
        let farm = farm.cloned();
        let row = row.clone();
        let state = state.map(|(previous, next)| (previous.clone(), next.clone()));
        self.run(move |client| {
            let mut tx = client.transaction()?;
            let key = db_id(id);
            if let Some(farm) = farm {
                farms::save(&mut tx, key, &farm)?;
            }
            insert_turn(&mut tx, key, &row)?;
            if let Some((previous, next)) = state {
                social::save(&mut tx, &previous, &next)?;
            }
            tx.commit()?;
            Ok(())
        })
    }

    fn turns(&self, id: u64) -> Result<Vec<TurnRecord>> {
        self.run(move |client| read_turns(client, db_id(id), 100))
    }
}

fn adjust(
    client: &mut impl GenericClient,
    key: i64,
    changes: &[(Counter, i64)],
) -> Result<Vec<u32>> {
    let mut totals = Vec::with_capacity(changes.len());
    for &(counter, delta) in changes {
        let updated = adjusted_quantity(quantity(client, key, counter)?, delta)?;
        match counter {
            Counter::Balance(balance) => {
                client.execute(
                    "INSERT INTO player_statistics VALUES ($1, $2, $3)
                     ON CONFLICT (account_id, statistic) DO UPDATE SET quantity = EXCLUDED.quantity",
                    &[&key, &(balance.id() as i32), &(updated as i32)],
                )?;
            }
            Counter::Inventory(item) => {
                client.execute(
                    "INSERT INTO inventory VALUES ($1, 0, $2, $3)
                     ON CONFLICT (account_id, holder, item) DO UPDATE SET quantity = EXCLUDED.quantity",
                    &[&key, &(item as i32), &(updated as i32)],
                )?;
            }
        }
        totals.push(updated);
    }
    Ok(totals)
}

fn quantity(client: &mut impl GenericClient, key: i64, counter: Counter) -> Result<u32> {
    let row = match counter {
        Counter::Balance(balance) => client.query_opt(
            "SELECT quantity FROM player_statistics WHERE account_id = $1 AND statistic = $2",
            &[&key, &(balance.id() as i32)],
        )?,
        Counter::Inventory(item) => client.query_opt(
            "SELECT quantity FROM inventory WHERE account_id = $1 AND holder = 0 AND item = $2",
            &[&key, &(item as i32)],
        )?,
    };
    Ok(row.map(|row| row.get::<_, i32>(0) as u32).unwrap_or(0))
}

fn json<T: serde::Serialize>(value: T) -> Result<Value> {
    Ok(serde_json::to_value(value)?)
}
