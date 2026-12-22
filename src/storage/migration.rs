//! Offline migration. The destination is published only after state and client
//! snapshots have been read back and checked.
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};

use super::{
    Account, Backend, StorageConfig,
    file::FileBackend,
    json_save::DiskFarm,
    model::{Farm, TurnRecord},
    postgres::PostgresBackend,
    sqlite::SqliteBackend,
};
use crate::{game::neighborhood::Neighborhoods, protocol::Message};

#[derive(PartialEq, Eq)]
pub(super) struct ArchiveAccount {
    pub account: Account,
    pub farm: Farm,
    pub turns: Vec<TurnRecord>,
}

#[derive(PartialEq, Eq)]
pub(super) struct Archive {
    pub accounts: Vec<ArchiveAccount>,
    pub neighborhoods: Neighborhoods,
    pub resets: BTreeMap<u64, u64>,
}

fn archive(source: &FileBackend) -> Result<Archive> {
    let accounts = source.accounts()?;
    let ids = accounts
        .iter()
        .map(|account| account.id)
        .collect::<BTreeSet<_>>();
    source.check_orphan_farms(&ids)?;
    Ok(Archive {
        accounts: accounts
            .into_iter()
            .map(|account| {
                let id = account.id;
                let farm = source
                    .load_farm(id)
                    .with_context(|| format!("reading farm for account {id}"))?;
                Ok(ArchiveAccount {
                    account,
                    farm,
                    turns: source.read_turns(id, None)?,
                })
            })
            .collect::<Result<_>>()?,
        neighborhoods: source.load_neighborhoods()?,
        resets: source.reset_times()?,
    })
}

pub(super) fn from_file(path: PathBuf, destination: StorageConfig) -> Result<usize> {
    ensure!(
        path.is_file(),
        "source account index does not exist: {}",
        path.display()
    );
    let source = FileBackend::open(path)?;
    let data = archive(&source)?;
    let count = data.accounts.len();
    match destination {
        StorageConfig::File { accounts_file } => write_file(&accounts_file, &data)?,
        StorageConfig::Postgres { connection } => {
            PostgresBackend::open(connection)?.import(data)?
        }
        StorageConfig::Sqlite { database_file } => {
            SqliteBackend::open(&database_file)?.import(&data)?
        }
    }
    Ok(count)
}

pub(super) fn verify_farm(source: &Farm, loaded: Farm) -> Result<()> {
    ensure!(
        *source == loaded,
        "saved farm state differs after migration"
    );
    let before = source.clone().into_home()?;
    let after = loaded.into_home()?;
    after.validate()?;
    ensure!(
        before.message().to_bytes() == after.message().to_bytes(),
        "client snapshot differs after migration"
    );
    Ok(())
}

fn write_file(accounts_file: &Path, data: &Archive) -> Result<()> {
    let destination = accounts_file
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .context("file migration requires an accounts file in a new directory")?;
    let filename = accounts_file
        .file_name()
        .context("missing output accounts filename")?;
    ensure!(
        !destination.try_exists()?,
        "destination directory already exists: {}",
        destination.display()
    );
    let parent = destination
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let stage = parent.join(format!(".hd-storage-import-{}", std::process::id()));
    fs::create_dir(&stage)
        .with_context(|| format!("creating migration staging directory {}", stage.display()))?;
    let result = (|| {
        let path = stage.join(filename);
        let mut target = FileBackend::open(path.clone())?;
        target.import(data)?;
        drop(target);

        let target = FileBackend::open(path)?;
        let written = archive(&target)?;
        ensure!(&written == data, "file save verification failed");
        for (original, copy) in data.accounts.iter().zip(written.accounts) {
            verify_farm(&original.farm, copy.farm)
                .with_context(|| format!("verifying account {}", original.account.id))?;
        }
        drop(target);
        ensure!(
            !destination.try_exists()?,
            "destination directory appeared during migration"
        );
        fs::rename(&stage, destination)?;
        fs::File::open(parent)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() && stage.exists() {
        let _ = fs::remove_dir_all(&stage);
    }
    result
}

pub(super) fn editable_home(farm: &Farm) -> Result<serde_json::Value> {
    Ok(serde_json::to_value(DiskFarm::from_farm(farm))?)
}
