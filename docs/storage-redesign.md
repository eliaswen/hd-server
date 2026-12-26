# Saved games

The file, SQLite, and PostgreSQL backends use the same saved-game model and storage
operations. Select a backend explicitly in TOML or with `--storage-backend`
when starting the server or migrating saves. The server owns the configured
save location while it runs.
Session and admin code use the same account, progress, inventory, map, replay,
and neighborhood operations for either backend. Resource definitions and
gameplay rules determine valid actions. The game layer turns a complete saved
farm back into the client snapshot.

## JSON files

Set `storage_backend = "file"` or pass `--storage-backend file` to use JSON
saves. The account index defaults to `data/accounts.json`. Set
`accounts_file` or `--accounts-file` to change its location.
Keep each account index in a separate save directory.

| Path relative to the index directory | Contents |
| --- | --- |
| `accounts.json` | Format version, account IDs, tokens, creation times |
| `<account-id>/home.json` | Versioned farm with separate progress, balances, inventory, map and replay sections |
| `<account-id>/turns.jsonl` | Diagnostic turn history in arrival order |
| `neighborhoods.json` | Groups, members, requests, messages, inboxes, reports and join cooldowns |
| `.hd-development-resets.json` | Last development reset timestamps |
| `.hd-save-transaction.json` | Temporary intent for a compound write |
| `.hd-server.lock` | Exclusive save-directory lock |

Stop the server before editing files. Retain the existing map and replay
sections when changing balances or inventory. For example, an editable part
of a version 1 farm can look like this:

```json
{
  "version": 1,
  "farm_name": "North Field",
  "progress": {
    "level": 1,
    "within_level_xp": 0
  },
  "balances": {
    "coins": 350,
    "diamonds": 30
  },
  "inventory": {
    "fields/Wheat": 12
  },
  "map": {
    "width_tiles": 85,
    "height_tiles": 71,
    "object_version": 2,
    "objects": []
  }
}
```

- Progress, balances, and quantities use whole units. Absent or null level
  means level 1. Absent or null XP and balances mean zero. XP is within the
  current level and must be below its next-level threshold.
- Legacy saves may contain `roadside_coins`. The loader merges it into `coins`.
  `progress.other_statistics` contains other counters such as `barn_rank`
  and `silo_rank`.
- Inventory keys use `table/Name` as supplied by the installed resource tables.
  Use the spelling from a generated save. An entry such as `id:400001` is an
  explicit numeric resource ID. Old or ambiguous identifiers are written with
  that fallback. Use one key per item. `helper_inventories` contains two
  independent inventories in game order.
- Map object order matters for instance identities and replay. Each object can
  have a named `kind`, an `x` and a `y` in tile coordinates, and a
  `properties` object for type-specific state. Null placeholders in properties
  and `object_list_position` preserve the field order of imported snapshots.
- Replay timestamps ending in `_ms` are Unix milliseconds. Tutorial and
  predefined-order completion are zero-based row lists. Map-specific timers
  keep their native units and original values.
- `farm_settings`, `seasonal_state`, object properties, and
  `replay.extensions` carry game fields whose shape varies by object or
  feature. Keep these records with the farm during backups and migration.

