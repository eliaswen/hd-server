//! JSON account index, home snapshots, and append-only turn logs.
use super::{
    Account, Backend, PlayerProgress,
    json_save::DiskFarm,
    model::{Counter, Farm, TurnRecord},
};
use crate::game::{home::HomeData, neighborhood::Neighborhoods};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    collections::{BTreeMap, VecDeque},
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

#[derive(Default, Serialize, Deserialize)]
struct Index {
    #[serde(default)]
    version: Option<u32>,
    accounts: Vec<Account>,
}

#[derive(Serialize, Deserialize)]
struct NeighborhoodCreation {
    state: Neighborhoods,
    id: u64,
    home: HomeData,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Pending {
    CreateAccount {
        account: Account,
        farm: Box<DiskFarm>,
    },
    Reset {
        id: u64,
        farm: Box<DiskFarm>,
        resets: BTreeMap<u64, u64>,
    },
    Turn {
        id: u64,
        farm: Box<DiskFarm>,
        offset: u64,
        row: TurnRecord,
        #[serde(default)]
        social: Option<Box<Neighborhoods>>,
    },
    FarmPair {
        first: (u64, Box<DiskFarm>),
        second: (u64, Box<DiskFarm>),
        #[serde(default)]
        social: Option<Box<Neighborhoods>>,
    },
    CreateNeighborhood {
        id: u64,
        farm: Box<DiskFarm>,
        state: Neighborhoods,
    },
}

pub(super) struct FileBackend {
    // OS advisory lock is released even if the process exits unexpectedly.
    _lock: fs::File,
    path: PathBuf,
    root: PathBuf,
    accounts: RefCell<BTreeMap<u64, Account>>,
}

static TEMP_ID: AtomicU64 = AtomicU64::new(0);

fn atomic_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let temp = parent.join(format!(
        ".hd-write-{}-{}-{}.tmp",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos(),
        TEMP_ID.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| -> Result<()> {
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&temp)?;
        file.write_all(&serde_json::to_vec_pretty(value)?)?;
        file.sync_all()?;
        fs::rename(&temp, path)?;
        fs::File::open(parent)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result.with_context(|| format!("atomically writing {}", path.display()))
}

impl FileBackend {
    pub fn open(path: PathBuf) -> Result<Self> {
        let root = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .to_path_buf();
        fs::create_dir_all(&root)?;
        use std::os::unix::fs::OpenOptionsExt;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .mode(0o600)
            .open(root.join(".hd-server.lock"))?;
        lock.try_lock()
            .context("account data directory is already in use by another server")?;
        let index: Index = match fs::read(&path) {
            Ok(b) => serde_json::from_slice(&b).context("invalid accounts JSON")?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Index::default(),
            Err(e) => return Err(e.into()),
        };
        ensure!(
            index.version.is_none_or(|version| version == 1),
            "unsupported accounts save version"
        );
        let mut accounts = BTreeMap::new();
        for a in index.accounts {
            ensure!(
                a.id > 0 && !a.pass_token.is_empty(),
                "invalid stored account"
            );
            ensure!(accounts.insert(a.id, a).is_none(), "duplicate account id");
        }
        let backend = Self {
            _lock: lock,
            path,
            root,
            accounts: RefCell::new(accounts),
        };
        backend.recover_legacy_neighborhood_creation()?;
        backend.recover()?;
        Ok(backend)
    }
    fn neighborhood_path(&self) -> PathBuf {
        self.root.join("neighborhoods.json")
    }
    fn creation_path(&self) -> PathBuf {
        self.root.join(".hd-neighborhood-creation.json")
    }

    fn pending_path(&self) -> PathBuf {
        self.root.join(".hd-save-transaction.json")
    }

    fn remove_intent(&self, path: &Path) -> Result<()> {
        fs::remove_file(path)?;
        fs::File::open(&self.root)?.sync_all()?;
        Ok(())
    }

    fn recover_legacy_neighborhood_creation(&self) -> Result<()> {
        let path = self.creation_path();
        let pending: NeighborhoodCreation = match read_optional(&path)? {
            Some(pending) => pending,
            None => return Ok(()),
        };
        pending.state.validate()?;
        pending.home.validate()?;
        let farm = Farm::from_home(pending.home)?;
        self.write_farm(pending.id, &DiskFarm::from_farm(&farm))?;
        atomic_json(&self.neighborhood_path(), &pending.state)?;
        self.remove_intent(&path)
    }

    fn write_index(&self, account: Account) -> Result<()> {
        let mut next = self.accounts.borrow().clone();
        next.insert(account.id, account);
        atomic_json(
            &self.path,
            &Index {
                version: Some(1),
                accounts: next.values().cloned().collect(),
            },
        )?;
        self.accounts.replace(next);
        Ok(())
    }

    fn write_farm(&self, id: u64, farm: &DiskFarm) -> Result<()> {
        atomic_json(&self.home_path(id), farm)
    }

    // The intent is published first, then each write is safe to repeat.
    // Log offsets make turn recovery idempotent even after a partial append.
    fn recover(&self) -> Result<()> {
        let path = self.pending_path();
        let Some(pending) = read_optional(&path)? else {
            return Ok(());
        };
        match pending {
            Pending::CreateAccount { account, farm } => {
                self.write_farm(account.id, &farm)?;
                self.write_index(account)?;
            }
            Pending::Reset { id, farm, resets } => {
                self.write_farm(id, &farm)?;
                match fs::remove_file(self.turns_path(id)) {
                    Ok(()) => fs::File::open(self.root.join(id.to_string()))?.sync_all()?,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error.into()),
                }
                atomic_json(&self.reset_path(), &resets)?;
            }
            Pending::Turn {
                id,
                farm,
                offset,
                row,
                social,
            } => {
                self.write_farm(id, &farm)?;
                self.write_turn(id, offset, &row)?;
                if let Some(social) = social {
                    atomic_json(&self.neighborhood_path(), &social)?;
                }
            }
            Pending::FarmPair { first, second, social } => {
                self.write_farm(first.0, &first.1)?;
                self.write_farm(second.0, &second.1)?;
                if let Some(social) = social {
                    atomic_json(&self.neighborhood_path(), &social)?;
                }
            }
            Pending::CreateNeighborhood { id, farm, state } => {
                self.write_farm(id, &farm)?;
                atomic_json(&self.neighborhood_path(), &state)?;
            }
        }
        self.remove_intent(&path)
    }

    fn transaction(&mut self, pending: Pending) -> Result<()> {
        self.recover()?;
        atomic_json(&self.pending_path(), &pending)?;
        self.recover()
    }

    fn reset_path(&self) -> PathBuf {
        self.root.join(".hd-development-resets.json")
    }

    pub(super) fn reset_times(&self) -> Result<BTreeMap<u64, u64>> {
        Ok(read_optional(&self.reset_path())?.unwrap_or_default())
    }

    fn turn_offset(&self, id: u64) -> Result<u64> {
        match fs::metadata(self.turns_path(id)) {
            Ok(metadata) => Ok(metadata.len()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(0),
            Err(error) => Err(error.into()),
        }
    }

    fn write_turn(&self, id: u64, offset: u64, row: &TurnRecord) -> Result<()> {
        use std::os::unix::fs::OpenOptionsExt;
        let path = self.turns_path(id);
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .mode(0o600)
            .open(&path)?;
        ensure!(
            file.metadata()?.len() >= offset,
            "turn log was truncated during a save transaction"
        );
        file.set_len(offset)?;
        if offset != 0 {
            file.seek(SeekFrom::Start(offset - 1))?;
            let mut last = [0];
            file.read_exact(&mut last)?;
            if last[0] != b'\n' {
                file.write_all(b"\n")?;
            }
        }
        serde_json::to_writer(&mut file, row)?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        fs::File::open(path.parent().unwrap())?.sync_all()?;
        Ok(())
    }

    pub(super) fn read_turns(&self, id: u64, limit: Option<usize>) -> Result<Vec<TurnRecord>> {
        let file = match fs::File::open(self.turns_path(id)) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };
        let mut rows = VecDeque::new();
        // Interrupted legacy appends may leave a malformed row. The old
        // reader skipped these and kept later valid records.
        for line in BufReader::new(file).split(b'\n') {
            if let Ok(row) = serde_json::from_slice::<TurnRecord>(&line?) {
                if limit == Some(rows.len()) {
                    rows.pop_front();
                }
                rows.push_back(row);
            }
        }
        Ok(rows.into())
    }

    pub(super) fn check_orphan_farms(
        &self,
        accounts: &std::collections::BTreeSet<u64>,
    ) -> Result<()> {
        for entry in fs::read_dir(&self.root)? {
            let entry = entry?;
            if let Some(id) = entry
                .file_name()
                .to_str()
                .and_then(|name| name.parse::<u64>().ok())
                && !accounts.contains(&id)
                && entry.path().join("home.json").try_exists()?
            {
                anyhow::bail!(
                    "orphaned farm {id}; restore its account index entry before migration"
                );
            }
        }
        Ok(())
    }

    pub(super) fn import(&mut self, data: &super::migration::Archive) -> Result<()> {
        use std::os::unix::fs::OpenOptionsExt;
        for entry in &data.accounts {
            let id = entry.account.id;
            self.write_farm(id, &DiskFarm::from_farm(&entry.farm))?;
            let path = self.turns_path(id);
            if !entry.turns.is_empty() {
                let mut file = OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .mode(0o600)
                    .open(&path)?;
                for turn in &entry.turns {
                    serde_json::to_writer(&mut file, turn)?;
                    file.write_all(b"\n")?;
                }
                file.sync_all()?;
                fs::File::open(path.parent().unwrap())?.sync_all()?;
            }
        }
        atomic_json(
            &self.path,
            &Index {
                version: Some(1),
                accounts: data
                    .accounts
                    .iter()
                    .map(|entry| entry.account.clone())
                    .collect(),
            },
        )?;
        atomic_json(&self.neighborhood_path(), &data.neighborhoods)?;
        atomic_json(&self.reset_path(), &data.resets)?;
        Ok(())
    }

    fn home_path(&self, id: u64) -> PathBuf {
        self.root.join(id.to_string()).join("home.json")
    }
    fn turns_path(&self, id: u64) -> PathBuf {
        self.root.join(id.to_string()).join("turns.jsonl")
    }
}

fn read_optional<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    match fs::read(path) {
        Ok(bytes) => {
            Ok(Some(serde_json::from_slice(&bytes).with_context(|| {
                format!("invalid JSON in {}", path.display())
            })?))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

impl Backend for FileBackend {
    fn accounts(&self) -> Result<Vec<Account>> {
        self.recover()?;
        Ok(self.accounts.borrow().values().cloned().collect())
    }

    fn account(&self, id: u64) -> Result<Option<Account>> {
        self.recover()?;
        Ok(self.accounts.borrow().get(&id).cloned())
    }

    fn next_account_id(&self) -> Result<u64> {
        self.recover()?;
        let mut next = self
            .accounts
            .borrow()
            .keys()
            .next_back()
            .copied()
            .unwrap_or(0)
            .checked_add(1)
            .context("account IDs exhausted")?;
        while self.root.join(next.to_string()).try_exists()? {
            next = next.checked_add(1).context("account IDs exhausted")?;
        }
        Ok(next)
    }

    fn save_account(&mut self, account: &Account, initial: &Farm) -> Result<()> {
        self.recover()?;
        if self.accounts.borrow().contains_key(&account.id) {
            return self.write_index(account.clone());
        }
        let path = self.home_path(account.id);
        if path.try_exists()? {
            HomeData::load(&path)?;
            return self.write_index(account.clone());
        }
        self.transaction(Pending::CreateAccount {
            account: account.clone(),
            farm: Box::new(DiskFarm::from_farm(initial)),
        })
    }

    fn load_farm(&self, id: u64) -> Result<Farm> {
        self.recover()?;
        Farm::from_home(HomeData::load(&self.home_path(id))?)
    }

    fn save_farm(&mut self, id: u64, farm: &Farm) -> Result<()> {
        self.recover()?;
        self.write_farm(id, &DiskFarm::from_farm(farm))
    }

    fn save_farm_and_social(&mut self, id: u64, farm: &Farm, (_, next): super::SocialChange<'_>) -> Result<()> {
        self.transaction(Pending::CreateNeighborhood {
            id,
            farm: Box::new(DiskFarm::from_farm(farm)),
            state: next.clone(),
        })
    }

    fn save_farm_pair_with_social(&mut self, first: (u64, &Farm), second: (u64, &Farm), state: Option<super::SocialChange<'_>>) -> Result<()> {
        self.transaction(Pending::FarmPair {
            first: (first.0, Box::new(DiskFarm::from_farm(first.1))),
            second: (second.0, Box::new(DiskFarm::from_farm(second.1))),
            social: state.map(|(_, next)| Box::new(next.clone())),
        })
    }

    fn progress(&self, id: u64) -> Result<PlayerProgress> {
        Ok(self.load_farm(id)?.player.progress())
    }

    fn player_identity(&self, id: u64) -> Result<(Option<String>, u32)> {
        let player = self.load_farm(id)?.player;
        let level = player.progress().level;
        Ok((player.name, level))
    }

    fn inventory_quantity(&self, id: u64, item: u32) -> Result<u32> {
        Ok(self
            .load_farm(id)?
            .player
            .inventory
            .get(&item)
            .copied()
            .unwrap_or_default())
    }

    fn adjust_counters(&mut self, id: u64, changes: &[(Counter, i64)]) -> Result<Vec<u32>> {
        let mut farm = self.load_farm(id)?;
        let totals = farm.player.adjust(changes)?;
        self.save_farm(id, &farm)?;
        Ok(totals)
    }

    fn rename_farm(&mut self, id: u64, name: String) -> Result<()> {
        let mut farm = self.load_farm(id)?;
        if farm.player.name.as_ref() != Some(&name) {
            farm.player.name = Some(name);
            self.save_farm(id, &farm)?;
        }
        Ok(())
    }

    fn move_object(&mut self, id: u64, position: usize, x: i32, y: i32) -> Result<()> {
        let mut farm = self.load_farm(id)?;
        let object = farm
            .map
            .objects
            .as_mut()
            .and_then(|objects| objects.get_mut(position))
            .context("farm object does not exist")?;
        ensure!(
            object.x.is_some() && object.y.is_some(),
            "farm object has no position"
        );
        object.x = Some(x);
        object.y = Some(y);
        self.save_farm(id, &farm)
    }

    fn load_neighborhoods(&self) -> Result<Neighborhoods> {
        self.recover()?;
        let state: Neighborhoods = read_optional(&self.neighborhood_path())?.unwrap_or_default();
        state.validate()?;
        Ok(state)
    }

    fn save_neighborhoods(
        &mut self,
        _previous: &Neighborhoods,
        state: &Neighborhoods,
    ) -> Result<()> {
        self.recover()?;
        state.validate()?;
        atomic_json(&self.neighborhood_path(), state)
    }

    fn save_neighborhood_creation(
        &mut self,
        _previous: &Neighborhoods,
        state: &Neighborhoods,
        id: u64,
        changes: &[(Counter, i64)],
    ) -> Result<()> {
        state.validate()?;
        let mut farm = self.load_farm(id)?;
        farm.player.adjust(changes)?;
        self.transaction(Pending::CreateNeighborhood {
            id,
            state: state.clone(),
            farm: Box::new(DiskFarm::from_farm(&farm)),
        })
    }

    fn reset_home(&mut self, id: u64, initial: &Farm, now_ms: u64) -> Result<bool> {
        self.recover()?;
        let mut done = self.reset_times()?;
        if done
            .get(&id)
            .is_some_and(|&last| now_ms.saturating_sub(last) < 30_000)
        {
            return Ok(false);
        }
        done.retain(|_, time| now_ms.saturating_sub(*time) < 30_000);
        done.insert(id, now_ms);
        self.transaction(Pending::Reset {
            id,
            farm: Box::new(DiskFarm::from_farm(initial)),
            resets: done,
        })?;
        Ok(true)
    }

    fn commit_turn(&mut self, id: u64, farm: Option<&Farm>, row: &TurnRecord, state: Option<super::SocialChange<'_>>) -> Result<()> {
        self.recover()?;
        let offset = self.turn_offset(id)?;
        if let Some(farm) = farm {
            self.transaction(Pending::Turn {
                id,
                farm: Box::new(DiskFarm::from_farm(farm)),
                offset,
                row: row.clone(),
                social: state.map(|(_, next)| Box::new(next.clone())),
            })
        } else {
            ensure!(state.is_none(), "a social turn requires a farm snapshot");
            self.write_turn(id, offset, row)
        }
    }

    fn turns(&self, id: u64) -> Result<Vec<TurnRecord>> {
        self.recover()?;
        self.read_turns(id, Some(100))
    }
}

#[cfg(test)]
mod neighborhood_recovery_tests {
    use super::*;
    use crate::game::neighborhood::{LEADER, Member, Neighborhood, Settings};
    use crate::protocol::stream::Writer;

    #[test]
    fn interrupted_turn_and_reset_recover_across_multiple_reopens() {
        let (store, dir) = crate::storage::test_store("turn-recovery");
        let account = store.login(&[0; 12]).unwrap();
        let id = account.id;
        let mut farm = Farm::from_home(store.home(id).unwrap()).unwrap();
        drop(store);

        let backend = FileBackend::open(dir.join("accounts.json")).unwrap();
        let first = TurnRecord(serde_json::json!({"turn": 1}));
        let second = TurnRecord(serde_json::json!({"turn": 2}));
        backend.write_turn(id, 0, &first).unwrap();
        let offset = backend.turn_offset(id).unwrap();
        farm.player.stats.insert(1900000, 7);
        let disk = DiskFarm::from_farm(&farm);
        atomic_json(
            &backend.pending_path(),
            &Pending::Turn {
                id,
                farm: Box::new(disk),
                offset,
                row: second.clone(),
                social: None,
            },
        )
        .unwrap();
        // Simulate exit after both writes but before clearing the intent.
        backend.write_farm(id, &DiskFarm::from_farm(&farm)).unwrap();
        backend.write_turn(id, offset, &second).unwrap();
        drop(backend);

        let backend = FileBackend::open(dir.join("accounts.json")).unwrap();
        assert_eq!(backend.turns(id).unwrap(), vec![first, second]);
        assert_eq!(backend.progress(id).unwrap().coins, 7);
        assert!(!backend.pending_path().exists());
        let initial = Farm::from_home(HomeData::default()).unwrap();
        atomic_json(
            &backend.pending_path(),
            &Pending::Reset {
                id,
                farm: Box::new(DiskFarm::from_farm(&initial)),
                resets: BTreeMap::from([(id, 12_345)]),
            },
        )
        .unwrap();
        drop(backend);

        let mut backend = FileBackend::open(dir.join("accounts.json")).unwrap();
        assert_eq!(backend.account(id).unwrap(), Some(account));
        assert_eq!(backend.load_farm(id).unwrap(), initial);
        assert!(backend.turns(id).unwrap().is_empty());
        assert!(!backend.reset_home(id, &initial, 12_346).unwrap());
        assert!(!backend.pending_path().exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn interrupted_neighborhood_creation_recovers_cash_and_membership_once() {
        let (store, dir) = crate::storage::test_store("neighborhood-recovery");
        store.set_account_recovery(true);
        let mut login = Writer::new();
        login.long(1).string("token");
        store.login(&login.into_bytes()).unwrap();
        let mut home = store.home(1).unwrap();
        home.avatar_stats.extend([(1900000, 1000), (1900002, 10)]);
        store.replace_home(1, home.clone()).unwrap();
        drop(store);

        let group = Neighborhood {
            id: 1,
            settings: Settings {
                name: "Recovery Club".into(),
                motto: String::new(),
                description: String::new(),
                badge: [0; 3],
                kind: 0,
                min_level: 10,
                flag: false,
                language: "EN".into(),
                tags: 0x208,
            },
            members: BTreeMap::from([(
                1,
                Member {
                    name: "Farmer".into(),
                    role: LEADER,
                    level: 10,
                    joined_at: 0,
                },
            )]),
            stream: vec![],
            requests: BTreeMap::new(),
        };
        let state = Neighborhoods {
            next_id: 1,
            groups: BTreeMap::from([(1, group)]),
            ..Default::default()
        };
        home.avatar_stats.insert(1900000, 500);
        // Simulate interruption after the durable intent and home debit
        // were written, before the neighborhood snapshot.
        atomic_json(
            &dir.join(".hd-neighborhood-creation.json"),
            &NeighborhoodCreation {
                state,
                id: 1,
                home: home.clone(),
            },
        )
        .unwrap();
        atomic_json(&dir.join("1/home.json"), &home).unwrap();
        for _ in 0..2 {
            let store =
                super::super::open_file(dir.join("accounts.json"), HomeData::default()).unwrap();
            assert_eq!(store.home(1).unwrap().avatar_stats[&1900000], 500);
            assert_eq!(store.neighborhood_avatar(1).unwrap().unwrap().id, 1);
            assert!(!dir.join(".hd-neighborhood-creation.json").exists());
            drop(store);
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
