use std::fs;

use serde_json::json;

use super::*;
use crate::{
    protocol::Message,
    storage::{
        StorageConfig, Store,
        verification::{PLAYER, initial, source, verify_backend},
    },
};

#[test]
#[ignore = "requires HD_TEST_POSTGRES_URL pointing to an empty dedicated database"]
fn postgres_migration_granular_updates_rollback_and_restart() {
    let connection = std::env::var("HD_TEST_POSTGRES_URL").expect("set HD_TEST_POSTGRES_URL");
    let (root, home, social) = source();
    let target = StorageConfig::Postgres {
        connection: connection.clone(),
    };
    assert_eq!(
        target
            .migrate_from_file(root.join("accounts.json"))
            .unwrap(),
        1
    );
    let store = target_for(&connection).open(initial()).unwrap();
    assert!(target_for(&connection).open(initial()).is_err());
    verify_backend(&store, &home, &social);
    let persisted = store.home(PLAYER).unwrap();
    drop(store);

    let mut backend = PostgresBackend::open(connection.clone()).unwrap();
    let farm = backend.load_farm(PLAYER).unwrap();
    assert_eq!(
        farm.clone().into_home().unwrap().message().to_bytes(),
        persisted.message().to_bytes()
    );
    backend
        .run(|client| {
            client.batch_execute(
                "CREATE FUNCTION reject_test_write() RETURNS trigger LANGUAGE plpgsql
             AS $$ BEGIN RAISE EXCEPTION 'injected test failure'; END; $$;
             CREATE TRIGGER reject_test_turn BEFORE INSERT ON turns
             FOR EACH ROW EXECUTE FUNCTION reject_test_write();",
            )?;
            Ok(())
        })
        .unwrap();
    let mut changed = farm.clone();
    changed.player.name = Some("Should roll back".into());
    let record = TurnRecord(json!({"turn":103}));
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
        .run(|client| {
            client.batch_execute(
                "DROP TRIGGER reject_test_turn ON turns;
             CREATE TRIGGER reject_test_neighborhood BEFORE INSERT ON neighborhoods
             FOR EACH ROW EXECUTE FUNCTION reject_test_write();
             CREATE TRIGGER reject_test_map BEFORE INSERT OR UPDATE OR DELETE ON farm_objects
             FOR EACH ROW EXECUTE FUNCTION reject_test_write();",
            )?;
            Ok(())
        })
        .unwrap();
    let mut proposed = social.clone();
    proposed.groups.get_mut(&1).unwrap().settings.name = "Changed neighborhood".into();
    let debit = [(Counter::Balance(crate::storage::Balance::Coins), -500)];
    assert!(
        backend
            .save_neighborhood_creation(&social, &proposed, PLAYER, &debit)
            .is_err()
    );
    assert_eq!(backend.load_neighborhoods().unwrap(), social);
    assert_eq!(backend.progress(PLAYER).unwrap().coins, 755);
    backend
        .run(|client| {
            client.batch_execute("DROP TRIGGER reject_test_neighborhood ON neighborhoods")?;
            Ok(())
        })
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
    backend
        .run(|client| {
            client.batch_execute(
                "DROP TRIGGER reject_test_map ON farm_objects; DROP FUNCTION reject_test_write()",
            )?;
            Ok(())
        })
        .unwrap();
    backend
        .commit_turn(PLAYER, Some(&changed), &record, None)
        .unwrap();
    assert_eq!(backend.load_farm(PLAYER).unwrap(), changed);
    assert_eq!(backend.turns(PLAYER).unwrap().last().unwrap(), &record);
    let reset = Farm::from_home(initial()).unwrap();
    assert!(backend.reset_home(PLAYER, &reset, 90_000).unwrap());
    drop(backend);

    let store = Store::new(PostgresBackend::open(connection).unwrap(), initial()).unwrap();
    assert_eq!(store.home(PLAYER).unwrap(), initial());
    assert_eq!(store.turns(PLAYER).unwrap(), json!([]));
    assert_eq!(
        store.lock().unwrap().load_neighborhoods().unwrap(),
        proposed
    );
    let new_account = store.login(&[0; 12]).unwrap();
    assert_eq!(new_account.id, PLAYER + 1);
    assert_eq!(store.home(new_account.id).unwrap(), initial());
    fs::remove_dir_all(root).unwrap();
}

fn target_for(connection: &str) -> StorageConfig {
    StorageConfig::Postgres {
        connection: connection.into(),
    }
}
