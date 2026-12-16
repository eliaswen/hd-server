# Progress

The status of each part of the server for Hay Day 1.43.150 (build 1598).

**Legend:** ✅ works · 🟡 partial · ❌ not implemented

## Connection and login

| Feature | Status | Notes |
| --- | :---: | --- |
| HTTP bootstrap (`GET /env_settings`) | ✅ | Static or file-backed JSON, proxy-form requests accepted |
| Maintenance / update status in bootstrap | ✅ | Set through `--env-settings` |
| ClientHello / ServerHello | ✅ | Client version is checked; the asset fingerprint is logged |
| Encrypted login (X25519 + secretbox) | ✅ | Server key generated on first start |
| LoginOk | ✅ | Default "trimmed" ending; other endings are research options |
| Session encryption in both directions | ✅ | |
| Decrypt-failure reports from the client (10099) | 🟡 | Logged as an error, no action taken (no info on whether action should be taken) |
| Idle connection timeout | ✅ | `idle_secs`, default 900 s |
| Status notices (20103) | 🟡 | Builder exists; never sent automatically |
| Maintenance warning (20415), chat silence (22220) | 🟡 | `maintenance:SECONDS` and `chat-silence` message specs; never sent automatically |
| x86 client | ✅ | |
| arm64-v8a client | ✅ | |
| armeabi-v7a client | ❌ | No support planned for now, I don't have the hardware to test it + APK patching requires considerable work. |

## Accounts and farm

