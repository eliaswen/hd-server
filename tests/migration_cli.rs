use std::{fs, path::PathBuf, process::Command};
use hd_server::{BackendKind, Options};

#[test]
fn cli_and_library_migrate_empty_save_both_ways() {
    let root = std::env::temp_dir().join(format!("hd-migration-cli-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let source = root.join("source/accounts.json");
    fs::create_dir(source.parent().unwrap()).unwrap();
    fs::write(&source, b"{\"accounts\":[]}").unwrap();
    let db = root.join("sqlite/accounts.sqlite3");
    let mut options = Options::default();
    options.resources_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources");
    options.storage_backend = Some(BackendKind::Sqlite);
    options.sqlite_file = db.clone();
    assert_eq!(options.migrate_saves(source).unwrap(), 0);
    let destination = root.join("export/accounts.json");
    let result = Command::new(env!("CARGO_BIN_EXE_hd-server"))
        .args(["--storage-backend", "file", "--resources-dir"])
        .arg(&options.resources_dir).arg("--accounts-file").arg(&destination)
        .arg("--migrate-saves-from-sqlite").arg(&db).output().unwrap();
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    assert!(String::from_utf8_lossy(&result.stdout).contains("Migrated and verified 0 accounts"));
    assert!(destination.is_file());
    options.storage_backend = Some(BackendKind::File);
    options.accounts_file = root.join("library/accounts.json");
    assert_eq!(options.migrate_saves_from_sqlite(db).unwrap(), 0);
    assert!(options.accounts_file.is_file());
    fs::remove_dir_all(root).unwrap();
}