Startup validates every saved farm and reports the affected file for malformed
or unsupported saves. The [admin API](usage.md#admin-api) can export and import
the same document while the server is running. Existing legacy starter-home
imports still work.

Back up the whole save directory with the server stopped. Include the
neighborhood and reset files, turn logs, and any pending transaction intent.
The next startup replays a recorded intent before serving reads. Account
initialization, neighborhood creation with its cash debit, development resets,
and a replayed turn with its new farm state are compound writes.

## SQLite

SQLite stores saves in one local database. No separate database server is
required. Set the backend and optionally override the default database path.

```toml
storage_backend = "sqlite"
sqlite_file = "data/accounts.sqlite3"
```

The equivalent flags are `--storage-backend sqlite --sqlite-file PATH`. The
server creates the file and applies versioned schema migrations at startup.
It holds an exclusive database lock while running. Keep the database on a
local filesystem and use the admin API to inspect or edit farms while the
server owns it.

SQLite stores accounts, player statistics, inventory, objects, roadside
stands, neighborhoods and turn history in database rows. Type-specific
extensions retain ordered JSON where the game needs that data. Balance and
inventory adjustments, renames, and object moves update their own rows.
Account creation, resets, neighborhood creation and turn replay use
transactions.

To back up, stop the server cleanly, then copy the database file or use the
`sqlite3` shell's `.backup` command. Restore the backup to a separate file
and point `sqlite_file` at the restored database. Back up the configuration
and resource tables separately.

## PostgreSQL

Create a database owned by the role the server will use. The role needs to be
able to create and maintain the `hd_storage` schema. Set
`storage_backend = "postgres"` and supply the connection string via
`HD_POSTGRES_URL` or an owner-readable `postgres_connection_file` in TOML.
The file takes precedence when both are set.

```toml
storage_backend = "postgres"
postgres_connection_file = "/etc/hd-server/postgres-connection"
```

The connection file contains a PostgreSQL URI or a space-separated connection
string. TCP connections use TLS with the system trust store and verify the
server name. Use an explicit `sslmode=disable` for local tests that run a
database without TLS. A local Unix socket uses the host's socket protections.

At startup the server migrates the schema in one transaction. One server can
own a given save database at a time. Account, farm object, statistic,
inventory, roadside stand and neighborhood membership rows have typed
columns and keys. Map extensions retain ordered JSON properties for snapshot
reconstruction. Core operations such as reading progress, adjusting coins or
inventory, moving an object, and updating a farm name address only the
relevant rows. A replayed turn persists the farm changes and its turn record
in the same transaction. PostgreSQL keeps diagnostic history in the `turns`
table.

Back up the database with `pg_dump -Fc` and restore with `pg_restore` into a
new database before pointing the server at it. Back up the server config and
the resource tables separately.

## Migrate existing saves

The file backend can open legacy JSON saves in place. It runs the legacy
compatibility conversions when reading and writes version 1 on the next save.
For a verified offline conversion, stop the old server, back up its save
directory, and use matching game resources with one of these commands.

```sh
hd-server --resources-dir resources --migrate-saves-from data/accounts.json \
  --storage-backend file --accounts-file converted/accounts.json
```

The file destination directory must be new. For SQLite, specify a new or
empty save database.

```sh
hd-server --resources-dir resources --migrate-saves-from data/accounts.json \
  --storage-backend sqlite --sqlite-file converted/accounts.sqlite3
```

For PostgreSQL, supply the connection file or environment variable and point
the command at a fresh database.

```sh
hd-server --resources-dir resources --migrate-saves-from data/accounts.json \
  --storage-backend postgres --postgres-connection-file /etc/hd-server/postgres-connection
```

Migration preserves the account IDs, tokens and timestamps, player and map
state, neighborhood history, reset cooldowns, and all readable turns in order.
Incomplete or malformed lines left by a legacy turn-log write are skipped
using the legacy reader's behavior. Pending source transactions are recovered
before the copy. If the source contains an orphaned home, restore its account
index entry before migrating.

The command reads back the destination and checks complete farm state, encoded
client snapshots, and migrated metadata before reporting success. SQLite and
PostgreSQL imports roll back on failure. File imports are staged in a sibling directory
before publication. Keep the original backup until the migrated server has
been exercised with a client.

## Verify storage changes

Run the normal resource-backed suite with `cargo test --locked`. It includes
SQLite migration, startup and restart, targeted updates, and transaction
rollback tests. The PostgreSQL test uses the same legacy save and exercises
the same storage operations against a running database.
Set `HD_TEST_POSTGRES_URL` to a dedicated empty test database and run:

```sh
cargo test --locked postgres_migration_granular_updates_rollback_and_restart -- --ignored
```