| Feature | Status | Notes |
| --- | :---: | --- |
| Account creation and reconnect | ✅ | Any presented ID and token are adopted (no authentication) |
| Persistent per-account farm | ✅ | `data/<id>/home.json`, atomic writes |
| Starter farm for new accounts | ✅ | Generated from `resources/` |
| Own farm loading (26017) | ✅ | Sent after PostLoginReady, default 7 s delay, can be safely be reduced (tested down to 100ms) |
| Turn capture (11292) | ✅ | Every turn kept in `turns.jsonl` |
| Turn acknowledgement (14102) | ❌ | Not needed by the client so far |
| Command replay into the saved farm | 🟡 | About 80 of 304 command types, see below |
| XP and levels | 🟡 | XP from replayed actions; `--xp`/`--level` session overrides |
| Tutorial state | 🟡 | Can be marked done or partial for new accounts |
| Coins and diamonds | 🟡 | Spent and earned by replayed commands; starting values configurable. Coins and diamonds are each one balance (FreeCash and FreeDiamonds are merged in, including in older saves) |
| Offline progress | 🟡 | Timers advance on load for crops, construction, production queues, animals and trade orders (`elapsed_home`, 66 ms ticks); see [farm objects](technical/farm-objects.md#crop-fields-growth-timer) for crops. Visitors are rebuilt by approximate catch-up, see [visitors](technical/visitors.md) |
| Farm migration between server versions | ❌ | Existing farms are never migrated |
| Multi-device support | ❌ | No way at the moment to authenticate multiple devices for the same account |
| Disconnect message ("another device is connecting") (25892) | 🟡 | Builder exists; never sent automatically. Unlikely to be implemented soon due to the difficulty of having multi device support for one farm |
| Flipping objects | ✅ | |
| Farm name (11489, 21608) | ✅ | Sent in the 26017 avatar (null until set, so the "Name your farm" tutorial step runs). Renames are validated, saved and answered with 21608. See [messages](technical/messages.md#farm-name-changehomename-11489-changehomenameresponse-21608). |

## Gameplay commands

The client sends gameplay as commands inside turns. The server decodes every
command type it has a schema for, and replays the ones listed here into the
saved farm. Unsupported commands are logged with a warning and skipped.

| Area | Status | Commands replayed | Notes |
| --- | :---: | --- | --- |
| Crops (plant, grow, speed up, harvest) | ✅ | 1, 2, 24 | Growth timer simulated and live-verified in sync across reconnects; speed-up costs diamonds matching the client. Field booster duration modifier not modelled |
| Buying and placing objects | ✅ | 4, 5 | |
| Moving objects | ✅ | 3 | |
| Animals (feed, collect, speed up) | ✅ | 9, 14, 15 | |
| Production buildings | ✅ | 10, 12, 13 | |
| Construction (speed up, claim) | ✅ | 16, 17 | |
| Storage and building upgrades | 🟡 | 11 | Includes service building upgrades (slots, coin, XP and time bonuses) |
| Field boosters, extra fields | 🟡 | 7, 8 | Extra field purchases and planting work. Planting-palette seed purchases replay for all unlocked crops at their table diamond price; replay/save-load tests pass, live reconnect verification pending. Field booster timer effects remain incomplete |
| Land expansion | 🟡 | 90 | Expansion bits and pricing from the runtime tables |
| Painting buildings | ✅ | 25 | |
| Trees and bushes | 🟡 | 59–63 | Chop (61) consumes the tool and removes the tree; speed-up, regrow and fruit picking work. Revive (63) only counts the event; its cost and XP are unknown |
| Rocks and forest obstacles | 🟡 | 18–20 | Clearing consumes the tool and can be collected straight away, as in the client (the wait on screen is only animation); not yet retested live. The started state is not sent to the client, so reconnecting mid-clear makes it spend a second tool. Instant clear after starting charges nothing (client cost unconfirmed). Tools from threshold rewards and random drops are not granted |
| Random drops | 🟡 | | Level-up goods are granted. Threshold rewards (for example the Axe at `RewardSetML2`) are not modeled. Mine ore, mystery box and collectible rewards are not rolled |
| Truck orders | 🟡 | 27, 28, 29, 33, 41 | Pending payout reconnect/collection, automatic collection on the next delivery, and trash/diamond replacement live-tested in Waydroid. Reconnect restores the truck at the farm. Travel progress and special payout modifiers are not modeled; command 26 effect unresolved |
| Visitors | 🟡 | 40 and related | Generated visitor deals can consume different goods and pay a different amount from the displayed offer; reconnect retains the replayed result. Tutorial visitors priced exactly, see [visitors](technical/visitors.md) |
| Roadside shop | 🟡 | 30, 31, 32, 36, 37, 52 | Crate purchases persist, but initial crate counts can differ across reconnect. Ordinary silo listings can be rejected by the unresolved item-source flag and disappear on reconnect. AI purchases (47) recognized but not applied |
| Buying missing goods with diamonds | 🟡 | 39 | Priced as the client does (`OrderValue`, else `DiamondPrice`, at least 1). Goods are credited to storage; special delivery contexts are not modelled |
| Mystery boxes | 🟡 | 44, 45, 46, 48 | 44 grants a reward only when the save records one; 46 and 48 are logged |
| Flipping objects | ✅ | 53 | Most likely works for all objects, although only a handful have been tested; marked done for now |
| Mine | ❌ | 64 | Consumes a tool; ore yields are not applied (they come from the client's shared RNG) |
| Tom (hire, offers) | ❌ | 68–74 | Actions recorded; prices, timing and collected goods unresolved |
| Train | ❌ | 90 | |
| Generic flags | ❌ | 49, 67, 92, 95, 101, 131 | App rating, login reward, ad and leaderboard flags |
| Ambient animals | 🟡 | 50, 54 | Spawn and removal |
| Achievements | ❌ | 51 | Truck delivery objective progress is not retained across reconnect; broader objective and reward paths remain partial |
| Boat orders | ❌ | 56, 57 | Crate and streak counters only; crate goods and rewards unavailable |
| Fishing, lobsters, ducks | ❌ | | Area snapshots can be sent manually for protocol testing |
| Town and town visitors | ❌ | | |
| Pets, sanctuary | ❌ | 86 | Pet feeding consumes food; pet state not modeled |
| Gifting, in-app purchases | ❌ | | |
| Layouts | ❌ | | |

## Gameplay progression

This tables tracks the playability of the game. As the level increases, more features are unlocked, which requires more server support.
✅ indicates perfect parity with the original game, 🟡 indicates limited parity, support for some features, while leaving others out, or a desynchronization in client/server progress despite replay working, and ❌ indicates that the features of the level aren't implemented at all.

| Level | Status | Notes |
| --- | :---: | --- |
| Level 1 - 4 | ✅ | All tested features appear to work |
| Level 5 | 🟡 | Visting Greg works, some tree/rock is missing, random drops of removal tools are not implemented |
| Level 6 | 🟡 | Cows and related features (milk, cream, dairy) work. Achievements are not implemented. Visitor rewards are approximated (see [visitors](technical/visitors.md)). |
| Level 7 | 🟡 | Crops, milk/feed, production, sugar mill construction catch-up/claim and truck deliveries work across reconnect. Roadside shop initialization/listing and achievement persistence remain incomplete. |
| Level 8 | 🟡 | Reached through gameplay; level, XP, diamond and saw reward survived reconnect. New popcorn pot/order goods visible; purchase/production not yet exercised. Saw clearing consumed the tool but collection was rejected, losing the displayed XP on reload. |
| Level 9 | 🟡 | Level and carrot rewards persist; extra fields, carrot growth, harvest and replanting work. Six truck-order slots are available. BBQ Grill purchase/construction, pancakes, butter, Event Board and new decorations remain untested. |
| Level 10+ | ❌ | Untested. Some features may work. |

## Social and visits

| Feature | Status | Notes |
| --- | :---: | --- |
| Friend list request (19838) | 🟡 | Empty list, a JSON file, or development entries |
| Visiting Greg's AI farm (28383) | 🟡 | Farm loads and returning home retains progress. Roadside shop does not work. Needs `resources/home-greg.json`. |
| Visiting another player's farm (29950) | ❌ | Request is decoded; no farm is returned |
| Neighborhoods, chat, derby | ❌ | Derby opt-in (211) is saved in replay metadata |
| Push notification registration (19080) | ❌ | Ignored |
| Friend ID reports (14690, 17887) | 🟡 | Decoded and logged |

## Custom server specific features

| Feature | Status | Notes |
| --- | :---: | --- |
| Traffic captures and decrypted transcripts | ✅ | `dumps/server/` |
| Development friends (reset, resources, skip tutorial, skip timers) | 🟡 | More planned |
| Admin HTTP API | 🟡 | List accounts, read turns, replace a farm |
| Admin Web UI | ❌ | Plan to have a web ui to view accounts and manage users |
| Seperate storage backends | ❌ | Foundations laid, no other storage backend for now |
| Windows support | ❌ | Only Unix-like systems supported |

## Other

| Feature | Status | Notes |
| --- | :---: | --- |
| Serving game assets | ❌ | The client keeps its bundled assets; `asset_url` is only advertised |

## Protocol coverage

The client knows 237 message classes. 88 of them have a name (from client
decoder strings or observed behavior); the rest are listed in [messages](technical/messages.md)
with whatever is known about them.
