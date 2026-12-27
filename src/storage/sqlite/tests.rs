use std::{fs, os::unix::fs::PermissionsExt};

use serde_json::json;

use super::*;
use crate::storage::{
    Balance, StorageConfig, Store,
    verification::{PLAYER, initial, source, verify_backend},
};

#[test]
fn legacy_coin_counter_is_migrated_once() {
    let (root, _, _) = source();
    let database_file = root.join("accounts.sqlite3");
    let storage = StorageConfig::Sqlite { database_file: database_file.clone() };
    storage.migrate_from_file(root.join("accounts.json")).unwrap();
    let backend = SqliteBackend::open(&database_file).unwrap();
    // Reproduce a v1 save with 25 coins in the old roadside balance.
    backend.db.execute(
        "UPDATE counters SET quantity = 750 WHERE account_id = ?1 AND holder = -1 AND kind = 1900000",
        [db_id(PLAYER)],
    ).unwrap();
    backend.db.execute(
        "INSERT INTO counters VALUES (?1, -1, 1900131, 25)",
        [db_id(PLAYER)],
    ).unwrap();
    backend.db.execute_batch("DROP TABLE player_social").unwrap();
    backend.db.pragma_update(None, "user_version", 1).unwrap();
    drop(backend);
    for _ in 0..2 {
        let backend = SqliteBackend::open(&database_file).unwrap();
        let stats = backend.load_farm(PLAYER).unwrap().player.stats;
        assert_eq!(stats[&1900000], 775);
        assert!(!stats.contains_key(&1900131));
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn sqlite_migration_granular_updates_rollback_and_restart() {
    let (root, home, social) = source();
    let database_file = root.join("sqlite").join("accounts.sqlite3");
    let storage = || StorageConfig::Sqlite {
        database_file: database_file.clone(),
    };
    let empty = SqliteBackend::open(&database_file).unwrap();
    empty
        .db
        .execute_batch(
            "CREATE TRIGGER reject_import BEFORE INSERT ON turns
         BEGIN SELECT RAISE(ABORT, 'injected import failure'); END;",
        )
        .unwrap();
    drop(empty);
    assert!(
        storage()
            .migrate_from_file(root.join("accounts.json"))
            .is_err()
    );
    let empty = SqliteBackend::open(&database_file).unwrap();
    assert!(empty.accounts().unwrap().is_empty());
    assert_eq!(
        empty.load_neighborhoods().unwrap(),
        Neighborhoods::default()
    );
    empty
        .db
        .execute_batch("DROP TRIGGER reject_import")
        .unwrap();
    drop(empty);

    assert_eq!(
        storage()
            .migrate_from_file(root.join("accounts.json"))
            .unwrap(),
        1
    );
    assert_eq!(
        fs::metadata(&database_file).unwrap().permissions().mode() & 0o777,
        0o600
    );

    let store = storage().open(initial()).unwrap();
    // A second connection cannot open the backend, even after a read-only
    // startup on a database whose schema is already current.
    let locked = storage().open(initial()).err().unwrap();
    assert!(format!("{locked:#}").contains("database is locked"));
    verify_backend(&store, &home, &social);
    let persisted = store.home(PLAYER).unwrap();
    drop(store);

    let rejected = storage()
        .migrate_from_file(root.join("accounts.json"))
        .unwrap_err();
    assert!(format!("{rejected:#}").contains("destination already contains saved state"));
    let mut backend = SqliteBackend::open(&database_file).unwrap();
    let farm = backend.load_farm(PLAYER).unwrap();
    assert_eq!(farm.clone().into_home().unwrap(), persisted);
    backend
        .db
        .execute_batch(
            "CREATE TRIGGER reject_test_turn BEFORE INSERT ON turns
         BEGIN SELECT RAISE(ABORT, 'injected turn failure'); END;",
        )
        .unwrap();
    let mut changed = farm.clone();
    changed.player.name = Some("Should roll back".into());
    let record = TurnRecord(json!({"turn": 103}));
    assert!(
        backend
            .commit_turn(PLAYER, Some(&changed), &record, None)
            .is_err()
    );
    assert_eq!(backend.load_farm(PLAYER).unwrap(), farm);
    assert_eq!(
        backend.turns(PLAYER).unwrap().last().unwrap().0["turn"],
        102
    );

    backend
        .db
        .execute_batch(
            "DROP TRIGGER reject_test_turn;
         CREATE TRIGGER reject_test_neighborhood BEFORE INSERT ON neighborhoods
         BEGIN SELECT RAISE(ABORT, 'injected neighborhood failure'); END;
         CREATE TRIGGER reject_object_insert BEFORE INSERT ON farm_objects
         BEGIN SELECT RAISE(ABORT, 'unexpected object insert'); END;
         CREATE TRIGGER reject_object_update BEFORE UPDATE ON farm_objects
         BEGIN SELECT RAISE(ABORT, 'unexpected object update'); END;
         CREATE TRIGGER reject_object_delete BEFORE DELETE ON farm_objects
         BEGIN SELECT RAISE(ABORT, 'unexpected object delete'); END;",
        )
        .unwrap();
    let mut proposed = social.clone();
    proposed.groups.get_mut(&1).unwrap().settings.name = "Changed neighborhood".into();
    let debit = [(Counter::Balance(Balance::Coins), -500)];
    assert!(
        backend
            .save_neighborhood_creation(&social, &proposed, PLAYER, &debit)
            .is_err()
    );
    assert_eq!(backend.load_neighborhoods().unwrap(), social);
    assert_eq!(backend.progress(PLAYER).unwrap().coins, 755);
    backend
        .db
        .execute_batch("DROP TRIGGER reject_test_neighborhood")
        .unwrap();
    backend
        .save_neighborhood_creation(&social, &proposed, PLAYER, &debit)
        .unwrap();
    backend
        .adjust_counters(PLAYER, &[(Counter::Inventory(400001), 4)])
        .unwrap();
    assert_eq!(backend.progress(PLAYER).unwrap().coins, 255);
    assert_eq!(backend.inventory_quantity(PLAYER, 400001).unwrap(), 26);
    assert_eq!(backend.load_neighborhoods().unwrap(), proposed);

    backend.db.execute_batch(
        "DROP TRIGGER reject_object_insert; DROP TRIGGER reject_object_update; DROP TRIGGER reject_object_delete",
    ).unwrap();
    let mut changed = backend.load_farm(PLAYER).unwrap();
    changed.player.name = Some("Committed replay".into());
    backend
        .commit_turn(PLAYER, Some(&changed), &record, None)
        .unwrap();
    assert_eq!(backend.load_farm(PLAYER).unwrap(), changed);
    assert_eq!(backend.turns(PLAYER).unwrap().last().unwrap(), &record);
    let reset = Farm::from_home(initial()).unwrap();
    assert!(backend.reset_home(PLAYER, &reset, 90_000).unwrap());
    drop(backend);

    let store = Store::new(SqliteBackend::open(&database_file).unwrap(), initial()).unwrap();
    assert_eq!(store.home(PLAYER).unwrap(), initial());
    assert_eq!(store.turns(PLAYER).unwrap(), json!([]));
    assert_eq!(
        store.lock().unwrap().load_neighborhoods().unwrap(),
        proposed
    );
    let new_account = store.login(&[0; 12]).unwrap();
    assert_eq!(new_account.id, PLAYER + 1);
    assert_eq!(store.home(new_account.id).unwrap(), initial());
    drop(store);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn refuses_other_applications_and_newer_schemas() {
    let (store, root) = crate::storage::test_store("sqlite-schema");
    drop(store);
    let path = root.join("foreign.sqlite3");
    let db = Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TABLE unrelated (marker TEXT); INSERT INTO unrelated VALUES ('unchanged');",
    )
    .unwrap();
    drop(db);
    let error = SqliteBackend::open(&path).err().unwrap();
    assert!(format!("{error:#}").contains("belongs to another application"));
    let db = Connection::open(&path).unwrap();
    let marker: String = db
        .query_row("SELECT marker FROM unrelated", [], |row| row.get(0))
        .unwrap();
    assert_eq!(marker, "unchanged");
    drop(db);

    let path = root.join("future.sqlite3");
    let backend = SqliteBackend::open(&path).unwrap();
    backend.db.pragma_update(None, "user_version", 100).unwrap();
    drop(backend);
    let error = SqliteBackend::open(&path).err().unwrap();
    assert!(format!("{error:#}").contains("schema is newer"));
    fs::remove_dir_all(root).unwrap();
}
