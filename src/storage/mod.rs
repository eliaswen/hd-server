//! Saved-game persistence. Callers use Store regardless of the configured backend.

mod accounts;
mod file;
mod json_save;
mod migration;
mod model;
pub(crate) mod market;
pub(crate) mod help;
mod neighborhoods;
mod player_social;
pub(crate) mod request_board;
mod gifts;
mod derby;
mod postgres;
mod sqlite;
#[cfg(test)]
mod verification;
pub(crate) use json_save::{decode_home, load_home};
pub(crate) use neighborhoods::Subscription;

pub use accounts::{Account, BadCredentials, Store};
pub use model::{Balance, PlayerProgress};

use crate::game::{home::HomeData, neighborhood::Neighborhoods};
use anyhow::Result;
use model::{Counter, Farm, TurnRecord};
use serde::Deserialize;
use std::path::PathBuf;

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
#[value(rename_all = "snake_case")]
pub enum BackendKind {
    File,
    Postgres,
    Sqlite,
}

pub enum StorageConfig {
    File { accounts_file: PathBuf },
    Postgres { connection: String },
    Sqlite { database_file: PathBuf },
}

impl StorageConfig {
    pub fn open(self, initial: HomeData) -> Result<Store> {
        match self {
            Self::File { accounts_file } => open_file(accounts_file, initial),
            Self::Postgres { connection } => {
                Store::new(postgres::PostgresBackend::open(connection)?, initial)
            }
            Self::Sqlite { database_file } => {
                Store::new(sqlite::SqliteBackend::open(&database_file)?, initial)
            }
        }
    }

    pub(crate) fn migrate_from_file(self, source: PathBuf) -> Result<usize> {
        migration::from_file(source, self)
    }

    pub(crate) fn migrate_from_sqlite(self, source: PathBuf) -> Result<usize> {
        migration::from_sqlite(source, self)
    }
}

/// Persistence operations used by Store. A backend exclusively owns its save
/// location for its lifetime. Store holds one lock across compound reads and
/// changes; each compound write below is durable as a unit.
trait Backend: Send {
    /// Return account metadata in ascending ID order.
    fn accounts(&self) -> Result<Vec<Account>>;
    fn account(&self, id: u64) -> Result<Option<Account>>;
    fn next_account_id(&self) -> Result<u64>;

    fn save_account(&mut self, account: &Account, initial: &Farm) -> Result<()>;
    fn load_farm(&self, id: u64) -> Result<Farm>;
    fn save_farm(&mut self, id: u64, farm: &Farm) -> Result<()>;
    fn save_farm_and_social(&mut self, id: u64, farm: &Farm, state: SocialChange<'_>) -> Result<()>;
    fn save_farm_pair(&mut self, first: (u64, &Farm), second: (u64, &Farm)) -> Result<()> {
        self.save_farm_pair_with_social(first, second, None)
    }
    fn save_farm_pair_with_social(&mut self, first: (u64, &Farm), second: (u64, &Farm), social: Option<SocialChange<'_>>) -> Result<()>;
    fn progress(&self, id: u64) -> Result<PlayerProgress>;
    fn player_identity(&self, id: u64) -> Result<(Option<String>, u32)>;
    fn inventory_quantity(&self, id: u64, item: u32) -> Result<u32>;
    fn adjust_counters(&mut self, id: u64, changes: &[(Counter, i64)]) -> Result<Vec<u32>>;
    fn rename_farm(&mut self, id: u64, name: String) -> Result<()>;
    fn move_object(&mut self, id: u64, position: usize, x: i32, y: i32) -> Result<()>;

    fn load_neighborhoods(&self) -> Result<Neighborhoods>;
    fn save_neighborhoods(&mut self, previous: &Neighborhoods, state: &Neighborhoods)
    -> Result<()>;
    fn save_neighborhood_creation(
        &mut self,
        previous: &Neighborhoods,
        state: &Neighborhoods,
        id: u64,
        changes: &[(Counter, i64)],
    ) -> Result<()>;

    /// Restore the initial farm and clear turn history without replacing credentials.
    /// Persist the cooldown and return false when a recent reset makes this a retry.
    fn reset_home(&mut self, id: u64, initial: &Farm, now_ms: u64) -> Result<bool>;

    fn commit_turn(&mut self, id: u64, farm: Option<&Farm>, row: &TurnRecord, social: Option<SocialChange<'_>>) -> Result<()>;
    /// Return up to 100 most recent turns in chronological log order.
    fn turns(&self, id: u64) -> Result<Vec<TurnRecord>>;
}

type SocialChange<'a> = (&'a Neighborhoods, &'a Neighborhoods);

impl dyn Backend + '_ {
    fn load_home(&self, id: u64) -> Result<HomeData> {
        let home = self.load_farm(id)?.into_home()?;
        home.validate()?;
        Ok(home)
    }

    fn save_home(&mut self, id: u64, home: &HomeData) -> Result<()> {
        self.save_farm(id, &Farm::from_home(home.clone())?)
    }
}

pub fn open_file(path: PathBuf, initial: HomeData) -> Result<Store> {
    Store::new(file::FileBackend::open(path)?, initial)
}

#[cfg(test)]
pub(crate) fn test_store(tag: &str) -> (std::sync::Arc<Store>, PathBuf) {
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "hd-store-{tag}-{}-{}",
        std::process::id(),
        NEXT_ID.fetch_add(1, Ordering::Relaxed)
    ));
    let store = open_file(dir.join("accounts.json"), HomeData::default()).unwrap();
    (std::sync::Arc::new(store), dir)
}
