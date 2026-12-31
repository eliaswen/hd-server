# Usage

```sh
hd-server --config config.toml [OPTIONS]
```

## Configuration

Settings come from a TOML file (`--config`), with CLI flags taking precedence.
`config.toml.example` is annotated. Unknown TOML keys fail startup. Relative
paths are resolved from the working directory.

### Main settings

| TOML key | CLI flag | Default | Meaning |
| --- | --- | --- | --- |
| `resources_dir` | `--resources-dir` | `resources` | Runtime data tables from hd-dumper |
| `log_level` | `--log-level` | `info` | `off`, `error`, `warn`, `info`, `debug`, `trace` |
| `http_listen` | `--http-listen` | `127.0.0.1:8080` | HTTP bootstrap listener |
| `game_listen` | `--game-listen` | `127.0.0.1:9339` | Encrypted game listener |
| `game_host` | `--game-host` | | Address advertised as `serverHost` |
| `asset_url` | `--asset-url` | | External asset URL when managed updates are disabled |
| `updates` | | disabled | Optional managed client content updates (see below) |
| `after_ready_delay_ms` | `--after-ready-delay-ms` | `7000` | Delay between PostLoginReady and the farm. Shorter delays are untested |
| `idle_secs` | `--idle-secs` | `900` | Close a game connection after this long without client bytes |
| `storage_backend` | `--storage-backend` | Required | Select `file`, `sqlite`, or `postgres` |
| `accounts_file` | `--accounts-file` | `data/accounts.json` | File backend account index |
| `sqlite_file` | `--sqlite-file` | `data/accounts.sqlite3` | SQLite database file |
| `postgres_connection_file` | `--postgres-connection-file` | | PostgreSQL connection file, or set `HD_POSTGRES_URL` |
| `dev_friends` | `--dev-friends` | `false` | Development entries in the friends bar |
| `replay_commands` | `--replay-commands` | `false` | Opt existing farms into command replay |
| `recover_accounts` | `--recover-accounts` | `false` | Create accounts for unknown IDs at login |
| `extended_client_integration` | `--no-extended-client-integration` | `true` | Only accept clients patched with hd-patcher newer than 0.4.0. Turn off to also accept clients patched with older versions |
| `eject_on_checksum_mismatch` | `--eject-on-checksum-mismatch[=false]` | `true` | Tell a client whose farm or fishing area is out of sync. Clients patched to keep their login on a kick get a notice during the game (with extended client integration on); others are disconnected and told at their next login |
| `admin_enabled` | `--admin` / `--no-admin` | `false` | Admin API |
| `admin_listen` | `--admin-listen` | `127.0.0.1:8081` | Admin listener |
| `admin_token` | | Required when admin is enabled | Single bearer token for all admin routes |
| `dump_enabled` | `--no-dump` | `true` | Record every game connection (see [Captures](#captures)) |
| `dump_rotate_mb` | `--dump-rotate-mb` | `0` | Start new capture files after this many megabytes. `0` or `-1` never rotates |

### Client content updates

The optional `[updates]` section enables manifest-based client file delivery:

```toml
[updates]
assets_dir = "client-assets"
disable_visitors = true

[updates.recommended_patches]
enabled = true
disable_supercell_id = true
show_server_version_tip = true
remove_default_community_links = true
disable_social_integrations = true

[updates.files]
"localization/texts.csv" = "custom/texts.csv"
```

Supply the original APK asset directory, including its `fingerprint.json`.
Any file in the manifest can be replaced using its relative path as the key.
The visitor toggle disables generated farm visitors on the client and in
server replay. Managed updates add “Running on hd-server x.y.z!” to the
loading tip pool at every level using the running binary's version. Set
`show_server_version_tip = false` under `[updates.recommended_patches]` to
turn it off.

Set `remove_default_community_links = true` under
`[updates.recommended_patches]` to hide the stock Community buttons on the
About screen. When you supply a custom About layout, give your links their
own text IDs so the server keeps them.

Set `disable_social_integrations = true` under
`[updates.recommended_patches]` to disable the client asset flags for
external social integrations, video ads, promotions, and tracking events. It
also disables Supercell ID and hides stock About community links. Android
SDKs that start with the app can still initialize.

The recommended patches group is enabled by default. Without further
settings, it disables Supercell ID in the client and adds the version tip;
the community link and social integration patches are opt-in. Set
`enabled = false` under `[updates.recommended_patches]` to turn off the whole group,
including the opt-in patches, or set `disable_supercell_id = false` to skip
only the Supercell ID patch.

Clients download changes during login and reconnect
automatically. Restart the server to apply configuration changes. Keep
the section configured when restoring original files. See
[Content updates](technical/content-update.md) for network requirements
and rollback details.

### New-account options

These apply only when an account is created.

| Flag | Meaning |
| --- | --- |
| `--cash N`, `--diamonds N` | Starting coin and diamond balances for new accounts (each sets the total balance) |
| `--stat ID=VALUE` | Any stat by data ID, repeatable |
| `--tutorial completed\|none` | Initial tutorial state |
| `--tutorial-done ROWS` | Rows of `tutorials.csv` to mark complete (0–173) |
| `--home-json FILE` | Farm document to use instead of the starter farm |

### Session options

| Flag | Meaning |
| --- | --- |
| `--xp N`, `--level N` | Override XP and level (1–700) in the farm sent this session. Not saved. No automatic level-up |
| `--friends-file FILE` | Reply to the friend-list request with entries from a JSON file (experimental) |
| `--env-settings FILE` | Replace the bootstrap JSON, see [bootstrap](#bootstrap) |

### Research options

These change protocol behaviour and exist for experiments. The defaults are
the verified values.

| Flag | Meaning |
| --- | --- |
| `--after-login SPEC,...` | Override the response to Login (10101). The first message replaces LoginOk and uses its encrypted handshake envelope. Additional messages use the established session cipher. `none` suppresses the response |
| `--after-ready SPEC,...` | Messages sent after PostLoginReady, as `TYPE`, `TYPE:HEXBODY`, `TYPE@FILE` or a name (`own-home`, `session-ready`, ...). `none` sends nothing |
| `--after-ready-once` | Send them only on the first PostLoginReady, not on each return from a visit |
| `--reply TRIGGER=SPEC[+SPEC]` | Extra request/reply rule, sent once per connection |
| `--reply-every TRIGGER=SPEC` | Same, on every occurrence |
| `--no-default-replies` | Drop the built-in rules (19336 → 22151, 13447 → 22151 + 23549) |
| `--login-ok-tail trimmed\|legacy\|boxed` | LoginOk ending. Non-default values have caused client crashes |
| `--s2c-nonce-steps N,...` | Server-to-client nonce advance per message |
| `--scenario TEXT` | Experiment label written in every transcript line |

Run `hd-server --help` for the complete list.

`--after-login` accepts the same message specs as `--after-ready`. For example,
`--after-login 'notice:9:Login test'` sends StatusNotice (20103) as the login
response, and `--after-login 20103@notice.bin` reads its body from a file.
Custom notice text includes the hd-server version and the hd-mobile version
when supplied by the embedding app. With extended client integration enabled,
the notice also reports the patcher version from the client's login tag, when
available. Client handling of custom handshake responses is experimental.

### Maintenance, chat, and area messages

The message specs `maintenance:300` and `chat-silence` emit the maintenance
countdown (300 seconds) and neighborhood chat-silence notice. They work in
`--after-ready`, `--reply`, and `--reply-every`. For example,
`--reply 19336=maintenance:300` sends the warning on the first PhaseFourPing.

The area specs are `own-fishing@FILE`, `other-fishing@FILE`,
`own-town@FILE`, `other-town@FILE`, and `ai-town@FILE`. Supply a home JSON
file with the target area's `a`, `b`, and `c` blobs. These explicit replies are available for protocol testing.

### Own fishing area

The server reads `fishing_0.csv` from `resources_dir` on each account's first
lake visit to locate the fishing spots and fixed buildings. hd-dumper versions
after 0.3.0 write it with the other resources. Without it, the server warns at
startup and refuses the visit: the player is disconnected, and the next login
says that fishing is disabled on this server or, in hd-mobile mode, to update
the app and generate the resources again.
An account can visit after it claims the farm's fishing boat repair. The
lake and farm keep separate saved timers and share inventory, balances and XP.

The lake snapshot and replay have been exercised in server-side tests.
Fishing events and fishing-specific booster effects still need modelling.
Client checks for loading the area and reconnecting remain pending.

### Testing status notices

Run `python3 tools/test_status_notices.py` to choose a 20103 notice from an
interactive list. The tool builds and starts the server for the selected kind;
reconnect the client to receive it, then press Enter to stop the server and
choose another. These notices put the client into an error state, so each test
requires a reconnect. Stop any other server using the configured ports first.

Use `python3 tools/test_status_notices.py 9 --message 'Example'` for one
notice, or add `--flag` to try kind 9's other dialog. `--tail1` controls the
kind 17 warning value (default 60); `--tail2` selects kind 18's branch (default
-2, also try -3). `--list`, `--body-hex`, and `--help` show the available
variants and fields. The tool uses `config.toml` by default; pass `--config`
or put extra server options after `--`. The explicit `--test-status-notice`
server option used by the tool replaces the normal after-ready messages with
the supplied notice body for that run. The server appends the version footer
to any decoded custom reason text.

## Bootstrap

`GET /env_settings` returns:

```json
{
  "environment": "prod",
  "serverHost": "<game_host>",
  "assetUrlList": ["<asset_url>"],
  "status": "ok",
  "storeReady": "true"
}
```

- With managed updates enabled, `/content/<master>/<file>` serves manifest assets and the bootstrap advertises that base URL. Other paths return 404, other methods 405, malformed requests 400.
- Proxy-form requests (`GET http://host/env_settings`) are accepted.
- `--env-settings FILE` serves a JSON file instead, re-read on every request.
  Managed updates or an explicit `--asset-url` override its `assetUrlList`.
- `"environment": "maintenance"` shows the client's maintenance dialog.
- `"status": "update"` is refused with a 500, because it keeps the client from
  entering the game.

## Accounts and farms

Select a backend before starting the server. The file backend
(`storage_backend = "file"`) stores saves next to `--accounts-file`
(default `data/accounts.json`). For a local database, set
`storage_backend = "sqlite"`.
For PostgreSQL, set `storage_backend = "postgres"`. See
[Saved games](storage-redesign.md) for the editable JSON format, database setup,
migration and backups.

### Offline save migration

Stop the server and back up the source first. With the destination selected by
`--storage-backend`, file saves can be imported into SQLite as before:

```sh
hd-server --storage-backend sqlite --sqlite-file new/accounts.sqlite3 --migrate-saves-from old/accounts.json
```

To export SQLite to editable JSON, use a **new, nonexistent destination directory**:

```sh
hd-server --storage-backend file --accounts-file new-json/accounts.json --migrate-saves-from-sqlite old/accounts.sqlite3
```

Both commands require valid resources and verify the imported state. The SQLite
export holds an exclusive source lock, requires the current database schema and
never replaces an existing destination directory. Atomic directory publication
requires Linux or Android and filesystem support for `renameat2(RENAME_NOREPLACE)`;
on other platforms or unsupported filesystems it fails without replacing a target.
Empty valid saves export zero accounts. If the final directory sync fails after
publication, the command returns an error but the verified directory may exist.
Keep the original until the new storage has been checked and backed up.
From Rust, configure `Options.storage_backend = Some(BackendKind::File)` and
`Options.accounts_file`, then call `options.migrate_saves_from_sqlite(source_path)`;
it returns `Result<usize>` with the verified account count. Call it only while
the server is stopped, preferably on a blocking worker.

- New accounts get a starter farm generated from `resources/`. Legacy
  file saves are read automatically and use the new format on their next write.
- Login checks the account ID and token the client stores. A wrong token, or
  an ID the server does not know, shows an error on the client. To restore
  accounts after losing server data, set `recover_accounts = true` until
  players have reconnected. While it is on, anyone can claim an unused ID.
- New farms replay commands automatically. Older farms need
  `replay_commands = true`.
- Replay is partial. When a command's effect is not understood, the server
  logs a warning and continues. See [progress](progress.md).
- Greg's AI farm comes from `resources/home-greg.json`. Without that file,
  Greg visits are disabled.
- Greg's town comes from `resources/ai_town.json`, which hd-dumper copies from
  the client. Without it, visiting the town is refused. What you do there is
  not saved.
- Player towns require a level 34 or higher owner with the repaired railcar
  station claimed. For the first visit, copy `assets/data/train_station_0.csv`
  from your client into `resources/train_station_0.csv` if the dumper omitted it.
  The first owner entry saves a separate map under `replay_state.Town`.
  Visitors see the owner's map without changing it. What you do in your own
  town is saved: visitors, services, buildings, upgrades and the visitor train.
  The personal train's trips and sanctuary rewards are not. Returning home
  reloads the farm.

## Mobile farm profiles (library)

With the server stopped, set `Options::hd_mobile = true` and use
`mobile_farms()`, `mobile_create_farm()`, or `mobile_duplicate_farm(id)`.
These methods use the configured storage and resources and require exclusive
access to the store. Opening the store may flush pending gifts, as on normal
server startup; listing is therefore not guaranteed to be read-only. A summary
contains `id`, game `name` (possibly null),
`level`, `coins`, `diamonds` and `created_at`; credentials are never returned.
New farms use the same starter and options as server startup. Copies have new
credentials and copy the farm, but not social membership or turn history;
pending outgoing gifts are not duplicated.

Set `Options::hd_mobile_farm = Some(id)` before `Server::start` to select an
account; `None` selects account 1. IDs must be nonzero and fit a signed 64-bit
integer. An absent account is created on first login. This is library-only and
requires `hd_mobile`; ordinary CLI login is unchanged. The app should persist
profile labels, the selected ID, and archived IDs in its own settings. Archiving
only hides a profile in the app; the server does not delete any account. Stop
and await the server before managing or switching profiles, and do not open a
second server or store concurrently. The embedding app must coordinate that
exclusivity, including across processes.

## Logs

The log level is chosen by `--log-level`, then `log_level` in the TOML, then
`RUST_LOG`, then `info`.

| Level | Shows |
| --- | --- |
| `info` | Connections, logins, farm deliveries, sampled busy messages |
| `debug` | Every message and every replay decision |
| `trace` | Adds plaintext message bodies |

Session keys and login bodies are never logged. Replay warnings are never
sampled.

## Captures

Every game connection is recorded in `dumps/server/` (`--dump-dir`), unless
`--no-dump` (or `dump_enabled = false`) is set. Captures are never deleted, so
turn them off where storage is tight, such as on a phone:

| File | Contents |
| --- | --- |
| `*-c2s.bin` | Raw client-to-server bytes |
| `*-s2c.bin` | Raw server-to-client bytes |
| `*-plain.jsonl` | Decrypted transcript, one message per line, both directions |

Set `dump_rotate_mb` to split long captures. Once any of a connection's three
files reaches that size (1 MB is 1,000,000 bytes), all three continue in new
files named `*-part2-c2s.bin`, `*-part3-c2s.bin` and so on. Messages are kept
whole in the transcript, so a file can end slightly over the limit. Rotation
does not delete old files or limit the total space used.

## Turn replay benchmark

`--benchmark FILE` replays the client turns a benchmark file holds, as a
signed-in session applies them (commands, checksum, validation), and times
it instead of serving. Nothing is sent or saved. Use an optimized build
(`cargo run --profile fast --` or `--release`) and the same `--resources-dir`
as the server; logging is off unless `--log-level` or `RUST_LOG` says
otherwise, because every replay note would otherwise be formatted and logged.

```sh
hd-server --benchmark tools/benchmarks/turns.json
hd-server --benchmark tools/benchmarks/turns.json --benchmark-runs 3 --benchmark-json report.json
```

The repository holds the file as `tools/benchmarks/turns.json`, which the
examples above use. The packages and archives ship it beside the binary, as
`/usr/share/hd-server/benchmarks/turns.json` from the deb and rpm packages
and `benchmarks/turns.json` in the tarballs. CI replays it on every push to
master with the Linux x86_64 binary it built, fails when a scenario stops early, puts the
figures into the release notes next to the previous release's and attaches
the report to the release as `hd-server-<version>-benchmark.json`.

The report names the CPU, thread count, memory, OS and architecture it ran
on, then gives the wall time of every run and a breakdown of the fastest
one (replay, checksum, validation, scenario setup), throughput in turns and
commands per second, per-turn percentiles, how many turn checksums matched,
were recovered or stayed unsolved, the replay notes, totals per area (farm,
Greg's shop, fishing area, town), the slowest scenarios, and the commands by
type. `--benchmark-json FILE` also writes the report, with every scenario, as
JSON for tracking changes over time. `--benchmark-runs N` repeats the
benchmark and reports the fastest run. A scenario that stops early — a
replay that failed, not a slow one — makes the run exit with status 1.

`--write-benchmark FILE` collects scenarios from the plaintext transcripts in
`--dump-dir`: every own-home delivery (26017) starts a farm scenario with the
turns that follow until the client enters another area, and every Greg visit
(28383), fishing area (22852) or town entry (26650) starts a scenario of its
own. Each scenario holds the hex bodies of the home message, the area entry
and the turns, so the file needs nothing else. Farm and neighborhood names
become `test` in those message bodies, and capture names and dates are left
out. Account IDs stay, because the client hashes its own into each turn
checksum. Turns sent while visiting
other players are only logged by the server and are left out.

With `--benchmark-secs SECONDS` (default 12) the collection first replays
every scenario once to time it, then keeps as many whole scenarios as fit in
that time: the cheapest scenario for every command type and the three cheapest
of every area first, then the scenarios with the most turns per second.
Regenerate after optimizing the server to fill the budget with more turns;
`--benchmark-secs 0` keeps everything. Generate with the build you benchmark
with, since the fit is measured.

```sh
hd-server --write-benchmark tools/benchmarks/turns.json
```

The scenarios replay against the home the client saw, so commands usually
succeed and checksums match as they did live. State only the account store
keeps (object timers, gifts, request-board receipts) starts empty, and the
scenarios of the oldest captures replay with today's command support rather
than that of their day.

## Admin API

The admin listener is disabled by default and binds to `127.0.0.1:8081` when
enabled. Generate a token with `openssl rand -hex 32` and set `admin_token` at
the top level of the TOML file. Enable the listener with `--admin` or
`admin_enabled = true`. Restrict access to the config file and restart after
changing the token.

Send `Authorization: Bearer <token>` with each request. The token grants access
to every admin route. Keep the listener on loopback and use a TLS reverse proxy
for remote access. The listener serves plain HTTP, and binding it directly to
a non-loopback IP requires `--admin-insecure`.

```sh
curl -H "Authorization: Bearer ${ADMIN_TOKEN}" http://127.0.0.1:8081/accounts
```

| Request | Response |
| --- | --- |
| `GET /accounts` | Account IDs and creation times, without tokens |
| `GET /accounts/<id>/turns` | The last 100 turns, oldest first |
| `GET /accounts/<id>/progress` | Level, within-level XP and balances |
| `GET /accounts/<id>/home` | Export the farm as an editable version 1 JSON document |
| `PUT /accounts/<id>/home` | Replace the farm with a version 1 document or legacy `{"a":{},"b":{},"c":{}}` input |

Errors are JSON `{"error": "..."}`. Missing or invalid credentials yield
`401 Unauthorized` with a `WWW-Authenticate: Bearer` header.

The [proposed admin API](admin-api-proposal.md) describes the versioned
management interface for the future web UI.

## Development friends

With `dev_friends = true`, the friends bar gets extra entries. Visiting one
triggers an action on your own account and reloads the farm:

- reset the account to a new starter farm,
- add coins and diamonds,
- skip the tutorial.

For local testing only.
