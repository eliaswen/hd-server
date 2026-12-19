# Content updates

The server can replace the client's game files (data CSVs, localization,
graphics) without repacking the APK. It uses the client's built-in content
update: the login is refused with StatusNotice (20103) kind 7, which carries a
new file manifest. The client downloads the changed files over HTTP, saves
them, and reconnects by itself.

**Live-tested on 2026-12-18** (Samsung S928B, arm64 client): a modified
`localization/texts.csv` was downloaded, the client reconnected with the new
manifest hash, and the edited text appeared in game. The mechanism details
below come from static analysis of the x86 `libg.so` (ELF virtual addresses)
unless marked live-tested. Research reports: `hayday-research/analysis/r57-*.md`.

## Summary

| Step | Who | What |
| --- | --- | --- |
| 1 | Client | `GET /env_settings`; `assetUrlList` gives the content base URL |
| 2 | Client | ClientHello (10100) carries the master hash of its current manifest |
| 3 | Server | Answers Login (10101) with 20103 kind 7 **instead of LoginOk**; the fingerprint field holds the new manifest |
| 4 | Client | Compares manifests, downloads each changed file from `<base>/<master>/<file>` |
| 5 | Client | Saves the files and the new `fingerprint.json`, then reconnects (live: about 0.5 s later) |
| 6 | Server | The new ClientHello reports the new master hash: answer with LoginOk as usual |

## The manifest

Same format as `assets/fingerprint.json` in the APK:

```json
{"files":[{"file":"data/game_config.csv","sha":"<sha1 of the file>"}, ...],
 "sha":"<master hash>","version":"1.43.150"}
```

- `sha` per file: SHA-1 (lowercase hex) of the exact bytes served.
- Master `sha`: SHA-1 of all the per-file `sha` strings concatenated in file
  order, no separators. This is the shipped recipe, and it is the value the
  client sends in ClientHello. The diff only compares master strings, so the
  recipe is not enforced, but following it keeps ClientHello meaningful.
- `version`: compared numerically with the local one (`major<<42 | minor<<21 | patch`).
  A lower value only logs "Updated fingerprint has lower content version"; the update still runs.
- Optional `defer: true` on an entry skips it here (deferred download path).
- Nothing in the manifest is signed.

Send the **whole** manifest with only the changed entries edited. A one-entry
manifest would also trigger the download, but it is saved as the client's
complete manifest, and that has not been tested.

## How the client applies it

1. Handler `0x550839`, kind 7 arm `0x553304`: takes the fingerprint string and
   calls `0x20ca06(appflow, json)`. `appflow` is `world+0x150` (arm64:
   `world+0x2d8`).
2. `0x20ca06` parses the JSON (`0x529070`), checks the version (`0x1fed20`), and,
   if `assetUrlList` is non-empty, builds the download list (`0x4a7ae0`).
3. `0x4a7ae0`: equal master hashes produce an empty list. Otherwise every
   server entry whose name is new or whose `sha` differs from the local manifest
   is queued, unless the update directory already holds a file with that SHA-1.
   Files missing from the server manifest are not deleted.
4. `0x5fcdcc` builds each URL: the selected `assetUrlList` entry with one
   trailing `/` removed, then `/<master>/<file>`. No query string is added.
   Requests go through the Java `NativeHTTPClientManager`; plain HTTP works
   (live-tested). If one base URL fails, the next `assetUrlList` entry is tried.
5. State machine `0x53d078` downloads, then repoints resources to the update
   directory and writes `fingerprint.json` (`0x203a2a`). That save is guarded by
   `ContentDownloadEnabled` (TRUE in the shipped `game_config.csv`).
6. The client reconnects on its own and logs in with the new master hash
   (live-tested). Updated files take priority over the APK copies from then on.

### Timing constraint

