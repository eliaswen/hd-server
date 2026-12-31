//! Stopped-server farm management for the embedding mobile app.
use anyhow::{Result, ensure};
use serde::Serialize;

use super::{Options, startup::{check_resources, initial_home, parse_resources}};
use crate::{data, storage::Store};

/// Persisted game name and balances, without credentials or app profile labels.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FarmSummary {
    pub id: u64,
    pub name: Option<String>,
    pub level: u32,
    pub coins: u32,
    pub diamonds: u32,
    pub created_at: String,
}

impl Options {
    fn open_mobile_farms(&self) -> Result<Store> {
        ensure!(self.hd_mobile, "farm management requires hd_mobile");
        self.mobile_farm_id()?;
        let storage = self.storage_config()?;
        check_resources(&self.resources_dir)?;
        data::resource_data::configure(self.resources_dir.clone())?;
        parse_resources(&self.resources_dir)?;
        let home = initial_home(self, self.progress()?)?;
        storage.open(home)
    }

    /// List saved farms. The server and all other users of this store must be stopped.
    pub fn mobile_farms(&self) -> Result<Vec<FarmSummary>> {
        self.open_mobile_farms()?.mobile_summaries()
    }

    /// Create a playable starter farm. The server must be stopped.
    pub fn mobile_create_farm(&self) -> Result<FarmSummary> {
        self.open_mobile_farms()?.mobile_create()
    }

    /// Copy a farm to a fresh identity. The server must be stopped.
    /// Social membership and turn history are not copied; pending outgoing gifts are dropped.
    pub fn mobile_duplicate_farm(&self, source: u64) -> Result<FarmSummary> {
        self.open_mobile_farms()?.mobile_duplicate(source)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BackendKind;

    #[test]
    fn mobile_options_manage_playable_farms_on_both_backends() {
        for backend in [BackendKind::File, BackendKind::Sqlite] {
            let dir = std::env::temp_dir().join(format!("mobile-farms-{}-{backend:?}", std::process::id()));
            let mut options = Options::in_dir(&dir);
            options.resources_dir = std::path::PathBuf::from("resources");
            options.storage_backend = Some(backend);
            assert!(options.mobile_farms().is_err());
            options.hd_mobile = true;
            assert!(options.mobile_farms().unwrap().is_empty());
            let farm = options.mobile_create_farm().unwrap();
            let copy = options.mobile_duplicate_farm(farm.id).unwrap();
            assert_ne!(farm.id, copy.id);
            assert_eq!(options.mobile_farms().unwrap().len(), 2);
            options.hd_mobile_farm = Some(copy.id);
            let store = options.open_mobile_farms().unwrap();
            store.set_hd_mobile(true);
            store.set_hd_mobile_farm(options.mobile_farm_id().unwrap()).unwrap();
            assert_eq!(store.login(&[0; 12]).unwrap().id, copy.id);
            assert!(store.home(copy.id).unwrap().command_replay);
            drop(store);
            options.hd_mobile_farm = Some(0);
            assert!(options.mobile_farms().is_err());
            options.hd_mobile_farm = Some(i64::MAX as u64 + 1);
            assert!(options.mobile_farms().is_err());
            options.hd_mobile = false;
            assert!(options.mobile_farm_id().is_err());
            std::fs::remove_dir_all(dir).unwrap();
        }
    }
}