Kind 7 must be the **Login reply**. The class is the client's
`LoginFailedMessage`. Sent after PostLoginReady, the app-flow object is gone and the client crashes
(live-tested twice: null read at arm64 `libg.so+0x408824`, the start of `0x20ca06`'s arm64 twin).

## Server side

Configure the managed update system in `config.toml`:

```toml
[updates]
assets_dir = "client-assets"
disable_visitors = true

[updates.files]
"localization/texts.csv" = "custom/texts.csv"
```

Generate the original build 1598 APK assets with
`hd-dumper --apk hayday.apk --out resources --client-assets`. This writes
`client-assets/fingerprint.json` and the original packaged asset files.
Paths are relative to the server's working directory. Every key in
`updates.files` is a path in that original fingerprint; the value is a
local replacement file. The server reads the replacements at startup,
recomputes their SHA-1 hashes and the master hash, and sends the complete
manifest only to clients whose ClientHello reports a different master.
Custom file mappings change client assets. Server replay still uses its
separately generated runtime data tables, with explicit server-side
behavior for the visitor toggle described below.

The existing HTTP listener advertises `http://<game_host>:<http_listen port>/content/`
in `assetUrlList` and serves `/content/<master>/<file>`. This replaces the
configured asset URL while updates are enabled. Make sure that address is
reachable from the device. Relative paths in requests must be present in
the manifest. Original files are checked against the manifest before being
served, so missing original assets can prevent a client from restoring them.

The visitor option modifies `data/people_spawners.csv`, setting both
`UnlockLevel` and `ForcedUnlockLevel` to 9999 (above the maximum game level).
It applies to a custom replacement of that CSV if one is configured.
Generated visitors are suppressed in server replay as well, including
offline catch-up; scripted tutorial visitors remain available.
The client-side CSV change was live-tested on December 19, 2026.

Restart the server after changing the settings or replacement files. The
explicit research option `--after-login` takes precedence over managed
update negotiation. To undo
an override, remove its mapping (or set `disable_visitors = false`) and keep
the `[updates]` section configured. Clients with the previous master will
download the original file from the asset directory. Removing the whole
section disables managed updates, so clients retain their installed files
until they receive another manifest. Newly introduced file paths are not
supported because the client does not delete files absent from a manifest.

The same options are available to callers of the Rust library through
`Options::updates` and `ContentUpdateOptions`.

Kind 7 body: BE32 `7`, string manifest JSON, null string (BE32 `-1`), BE32 `0`,
bool `false`, null string, VInt `0`, VInt `0`. The string reader allows up to
900000 bytes; the shipped manifest is about 55 KB.

### Manual test

`hayday-research/analysis/r57-kit/` (generator `scratch/r57/lead_kit.py`)
changes `TID_NATIVE_DIALOG_BANNED_TITLE` in `localization/texts.csv` to
"R57 UPDATE OK" (new master `f3931b49939ba821fa342e9bd94454d411898fe0`).

```sh
# content server
cd hayday-research/analysis/r57-kit/content && python3 -m http.server 8090 --bind 0.0.0.0
# one login with the update, then stop the server
hd-server --config config.toml --asset-url http://<host>:8090/ \
  --after-login 20103@hayday-research/analysis/r57-kit/r57-20103-kind7.bin
# normal server; the kind 9 dialog title shows the new text
python3 tools/test_status_notices.py 9 -- --asset-url http://<host>:8090/
```

To undo this manual experiment, use the managed update system with the original
asset directory and no overrides, or remove the update directory and saved
`fingerprint.json` on the device.

## Open questions

- Whether changed `data/*.csv` logic tables load the same way as localization.
  Localization and the visitor spawner table have been tested.
- Whether files removed from the manifest are cleaned up
  (`ResourceManager::removeUpdatedFiles`, `0x12c3d0`).
- Behaviour after an APK update with an older built-in manifest.
- Kind 11 ("Resource update done", `0x4baf8c`) and the deferred-download path
  (`0x176b14`) have not been exercised.
