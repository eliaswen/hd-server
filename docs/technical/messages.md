# Messages

This page documents the wire protocol of Hay Day 1.43.150 (build 1598) and
every message class the client knows, including the ones nothing is known
about yet.

## How this information was obtained

Each fact below comes from one of these methods:

- **Static analysis**: reading the client's native library (`libg.so`, x86)
  without running it. The message inventory comes from a byte sweep of the
  library for type getters (`mov eax, imm16; ret`) and the class vtables that
  reference them. Addresses are ELF virtual addresses of the x86 build.
- **Runtime capture**: messages observed in decrypted transcripts between a
  patched client and this server.
- **Live test**: a value sent deliberately to a client to see how it reacts.

When a row says only what a decoder or handler does, that is static analysis.
"Seen", "observed" and "in every capture" mean runtime capture. "Live-tested"
means live test.

## Frames

Every message, in both directions, is one frame:

| Bytes | Field |
| --- | --- |
| 2 | Message type, big-endian |
| 3 | Payload length, big-endian |
| 2 | Version, big-endian (0 for ClientHello) |
| n | Payload |

Types 10000–19999 are client-to-server and 20000–29999 server-to-client.

Bodies are written with a "ByteStream" encoding: big-endian integers,
variable-length integers (VInt), length-prefixed strings (length -1 = null)
and packed booleans.

## Login and encryption

Established by static analysis and verified against a real client.

1. **ClientHello (10100)**, cleartext. Contains the client version (3, 14, 1,
   43, 150 for this build) and a 40-character asset fingerprint: the SHA-1 of
   the concatenated per-file hashes of the client's asset manifest.
2. **ServerHello (20100)**, cleartext. Carries a 24-byte challenge.
3. **Login (10101)**. The client's 32-byte X25519 public key, then a box
   sealed with the shared key and a BLAKE2b-24 nonce of both public keys. The
   plaintext is the challenge, a 24-byte client nonce, then the login body
   (account ID high/low and token, followed by fields not yet decoded).
4. **LoginOk (29501)**, sealed with a nonce over the client nonce and both
   public keys. Contains a server nonce, a 32-byte session key, then the body
   (account ID, token and session settings).

After LoginOk both directions use the session key with per-direction nonces.
The cipher is a secretbox built from HChaCha (22 rounds), ChaCha (18 rounds)
and Poly1305. Each nonce is incremented by 2 (little-endian) per message.

## Session flow after login

Observed by runtime capture:

1. The client sends **PostLoginReady (10366)**. The server waits
   (`after_ready_delay_ms`, 7 s by default) and sends **OwnHomeData (26017)**.
2. While loading, the client sends **HomeRequest (13447)** and
   **PhaseFourPing (19336)**. The server answers with **PingReply (22151)**
   and **HomeSync (23549)**.
3. During play, the client sends **EndClientTurn (11292)** roughly every 10 s.
   No reply is required.
4. Each mode change sends a notification. Mode 1 (own farm) is 10366, mode 2
   (visit a player) is 18485, mode 3 (visit Greg) is 13198. Modes 4 to 8 use
   17534, 16986, 19214, 14581 and 11833; their meaning is unknown.

## Known messages

### OwnHomeData (26017), AiHomeData (28383)

The farm. Found by static analysis of the handler and checked by live tests.
The body holds avatar stats, unlock bitsets and three zlib-compressed JSON
documents (`a`, `b`, `c`) that describe the farm objects. 28383 (Greg's farm)
uses the same layout. Certain all-zero body lengths crash the client.

For 28383, the encoded avatar is the **visiting player's** avatar, including
balances, level, within-level XP, inventory stats, unlock bitsets, tutorial
words and farm name. Greg's three farm documents remain separate. The server
uses the 26017 encoder for both messages and rereads the account for each Greg
reply, applying the same session progression overrides as the own-home send.
Explicit snapshot configurations use their configured 26017 avatar.

This avatar ownership comes from static client analysis supplied for this fix:
26017 and 28383 reach the shared loader (0x551adf → 0x12433a). For 26017,
the decoded avatar is both owner and player; for 28383, the client constructs
Greg's owner avatar (0x368e9e) and uses the decoded avatar as the player. Both
use the avatar decoder chain 0xc1516 → 0x3683f2 → LogicClientAvatar::decode.
The optional neighborhood membership block is documented in
[Neighborhoods](neighborhoods.md).
The corrected 28383 player balances and level-based shop availability still
need client validation. Barn/silo capacity checks during a visit remain
untraced. 29950 retains its separate fixed 819-byte prefix; its avatar roles
must be traced before applying the same change there.

### Farm name: ChangeHomeName (11489), ChangeHomeNameResponse (21608)

Static analysis (round R38). Nothing below has been tested on the client yet.

**Avatar name field.** `LogicClientAvatar::decode` (0x446a4c) reads the farm
name as its fourth field, after three VInts (readString call at 0x446ab8). The
result is stored at avatar +0x10 (getter 0x48ca24, setter 0x57bc06). The wire
format is a BE32 length followed by UTF-8 bytes, at avatar offset 3 (body
offset 4 in our 26017 fixtures) (High; the body offset itself is Medium).
readString (0x146220) handles lengths like this (High):

- `ffffffff` (−1) returns NULL.
- 0 up to the maximum length allocates a String, so the result is non-NULL even
  when the string is empty.
- Any other negative length is an error.

Our `OWN_HOME_PREFIX` is all zeros at this field, so the client receives a
non-NULL empty name. Its profile shows a blank farm name.

**Tutorial step NameFarm.** "Step18: Name your farm" is tutorials row 17, data
ID 3600017, and its action is `NameFarm`. The string-to-enum mapper (0x541188)
maps NameFarm to action 16, not 5 as round r20 guessed; 5 is BuyAnimals. For
action 16, the step-completion check in 0x5BAA36 (jump-table target 0x5BAED8,
helper 0x4f9f42) only tests `avatar+0x10 != NULL`. It compares against no
default name and checks no flag (High).

With the current all-zero prefix, the client therefore marks 3600017 complete
at its first tutorial scan. This was observed as the first command of a fresh
account, at tick 117, and the naming popup never appears. Sending `ffffffff`
should keep the step pending. `DefaultFarmName` / `TID_DEFAULT_FARM_NAME`
(0xddd02, 0x600706 popup, 0x25784b, 0x59e65d) only provide fallback or
pre-filled text and never complete tutorial rows (Medium–High).

**11489 (C→S).** One string, read with a maximum of 1000 bytes. The sender does
not enforce a non-empty name or `MaxFarmNameLength`, so the server must check
the name itself. On send, the client stores the name as pending at obj+0x14
(0x1a1ed0) (Medium–High).

**21608 (S→C).** ChangeHomeNameResponseMessage, type 0x5468 (getter 0x22FA44,
vtable 0xB45B7C, game-switch arm 0x5503c6). The body is one VInt result code,
read by decoder 0x1D7F26 into msg+0x34 (High):

| Code | Meaning |
| --- | --- |
| 1 | Success |
| 0 | Failure |
| 2 | Rejected by the profanity filter (`BADWORD`) |

Any other value is logged as "code %d". On success, 0x43022a calls the setter
to move the pending name (+0x14) into +0x10 and clears +0x14. Only then does
the NameFarm check pass and the client complete 3600017 (Medium–High). It is
unknown how the `TID_NAME_FARM_WAITING` popup gets closed (Low). It may be a
virtual +0xcc call on the success path, or the screen may check for itself.

**Server behaviour (naming live-confirmed by the user; prior testing reported on 2026-12-16).**

- The 26017 avatar carries `HomeData.farm_name`. It is a null string
  (`ffffffff`) while unset, which is the default for new and existing
  accounts, so the client runs the NameFarm step. It becomes a normal string
  once the player names the farm.
- On 11489 the server trims the name and rejects it if it is empty, contains
  control characters, or is longer than 25 characters (`MaxFarmNameLength`).
  Otherwise it saves the name and replies 21608 with code 1; on rejection it
  replies 0. Code 2 is never sent, because the server has no profanity filter.
- Accounts that already completed 3600017 under the old all-zero prefix keep
  that tutorial bit. The step does not re-run for them, but the name can still
  be set from the profile.

The user confirms naming fully works from prior live testing; the full tutorial was not repeated in this session. Empty, overlong and control-character names are rejected by the implementation, but these rejection paths were not live-tested. The following protocol-level checks remain useful for a targeted capture:

- 3600017 no longer arrives at load.
- The popup appears at row 17.
- 11489 is sent, and after the 21608 reply the client sends 3600017.
- The waiting popup closes.

### EndClientTurn (11292)

The client's batch of commands. A VInt tick counter (30 per second), a VInt
state checksum, a command count, then commands. Each command starts with a
VInt command type (1 to 304); its fields are read from a schema recovered by
static analysis, and the last field is always the execution tick. Command
meanings come from the client's own analytics labels and from runtime capture.

After replaying an own-farm turn, the server calculates a provisional checksum
using the client's wrapping 32-bit accumulator, simulation tick, avatar
capacity values and session-local shared RNG. The RNG starts at zero while the
farm objects are loaded, then resets to zero before tick 0. Load-time draws
initialize farm-animal timers and ambient-animal movement. For each tick the
server advances farm animals, ambient animals, the ambient spawner and the
home mystery-box spawner in client order, followed by the farm animals' odd-tick
pass. Commands execute between ticks and update known animation inputs,
including feeding, changes to the ambient spawner's object lists and mystery-box
placement inputs. Opening and discarding a home mystery box redraw its spawn
threshold between ticks (see [Mystery box replay](mystery-boxes.md)).

The first VInt of message 26017 is the farm clock in seconds. The server sends
Unix time. The client adds 33 ms per tick and derives days and hours (UTC) from
it. It also copies the clock into the world RNG on its first tick and hashes it
as the first word of the turn checksum. Draws made while the farm loads come
before that and start from zero.

At tick 0 the client adds a missing wheel of fortune from level 8. Its prizes,
later resets and spins are described in [Wheel of fortune](wheel-of-fortune.md).
One part of the startup schedule varies. At tick 1 the
board-game stand picks a varying number of weighted rewards. Totals of 12, 13
and 14 draws are observed, and the stopping rule is unknown. The server
simulates every count from 8 to 20 until checksums select one, and logs the
choice. Counts that lead to the same total number of draws at a turn end share
an RNG state, so more than one can remain until a later turn. If a mismatch
occurs before startup is resolved, successful recovery retains the first
remaining schedule (13 draws, unless ruled out) for subsequent simulation.

On every turn, the server compares its prediction with the received `b`.
For a mismatch, it reverses the checksum using the current tick, table values
and predicted visitors, then searches forward from the last checksum-confirmed RNG
word. Starting from this anchor allows recovery even when the predicted RNG
has advanced beyond the client's actual state. A reachable candidate is used
as the RNG word for future ticks. Existing animation state and applied
commands are preserved. When recovery fails, prediction continues and the
last confirmed anchor is retained for later attempts.

The turn log records the predicted `server_checksum` alongside `b`.
The `rng_recovery` object records the outcome:

- `matched`: the predicted checksum matches. Includes the state, draws since
  the last confirmed turn, the total since load, and `synchronized`. When the
  startup schedule is selected, also includes its `board_draws` in the
  `startup` object.
- `recovered`: the predicted checksum differs, and a reachable state explains
  the received checksum with the predicted visitors. Includes
  `predicted_state`, the recovered `state`, the recovered `checksum`, and the
  draw counts. A warning records the mismatch and correction.
- `unsolved`: no reachable state fits, or the turn tick is older than the
  current simulation. Includes the predicted word and reason. A warning is
  logged and replay continues.

After a mismatch, `synchronized` remains false until the next own-farm load,
even if future predicted checksums match. Recovery establishes the RNG word
under the checksum model, while earlier random results may still affect the
animation and game state. Higher-level objects remain incomplete.
The current tick schedule covers the 85×71 own-farm map. Comparisons are
limited to own-farm replay and work with either `disable_visitors` setting.

While a [visitor](visitors.md) is on the farm, the checksum also covers the
visitors and the roadside shop, and with a construction site the classes after
it. The server does not hash construction sites yet, so turns with both a
visitor and a construction site do not match.

The avatar term includes seven table values, recomputed from the current stats
on every turn:

| Value | Table and column | Selecting stat |
| --- | --- | --- |
| Silo | `silos.csv` Capacity | SiloRank (1900006) |
| Barn | `warehouses.csv` Capacity | WarehouseRank (1900007) |
| Tackle box | `tackle_box.csv` Capacity | TackleBoxRank (1900082) |
| Lobster pool | `lobster_pool.csv` Capacity | LobsterPoolRank (1900084) |
| Duck salon | `duck_salon.csv` Capacity | DuckSalonRank (1900137) |
| Caretaker | `exp_levels.csv` CaretakerStorageCapacity | ExpLevel (1900002) |
| Miller | `exp_levels.csv` MillerStorageCapacity | ExpLevel (1900002) |

Building rows are the levels of the named item (for example `LobsterPool`, not
`LobsterPoolBroken`), at index `max(1, rank) - 1`, clamped to the last level.
Recorded turns on both sides of two barn upgrades confirm the barn mapping
(High); the other tables are inferred from matching values (Medium).

#### Command-driven animation

These commands draw from the shared RNG or change what later ticks draw. The
prediction follows them even when the server rejects the command, because the
client has already run it.

| Command | Effect |
|---|---|
| 5 | Drops the animal on the open tile nearest to the given point. Each axis that moves to another tile draws an offset (511). |
| 6 | Clears the enclosure's tile reservations, then every animal runs with its `StatePanic...` time and `PanicMovementSpeed` until that time is over. |
| 9 | The animal picks a tile to walk to. |
| 15 | Selects the growing animal with the lowest whole percentage of progress; ties go to the last one. |
| 17 | Draws a position and spawns a butterfly 100 times around the building, or until there are more than 1000 ambient animals. It then ends the current ambient wave without a draw, so its animals leave from the next tick. |
| 21 | The selected animal stops where it is. It and the previously selected one draw a new timer. |
| 28 | The truck loads for 36 ticks, leaves for 405 ticks and returns for 576. |
| 42 | The tapped animal picks a new direction on the next tick; all but birds go to their top speed. The ID counts every ambient animal of the session, including unsaved ones. |
| 50 | Draws the table row, speed and heading, then turns towards the goal. |

Commands 3, 4, 20, 54, 61, 189, 191, 193 and 268 also make the client rebuild the
lists of objects that attract or repel ambient animals, which can cost a draw.
Planting, harvesting, storing a decoration (93) and placing a stored one (4) do
not. The lists always contain the roadside shop and the mailbox at their fixed
tiles, even when the save has neither.

Moving or placing a decoration that birds land on (`BirdsLand`) makes every
resting bird on the farm take off, wherever it is.

The client visits the animals of an enclosure last to first. Ambient
animals other than birds avoid a moving truck within four tiles, unless they
were loaded with the farm.

Checked against 28 recorded sessions at levels 6 to 12, with and without
visitors: every turn checksum matches, over 5,432 turns and up to 10.8 hours
in one session. The recordings are not part of the repository; the
ignored test `verify_recorded_command_sessions` runs them.

### ServerCommand (28430)

The reverse direction: the server sends one command, the client executes it as
if the player had tapped, and on success echoes it straight away in an 11292
carrying its own tick. Live-tested; see
[Server-injected commands](server-commands.md).

### OtherDeviceConnected (25892)

A single big-endian 32-bit reason (decoder 0x2bd160 reads no string).
Reason 1 shows "Another device is connecting to this farm" (live-tested).
Any other number only logs the message on the client.

### StatusNotice (20103)

Body: BE32 kind, string resource fingerprint, string reason text, then
optional fields. The handler sets the world to phase 3 (the session ends)
and switches on kind (1–18). Kind 3 shows "Could not connect to the server.
Error code 3" (live-tested). Kind 9 shows the reason text as the message of a
"Connection failed" dialog, so the server can display custom text this way.
Kind 7, sent as the Login reply instead of LoginOk, makes the client download
changed game files from a new manifest (live-tested); see
[content-update.md](content-update.md).
The full field list, every kind and the built-in dialogs are in
[server-ui.md](server-ui.md). The factory has two classes for 20103, one with
a body decoder and one without; which one the client uses is not
established.

### DecryptFailure (10099)

Sent by the client with the big-endian 32-bit type of a server message it
could not decrypt. The client then resets the connection.

### SessionReady (29997)

Tiny acknowledgement. Its handler sets the game's ready flag. It does not
advance the nonce.

### Mailbox (25985)

The client's mailbox (top-left icon, unlocked at level 7) is filled by a list
of mail entries. Each entry has a long fixed sequence of fields; among them
are a "custom subject" and a "custom body" string, which makes mail the most
likely way to put custom text in the game without disconnecting. The handler
that turns 25985 into mailbox items has not been found; it is not in the
main game switch, so the client may only accept it as the reply to some
request. Sending it unprompted right after the farm loads showed nothing
(live-tested). Layout details are in [server-ui.md](server-ui.md).

### Server-driven UI

Custom text, built-in dialogs, news entries and player actions that report
back to the server are documented in [server-ui.md](server-ui.md).

### Friends and visits

- **FriendListRequest (19838)**: empty, sent once when the client has no
  friend data. The reply is **FriendListReply (26656)**, a list of friend
  entries; an empty list is the single byte `00`.
- **VisitPlayer (18485)**: VInt selector, then the target account ID as a
  big-endian 64-bit integer. The expected reply is **OtherHomeData (29950)**,
  whose decoder is still unclear.
- **VisitGreg (13198)**: entering Greg's farm. A VInt selector, `00` in
  every capture.

## Message class names found in the client

Update: 42 types now carry the client's class name, read from the log strings inside each type's own decoder function (for example `CreateNeighborhoodMessage::decode - motto` in 12793's decoder). Those are High confidence and override earlier descriptive names.

The client's log and error strings name these message classes (decoded from
the obfuscated string table). Most are not yet tied to a type number: the
strings sit in decode and handler code that the client reaches through
virtual calls, so a direct cross-reference does not work. Names already
matched to a type are used in the table below. The rest are candidates for
the unnamed rows (for example `ChangeHomeNameMessage` for 11489,
`RequestJoinNeighborhoodMessage` for 18132, `SearchNeighborhoodMessage` for
12392, `FollowMessage` for 16389, `BindAmazonAccountMessage` for 11282 and
`NewspaperDataRequestMessage` for 17462), but these pairings are not proven.

`AIHomeDataMessage`, `AITownDataMessage`, `AlreadyBoughtMessage`, `AlreadyFilledMessage`, `AmazonAccountAlreadyBoundMessage`, `AnalyticEventMessage`, `AskForAddableFriendsMessage`, `AvatarDataMessage`, `AvatarInfoListRequestMessage`, `AvatarInfoListResponseMessage`, `AvatarInfoResponseMessage`, `AvatarStreamMessage`, `BindAccountMessage`, `BindAmazonAccountMessage`, `BindFacebookAccountMessage`, `BindGamecenterAccountMessage`, `BindGoogleServiceAccountMessage`, `BuyFromStandResponseMessage`, `ChangeAccountSettingsMessage`, `ChangeHomeNameMessage`, `ChangeHomeNameResponseMessage`, `ChangeLayoutNamesMessage`, `ChangeNeighborhoodSettingsMessage`, `ChatToNeighborhoodStreamMessage`, `ClientCapabilitiesMessage`, `CreateNeighborhoodMessage`, `EditPetNameMessage`, `ErrorMessage`, `FacebookAccountAlreadyBoundMessage`, `FacebookAccountBoundMessage`, `FishingDataMessage`, `FollowMessage`, `GamecenterAccountAlreadyBoundMessage`, `GamecenterAccountBoundMessage`, `GoogleServiceAccountAlreadyBoundMessage`, `GoogleServiceAccountBoundMessage`, `HelpWithBoatOrderResponseMessage`, `LayoutNameListMessage`, `LeagueMemberListMessage`, `LogicDeviceLinkDoneMessage`, `LogicDeviceLinkResponseMessage`, `LoginFailedMessage`, `LoginMessage`, `LoginOkMessage`, `NeighborhoodListMessage`, `NewspaperDataRequestMessage`, `NotifyOnBoatHelpRequestedMessage`, `NotifyVisitorsOnBoatHelpReceivedMessage`, `OtherFishingHomeDataMessage`, `OtherHomeDataMessage`, `OtherTrainStationDataMessage`, `OwnHomeDataMessage`, `PickUpPassengerResponseMessage`, `PostNeighborhoodMessage`, `PostNeighborhoodNotificationStreamMessage`, `PreviousEventStatusResponseMessage`, `ProductListMessage`, `ReceiptVerificationMessage`, `RemoveNeighborhoodMessage`, `RequestJoinNeighborhoodMessage`, `SCIDAccountBoundMessage`, `SCIDLogoutAllDevicesResultMessage`, `SearchNeighborhoodMessage`, `SecureConnectionOKMessage`, `SendClientCapabilitiesMessage`, `ServerHelloMessage`, `TitanDisconnectedMessage`, `TrackingMessage`, `TrainStationDataMessage`, `UnlockAccountMessage`, `UnlockAccountOkMessage`, `VerifyAmazonBillingReceiptMessage`, `VerifyBillingReceiptMessage`, `VerifyGoogleBillingReceiptMessage`, `VerifySamsungBillingReceiptMessage`

## All message classes

The client's factory has 237 classes (236 types; 20103 has two). ClientHello
(10100) has a type getter but no vtable match, so it is not in the table.

Columns:

- **Body**: "empty decoder" means the class uses the shared empty decoder, so
  the client parses no fields. Usually a fieldless or send-only message.
- **Server**: *Sent* means this server sends it in normal play. *Handled*
  means it reacts to it. *Builder only* means it can build the message but
  only sends it when asked to through research options. "—" means unused.
- **Notes**: "Game-switch arm" is the branch of the client's per-type handler
  that processes the message; "listener" means it is handled outside that
  switch.
  Rows marked "static scan" list the fields in the order the client's
  decoder reads them; `object(0x…)` is a nested structure read by the
  function at that address (not yet expanded), and `{…}` is a nested
  structure whose fields are shown. LogicLong is BE32 high then BE32 low.
  Names marked "(descriptive)" are ours, chosen from the sending code's
  strings and TIDs; the client's class names are stripped. Senders were
  found by locating each message's constructor (the code that stores its
  vtable) and the functions that call it and then send it through the
  client's send routine 0x34f4e6.

| Type | Name | Direction | Body | Server | Notes |
| ---: | --- | --- | --- | --- | --- |
| 10066 | RemoveFollower | C→S | decoded | — | Friend Book "Remove" on a follower (also the "Remove Follower?" confirm popup). Body: LogicLong follower account id (BE32 high, BE32 low). Client has a no-op inbound arm; no reply expected. |
| 10067 | — | C→S | decoded | — | Empty body: encoder 0x2e45e0 and decoder 0x34fc12 are both a bare `ret`. The client never sends it: its ctor 0x30e1c4 is called only by the message factory (0x3f800c), and an inbound 10067 is dropped by the band check in `receiveMessage`. Purpose unknown; probably unused (static, r53-a). |
| 10099 | DecryptFailure | C→S | decoded | Handled | Client->server DecryptFailure: BE32 type of a server frame that failed decryption; the client then resets the connection. Also queued at login state 5. |
| 10101 | Login | C→S | empty decoder | Handled | client->server encrypted login envelope (public key plus sealed challenge/nonce/body). Empty decoder, send-only. |
| 10102 | — | C→S | decoded | — | Body (encoder 0x1c5d80, decoder 0x53ab0a): BE32, BE32, then 5× string (nullable, BE32 length). No sender found: ctors 0xb8ab6/0x14891e have no direct callers and there is no factory arm. Purpose unknown; possibly unused (static, r53-b). |
| 10108 | PurchaseTransactionStarted | C→S | decoded | — | **An empty notification emitted when purchase or transaction processing is initiated; its server-side effect is unknown** (Medium, static). Body: empty (0 bytes). Addresses: vtable 0xb34908; encoder 0x48a298; ctor 0x30334a; send 0x5133ae; purchase gates 0x4ea1b2 and 0x342b32. Server: Accept the empty body without awarding goods or inventing a response until transaction semantics are established. |
| 10141 | ReserveDerbyTask (descriptive) | C→S | decoded | — | Body (encoder 0x2dcd92): VInt (value from the selected task, `[task+8]`), bool (0 from the Derby tasks UI, 1 from a second path 0x39f28a), LogicLong, LogicLong (roles unknown). Sent by `DerbyGUITasks::reserveTask` 0x508d6e → 0x400c46 → ctor 0x563734 → 0x34f4e6 (High). Client doesn't wait for a reply; the answering S→C message is not traced (r53-d). |
| 10166 | NeighborhoodDerbyOptOutMember | C→S | decoded | — | **Leader opts a member out of the next Derby** (High, static). Body (encoder 0x2fad10, decoder 0x5cd6be): bool, LogicLong. Sent by the `TID_NEIGHBORHOOD_MENU_DERBY_OPTOUT_BUTTON` button of a neighbourhood member popup (handler 0x536c6b, ctor 0x5f4202). The button requires the member's next-Derby flag (member byte +0x27) to be true; the bool is always written false and the LogicLong is the member's avatar id. No pending state; the matching update is probably 24285 (Medium). Server: basic membership is implemented; Derby opt-out handling remains absent. |
| 10213 | RequestHelpers | C→S | decoded | — | **Requests helper-bar data when the relevant tab is selected, subject to client state and manager gates** (Medium, static). Body: empty (0 bytes). Addresses: vtable 0xb1baa8; encoder 0x47230c; sender 0x4e18d8; helper UI 0x5e6c09; 22756 handler 0x550212; state update 0x55024b. Answered by 22756. Server: Implement the corresponding helper list response after independently establishing 22756 nested encoding. |
| 10219 | ClientInfo | C→S | decoded | — | phase-4 request sent in screen state 0x5d. Fields: int +0x34 (default -1), +0x38, +0x3c, +0x40. No reply observed. Client class name `NewspaperDataRequestMessage`, from the log string in its decoder (High). |
| 10256 | — | C→S | decoded | — | Body: VInt field_34; VInt field_38; VInt field_3c; VInt field_40; bit-packed bool field_44. **The client never sends it** (Medium-High, static): no code outside the message factory constructs it (vtable 0xb49b68; encoder 0x36f44c; decoder 0x3f14c8; ctor 0x455ed2; getter 0x5d8426). |
| 10268 | — | C→S | decoded | — | Body: empty (0 bytes). **The client never sends it** (Medium-High, static): no code outside the message factory constructs it (vtable 0xb3e99c; encoder 0x4b046a; decoder 0x6bec7a; ctor 0x345b18; sole direct caller factory 0x3f5a50). |
| 10366 | PostLoginReady | C→S | empty decoder | Handled | fieldless client->server message after LoginOk (ctor 0xdc646, empty decoder). Also sent on return from a visit. |
| 10520 | ReportPlayerOrMessage | C→S | decoded | Handled | **Report a player or a neighbourhood public message** (identity High, static). Body (encoder 0x1f392a, decoder 0x3bc4cc): LogicLong `msg+0x38`, LogicLong `msg+0x3c`, VInt reason `msg+0x34`. Sent when the player confirms a report popup opened from the neighbourhood member/message menu (0x4071cc, buttons `TID_NEIGHBORHOOD_MENU_REPORT_BUTTON` / `TID_NEIGHBORHOOD_MENU_REPORT_PUBLIC_MESSAGE_BUTTON`). Popup mode 1 (`TID_CONFIRM_POPUP_REPORT_PLAYER_*`) → sender 0x2ec9d8 writes reason **1**; popup mode 14 (`TID_CONFIRM_POPUP_REPORT_NEIGHBORHOOD_PUBLIC_MESSAGE_*`) → sender 0x30de1e writes reason **2**. Both ids are copied from the list entry the menu was opened on (`[entry+0x08]` first, `[entry+0x04]` second). The first is probably the reported player / message author (Medium); the second's meaning is not traced. The send is skipped when the first id equals the player's own id. A third sender 0x533644 (reason 1, second id left null) has no traced caller. No pending state or reply found: fire and forget. Server: Persists validated reports with duplicate protection and sends 21444; review and sanctions remain absent. See [Neighborhoods](neighborhoods.md). |
| 10543 | — | C→S | empty decoder | — | Fieldless (encoder 0x5b1dbc and decoder 0x688084 jump to the empty base). **The client never sends it** (Medium-High, static): the wire id appears only in the type getter 0x349e26, the message factory 0x3f5942 has no case for it (returns null), and its two ctors (0x1b67f0, 0x5da938) have no callers and no pointer references. No server handling needed. |
| 10556 | AcceptNeighborhoodInvitation | C→S | decoded | Handled | **Accept a received neighbourhood invitation** (High, static). Body: one LogicLong (encoder 0x50b13c, decoder 0x251ae6; `msg+0x34` points to it). Sent by the `ButtonAccept` button (`TID_NEIGHBORHOOD_ACCEPT`) of an invitation row in the inbox (row ctor 0x5c83b4, `TID_INBOX_INVITATION_TITLE`; click handler 0x3ead6c, entry type 4 = `NeighborhoodInvitationAvatarStreamEntry` from 26279). The LogicLong is the entry's first base field `[entry+0x04]` as decoded from 26279, probably the stream entry id rather than a player or neighbourhood id (Medium). If check 0x1ebcca says the player is already in a neighbourhood, the button shows a floater instead and nothing is sent. The Decline button of the same row sends 14543. No pending state; reply not identified. Server: Accepts a pending invitation belonging to the current account and persists membership. See [Neighborhoods](neighborhoods.md). |
| 10705 | FacebookDisconnect | C→S | empty decoder | — | **Facebook logout notification** (identity High, static). Fieldless (encoder 0x3af708, decoder 0x3459ce empty). Sender 0x6d5054 is called only from the FacebookManager logout method 0x4e15d0 (vtable 0xb1d164, slot +0x68). That method always clears the local Facebook state and calls Java `NativeFacebookManager.jniLogout()`, and sends 10705 only when its bool argument is true. One internal caller (0x3a3e82) passes false, so not every logout sends it. The earlier "login failed" reading was wrong: those strings belong to a different FacebookManager method (0x6de0a2) that shows a popup and sends nothing. Which UI action passes true is not traced. No reply expected. Server: accept and ignore. |
| 10860 | DeleteNeighborhoodPublicMessage | C→S | decoded | Handled | **Confirms deletion of a neighbourhood public leader message, using an identifier from the popup** (Medium, static). Body: LogicLong message identifier (8 bytes: BE32 high, BE32 low). Addresses: vtable 0xb465e4; encoder 0x32690a; sender 0x65a378; callback 0x4b3485; mode-15 title 0x52e6b2. Server: Removes a public notice from saved history with member permission checks; live removal broadcast remains unresolved. See [Neighborhoods](neighborhoods.md). |
| 10901 | — | C→S | empty decoder | — | Body: empty (0 bytes). **The client never sends it** (Medium-High, static): no code outside the message factory constructs it (vtable 0xb36b8c; encoder 0x333aa0; constructor 0x596150; sole direct caller factory 0x3f7542). |
| 10987 | ChangeLayoutNamesMessage | C→S | decoded | — | Body (decoder 0x36a98a): VInt, object(0x9e942), object(0x815e30), string, object(0x7278a6), VInt, object(0x9e942). Sender 0x435534 belongs to the farm layout-slot UI ("layout slot at index %d activated", "could not activate layout slot at index %d"); probably activating or naming a saved farm layout (Medium for the feature). Captured once with a 22-byte body: `05`, 20 zero bytes, `01`. Client class name `ChangeLayoutNamesMessage`, from the log string in its decoder (High). |
| 10993 | GetFarmLikeStatus | C→S | decoded | — | **Queries farm-like status for two IDs before enabling the farm-like flow; exact ID roles remain unknown** (Medium, static). Body: LogicLong first id (8 bytes); LogicLong second id (8 bytes). Addresses: vtable 0xb24244; encoder 0x18dffe; sender 0x50d73e; pending gate 0x361fff; like branch 0x3bfc50. Answered by 20316. Server: Implement a farm-like status query after confirming ID roles and the response type; do not treat it as deletion or as a like action. |
| 11023 | ChatToNeighborhoodStreamMessage | C→S | decoded | Handled | Body (decoder 0x1a30b2): string. Sends neighborhood chat text. The client does not insert the message locally, so the server must echo a unique chat entry via 27171 to the sender and other members. See [Neighborhoods](neighborhoods.md). Client class name `ChatToNeighborhoodStreamMessage`, from the log string in its decoder (High). Server: Persists chat and echoes 27171 to connected members. See [Neighborhoods](neighborhoods.md). |
| 11124 | — | C→S | empty decoder | — | Body: empty (0 bytes). **The client never sends it** (Medium-High, static): no code outside the message factory constructs it (vtable 0xb31e00; encoder 0x333aa0; constructor 0x57c464; sole direct caller factory 0x3f7c6f). |
| 11282 | BindAmazonAccountMessage | C→S | decoded | — | Body (decoder 0x469f00): 2× string, bool. Sent by `AmazonManager::sendBindAccountMessage` (caller 0x327eca), which refuses an empty id or token; the two strings are presumably the Amazon account id and token (Medium). Client class name `BindAmazonAccountMessage`, from the log string in its decoder (High). |
| 11292 | EndClientTurn | C→S | decoded | Handled | client->server turn batch. Header: VInt tick counter at 30 Hz and a VInt state checksum, then commands. Observed roughly every 10 s. |
| 11316 | DerbyBuyTask | C→S | decoded | — | **Derby task-screen purchase action sends a payload-free request** (Medium, static). Body: empty (0 bytes). Addresses: vtable 0xb10a4c; encoder 0x69a8a6; sender 0x58ef9c; Derby UI 0x45c994 -> 0x38c972; TaskBoughtStart/End 0x38ca27. Server: Route to Derby task-purchase handling and validate eligibility and cost; exact effect remains unverified. |
| 11362 | ChangeNeighborhoodSettingsMessage | C→S | decoded | Handled | Body (decoder 0x604078): 3× VInt badge, 2× VInt type/min level, bool, 3× string (motto, description, language), 2× BE32 trailing words. Sent from the same neighbourhood editor function as 12793 (0x6c57ec), whose window shows `TID_NEIGHBORHOOD_PROFANITIES_IN_NAME/TEXT/DESCRIPTION` and `TID_NEIGHBORHOOD_NAME_TOO_SHORT`. 0x6539a0 constructs the trailing object and 0x6bb7f0 reads two BE32 values. Client class name `ChangeNeighborhoodSettingsMessage`, from the log string in its decoder (High). Server: Updates settings and broadcasts the group; code 0 in 21876 is a provisional editor-release reply. See [Neighborhoods](neighborhoods.md). |
| 11415 | — | C→S | decoded | Handled | Purpose not established (static). Body: LogicLong id (two BE32 words, 8 bytes); on the main path = mgr+0x48c (current instance id). Sent with mgr+0x48c from the Personal Train window (`NeighbourhoodFriends`), and from S→C arm 0x551866 when a stream entry of type 1, 3 or 4 arrives. Sets a pending flag at +0x44 of the HUD listener object; the reply that clears it was not found. Server: Returns the current group through 26968; pending-flag clearing remains unverified. See [Neighborhoods](neighborhoods.md). |
| 11489 | ChangeHomeNameMessage | C→S | decoded | Handled | Body (decoder 0x20b5fc): one string with a maximum of 1000 bytes; the chosen farm name. The client checks neither emptiness nor `MaxFarmNameLength`. Sent from the naming popup (0x600706, `TID_NAME_FARM_WAITING` caller 0x1a1daa). The server validates and saves the name, then replies 21608. See "Farm name" above (Medium–High). Client class name `ChangeHomeNameMessage`, from the log string in its decoder (High). |
| 11747 | AcceptFriendRequest | C→S | decoded | — | **Accepts a pending friend request associated with the selected item ID** (High, static). Body: LogicLong pending-item id (two BE32 words; 8 bytes). Addresses: vtable 0xb38d7c; encoder 0x59e6b2; pending friends UI 0x52b12e; Accept callback 0x149486; sender 0x714ae6. Server: Validate the pending friendship request belongs to the user before accepting and synchronizing friend state. |
| 11833 | — | C→S | decoded | Handled | Mode-entry notification for mode 8 (ModeManager). Handler not yet added. |
| 11923 | OpenLayoutSlots | C→S | decoded | — | **The client sends its current context mode while constructing the layout-slots interface** (Medium, static). Body: signed VInt context mode (variable bytes). Addresses: vtable 0xb4a030; encoder 0x6a7eea; edit-slots UI constructor 0x2f60a8; sender 0x2f6a91; mode getter 0x5b3146. Server: Handle as a layout-interface request or notification, distinguishing context mode; do not infer slot activation. |
| 12041 | — | C→S | decoded | — | Body: LogicLong (two BE32 halves). **The client never sends it** (Medium-High, static): no code outside the message factory constructs it (vtable 0xb485b8; ctor 0x3ff106; encoder 0x499a18; type getter 0x6ca5ba). |
| 12215 | GregPurchaseRequest | C→S | decoded | Handled | Asks the server to let Greg buy one of the player's roadside stands (High for the mechanism, static). Body (encoder 0x18c40c): VInt stand index, VInt item global ID, VInt quantity, VInt total price. Sent by 0x508aa4 when a listed, unsold stand's `AITimer` reaches 0 (4 h at or below item value, more for higher prices); it sets the stand's request latch and expects the server to mark the stand sold (23809 or 26837). Never captured yet. See [Roadside shop](roadside-shop.md#gregs-purchases-ai-buyer). |
| 12281 | FillBoatCrate | C→S | decoded | — | **Requests completion of a boat order row through the ship-orders UI** (Medium, static). Body: bool; VInt row-associated object+0xc; VInt row-associated value; VInt order row index. Addresses: vtable 0xb1a8d8; encoder 0x45fca2; sender 0x6460ac; row UI 0x327cbc; ship UI 0x3b9e02. Server: Validate the target order and resources before applying the fill; exact transaction semantics remain unknown. |
| 12328 | SpeedUpDerbyTask | C→S | decoded | — | **Requests a Derby task speed-up after pressing BtnSpeedUp** (High, static). Body: VInt task-derived value; VInt calculated amount; LogicLong context identifier; LogicLong context identifier. Addresses: vtable 0xb47480; encoder 0x4cfb22; sender 0x3fcb90; button 0x71e7c5; handler 0x45cb0f. Server: Validate task, context and cost before processing the speed-up. |
| 12392 | SearchNeighborhoodMessage | C→S | decoded | Handled | Body (decoder 0x6a561e): string, 3× BE32, optional LogicLong (end-of-stream check 0x5f2da0). Sent from the neighbourhood search screen (caller 0x3eefb0: `TID_NHSEARCH_PROMPT`, `TID_NEIGHBORHOOD_SEARCH_ADVANCED_OPTIONS_INFO`); the string is presumably the search text and the ints the advanced filters (Medium). Client class name `SearchNeighborhoodMessage`, from the log string in its decoder (High). Server: Returns name matching groups via 23933; advanced filters remain unresolved. See [Neighborhoods](neighborhoods.md). |
| 12453 | HideFriend | C→S | decoded | — | **Requests hiding the selected friend from the friend-book UI** (High, static). Body: LogicLong friend identifier (two BE32 halves). Addresses: vtable 0xb1df18; encoder 0x59e6b2; sender 0x11da34; UI 0x1ef504; click 0x54a5f0. Server: Validate the target friend and persist the hide preference; response semantics remain unknown. |
| 12575 | RequestLetters | C→S | decoded | — | **Requests or refreshes data associated with the letters screen; flag distinguishes an additional context whose meaning remains unknown** (Medium, static). Body: bit-packed bool context flag (1 bit). Addresses: vtable 0xb4a1c8; encoder 0x63cb52; senders 0x6a3ec2 and 0x397cec; letters constructor 0x638dc6. Server: Trace the corresponding response before implementing the letters refresh; do not infer a claim operation. |
| 12651 | InvitePlayerToNeighborhood | C→S | decoded | Handled | **Confirms an invitation of the selected player to the neighborhood** (High, static). Body: LogicLong target player ID (8 bytes: BE32 hi, BE32 lo). Addresses: vtable 0xb35474; encoder 0x3bc2f0; popup mode 2 tables 0x86080c and 0x8612dc; sender 0x69def6. Server: Validates and stores invitations, sends inbox entries and acknowledges with 28630 or 20360. See [Neighborhoods](neighborhoods.md). |
| 12688 | RequestNeighborhoodTradingStats | C→S | decoded | Handled | **Requests data in the neighborhood trading statistics flow using two current-context identifiers** (Medium, static). Body: LogicLong context ID at +0x34 (8 bytes); LogicLong context ID at +0x38 (8 bytes). Addresses: vtable 0xb18494; encoder 0x66833a; trading UI constructor 0x52c65c; callback 0x12d974; sender 0x5640d6. Server: Decoded and logged; trading statistics reply remains unidentified. See [Neighborhoods](neighborhoods.md). |
| 12771 | DiscardNeighborhoodTask | C→S | decoded | — | **Confirming the discard of a neighbourhood task (discard popup 0x65d44c, handler 0x625ea2) sends task fields, two context ids and a flag; type-1 tasks send 18167 instead** (High, static). Body: VInt task field +0x08; VInt task field +0x10; LogicLong context ID (8 bytes); LogicLong context ID (8 bytes); bit-packed bool (1 bit). Addresses: vtable 0xb315b4; encoder 0x4e6844; discard popup 0x65d44c; callback 0x625ea2; sender 0x1b06a6. Server: Validate task, player permissions and context before processing discard; identify the response separately. |
| 12793 | CreateNeighborhoodMessage | C→S | decoded | Handled | Body (decoder 0x43506e): 3× VInt badge, 3× string (name, motto, description), 2× VInt, bool, string language, LogicLong. Sent from the neighbourhood editor (0x6c57ec, see 11362). The server expects a zero trailing ID for creation. Client class name `CreateNeighborhoodMessage`, from the log string in its decoder (High). Server: Creates a neighborhood with an atomic 500-coin debit and sends the membership command. See [Neighborhoods](neighborhoods.md). |
| 12857 | PostNeighborhoodNotificationStreamMessage | C→S | decoded | Handled | Body (decoder 0x318cf2): string. Posts a public leader notice (provisional subtype 8). Client class name `PostNeighborhoodNotificationStreamMessage`, from the log string in its decoder (High). Server: Stores leader/co-leader notices, limits the group to five, replies with 25733. See [Neighborhoods](neighborhoods.md). |
| 12867 | RequestFollowerBar | C→S | decoded | — | **A one-shot empty request is sent in follower-bar initialization; the exact requested dataset remains unknown** (Medium, static). Body: empty. Addresses: vtable 0xb4a2f8; encoder 0x17c80a; sender 0xce21e; follower UI 0x5e6f8c and 0x5e700e. Server: Support the empty follower-bar request once its response is identified. |
| 12886 | DonateNeighborhoodOrder | C→S | decoded | Handled | **A neighbourhood trading donation request is sent from order UI** (Medium, static). Body: VInt msg+0x40; VInt msg+0x44; LogicLong msg+0x34; LogicLong msg+0x38; LogicLong msg+0x3c. Addresses: vtable 0xb11e60; encoder 0x11e7ae; sender 0x5cdfd2; order UI 0x672eda and 0x673311. Server: Returns an empty request board; goods settlement remains unresolved. See [Neighborhoods](neighborhoods.md). |
| 13038 | — | C→S | decoded | — | Purpose not established (static). Body: LogicLong own id (msg+0x38 = clone of mgr+0, written first); LogicLong instance id (msg+0x34 = clone of mgr+0x48c). Sender 0xac264 sets a 5 s wait flag on the calling object (+4, +0x5c). It has 27 callers in Derby task, pause and failure flows. The reply was not found. |
| 13198 | VisitGreg | C→S | decoded | Handled | Client->server 'Entered mode 3' (visit another farm). VInt selector, body 00 in every capture; sent by ModeManager after the mode switch. |
| 13280 | BindGamecenterAccountMessage | C→S | decoded | — | Body (decoder 0x380c10): 3× string, object(0xc32e0), object(0x2fc970), object(0xc32e0), object(0x2fc970), object(0xc32e0), object(0x2fc970), bool. Sender 0x4eb724 is a method of the class whose vtable also holds `GamecenterManager::accountBoundSuccess` code (`TID_GAME_CENTER`). Three strings and a bool, like the other account-bind messages (Medium). Client class name `BindGamecenterAccountMessage`, from the log string in its decoder (High). |
| 13388 | — | C→S | decoded | — | Body: VInt msg+0x34. **The client never sends it** (Medium-High, static): no code outside the message factory constructs it (vtable 0xb19ee0; encoder 0x6a1026; parameterized ctor 0x2db2d6 unreferenced; default ctor 0x610460 factory-only at 0x3f6ce0). |
| 13447 | HomeRequest | C→S | decoded | Handled | phase-4 home/entity sync request, sent while world+0x230 != 2. Answered by 23549. |
| 13568 | NeighborhoodStreamEntriesSeen | C→S | decoded | Handled | **Acknowledges neighbourhood stream entries (chat/notification stream) that were unseen: IDs of entries whose unseen flag [entry+0x1e] is set are sent and the flag is cleared locally, i.e. mark-as-seen. Unseen flag is set to 1 by the entry constructor (0x16fd2c) for newly created entries** (Medium, static). Body: VInt count (-1 = null, else 0..100); then count x LogicLong entry id. Addresses: sender 0x6d811c; collector 0x4ab820 (bool arg clears via 0x1a887e); loop 0x6d6cfc (gate [ebp+0x98], [ebp+0x94]); flag ctor 0x16fd2c (mov [ecx+0x1e],1 at 0x16fd5d); getter 0x361d74; vtable 0xb3f1c8 (enc 0x367b5a, dec 0x5e64d8); entry base decode 0x38d8bc (StreamEntry::decode). Server: Persists seen flags for visible entries. See [Neighborhoods](neighborhoods.md). |
| 13765 | ChangeNeighborhoodMemberRole | C→S | decoded | Handled | **Requests a change to a neighborhood member's role, including leader promotion after confirmation** (Medium, static). Body: VInt selected role; LogicLong member ID (two BE32). Addresses: vtable 0xb222a0; encoder 0x703420; row sender 0x429e84; promotion popup 0x52e3b2; popup sender 0x50a83e. Server: Validates and persists role changes and leadership transfer; emits membership events. See [Neighborhoods](neighborhoods.md). |
| 13864 | LoadingStateReady | C→S | empty decoder | — | fieldless phase-4 message sent in screen state 0x5b; writes no state. |
| 13902 | JoinNeighborhood (descriptive) | C→S | decoded | Handled | Body (decoder 0x3e8650): LogicLong. Sent by `NeighborhoodGUINeighborhoodInfo::join()` (callers 0x52b57c, 0x59ebe6); the LogicLong is presumably the neighbourhood id (High for the feature, Medium for the field). Proposed reply: 28057. See [Neighborhoods](neighborhoods.md). Server: Validates direct join and replies with 28057, then injects membership. See [Neighborhoods](neighborhoods.md). |
| 13974 | ConfirmLostFarmRecovery | C→S | decoded | — | **Sent on Confirm of popup mode 12 'Enter recovery code' (Recover lost farm); the LogicLong is the popup target ID [popup+0x9c] or, if zero, the own-player ID; the typed code is not read on this path** (Medium, static). Body: LogicLong target (BE32 hi, BE32 lo). Addresses: vtable 0xb403c8; encoder 0x4bb7da; decoder 0x403b84; sender 0x5f395e; mode-12 confirm 0x4b3439 (btn table 0x86080c idx 11); popup builder 0xea446, mode store 0xea760; TIDs TID_RECOVER_LOST_FARM_TITLE/TEXT/ERROR. Server: Treat as lost-farm recovery submission; do not assume the effect until the code-to-ID path is proven. |
| 14004 | ClientCapabilitiesMessage | C→S | decoded | — | Body (decoder 0x668efa): string, 3× object(0x259990). Purpose not established (static scan). Client class name `ClientCapabilitiesMessage`, from the log string in its decoder (High). |
| 14102 | UnusedEndClientTurn | C→S | decoded | — | Constructor 0x128eae. |
| 14144 | — | C→S | decoded | — | Purpose not established (static). Body: empty. Sent by sender 0x701cce from two GamecenterManager virtual methods (slots +0x44 and +0x58, wrappers 0x2de046 and 0x44b9dc). Their trigger is unknown. |
| 14183 | — | C→S | decoded | — | Body: VInt (signed, variable width). **The client never sends it** (Medium-High, static): no code outside the message factory constructs it (vtable 0xb3d960; encoder 0x1487e0; decoder 0x6bb0d0; ctor 0x5dd0c4; factory call 0x3f8ab4). |
| 14275 | NeighborhoodRequestBoardRefresh | C→S | decoded | Handled | **Sent when a row countdown on the neighbourhood request board (TID_NEIGHBORHOOD_TRADING_REQUEST_AGAIN_TIMER) crosses zero; sets the manager's pending flag [mgr+0x14]=1 and asks the server for a board refresh** (Medium, static). Body: LogicLong id1 (from C+0x48c); LogicLong id2 (= C, first 8 bytes). Addresses: sender 0x38fef0 (flag set 0x38ff25; msg 0x3c; dispatch 0x34f4e6); trigger 0x532e0a @0x53335f; vtable 0xb408d4 (enc 0x30eea0, dec 0x234b4a); partner handler 0x59fad3 cmp 0x7286 -> 0x49b41c + 0xa05e0 (clears [obj+0x14]=0 at 0xa05fb); 22533 arm 0x59faf0 (VInt +0x38 -> float mgr+0x18) and decoder 0x4148a8; 29318 decoder 0x455f10 (vtable 0xb31154). Answered by 29318. Server: Returns a non-null empty 29318 list until item posting and collection are understood. See [Neighborhoods](neighborhoods.md). |
| 14435 | SendPersonalTrain | C→S | decoded | — | **Send the personal train to pick up selected eligible neighbourhood visitors** (Medium, static). Body: VInt count; count VInt visitor IDs, or VInt -1 for null list. Addresses: vtable 0xb27240; encode 0x996cc; decode 0x5013a4; sender 0x21962a; button handler 0x42ff64; UI ctor 0x5b600a. Server: Validate selected visitors and initiate personal-train pickup; exact response remains unknown. |
| 14497 | PlayerFollowerCountRequest | C→S | decoded | — | **Asks the server for the follower count of the current farm; sent when the follower count is unknown (manager value -1) and on game-state refresh** (Medium, static). Body: LogicLong current farm/player ID (8 bytes: BE32 hi, BE32 lo), taken from the mode object's first 8 bytes (msg+0x34). Addresses: vtable 0xb24268; encoder 0x509c8e; decoder 0x66b70a; sender 0x71ac22 (callers 0x664a02, 0x6658ee; gate G=0xee8964 non-null, 0x63576c true, 0x252a40 false; sets owner+0x228=1); 2nd sender 0x3c16be called from 0x16efa8 at 0x16f221 when 0x56d2d4 returns -1; reply 20247 case 0x551e15 sets owner+0x228=2; value getter 0x50d7ea reads manager+0xf4; follower-bar 0x4a831e shows TID_FOLLOWER_BAR_INFO when count==0. Answered by 20247. Server: On 14497 with a LogicLong farm ID, reply with 20247 carrying that ID and the follower count (VInt); if the count is unavailable, do not fabricate one. |
| 14543 | DeclineNeighborhoodInvitation | C→S | decoded | Handled | **Decline a received neighbourhood invitation** (High, static). Body: one LogicLong (decoder 0x32de46). Sent by the `ButtonCancel` button (`TID_NEIGHBORHOOD_DECLINE`) of the same inbox invitation row as 10556 (click handler 0x3ead6c → ctor 0x46a792), with the same `[entry+0x04]` id. No reply identified. Server: Removes the addressed invitation from the account inbox. See [Neighborhoods](neighborhoods.md). |
| 14581 | — | C→S | decoded | Handled | Mode-entry notification for mode 7 (ModeManager). Handler not yet added. |
| 14690 | NeighborhoodDefaultSearch | C→S | decoded | Handled | **Requests default neighborhood discovery with filtered friend IDs and the current language when default search filters and an empty query are selected** (Medium, static). Body: VInt count (-1 null, capped at 50000); count x LogicLong friend account ID (2 x BE32); nullable BE32-length UTF-8 language string. Addresses: vtable 0xb2ecbc; encoder 0xdfcb0; sender 0x429784; search UI 0x3eefb0; filter 0x3fbe30. Server: Returns 21895 recommendations by preferred language and friend memberships. See [Neighborhoods](neighborhoods.md). |
| 14796 | — | C→S | decoded | — | Body: empty (0 bytes). **The client never sends it** (Medium-High, static): no code outside the message factory constructs it (vtable 0xb239cc; encoder 0x2569da; constructors 0xfd42c, 0x3c0f56; factory call 0x3f7208). |
| 14821 | — | C→S | decoded | Handled | Purpose not established (static). Body: LogicLong own id (msg+0x38 = mgr+0, written first); LogicLong instance id (msg+0x34 = mgr+0x48c). Sent from a neighbourhood pivot screen (Chat, Inbox and Task Log tabs; vtable 0xb338d4, slot +0xa4) when predicate 0x1ebcca holds. Possibly a task-log refresh. Server: Returns the current group through 26968; pending-flag clearing remains unverified. See [Neighborhoods](neighborhoods.md). |
| 15174 | NeighborhoodRequestResponse | C→S | decoded | Handled | **Accept or decline a pending neighbourhood request notification (join request) shown in the neighbourhood stream: Accept/Decline buttons on the entry, Visit button excluded** (Medium, static). Body: LogicLong requesterId; bool accept (true = Accept button, false = Decline button). Addresses: encoder 0x12da7e; decoder 0x4a2eb6; UI callback slot 0x688630 (VA 0xb325ec, vtable VA 0xb32544, slot +0xa8, thunk 0xcb0d8); type-3 arm 0x688674; bool = (clicked==[UI+0xe8]) at 0x6886cb; clicked!=[UI+0xf0] gate; entry builder 0x6f4580 (ButtonAccept -> +0xe8, ButtonCancel -> +0xec labelled TID_NEIGHBORHOOD_DECLINE, ButtonVisit -> +0xf0; strings nh_request_notification, neighbourhood_entry_buttons). Server: Accepts or declines stored join requests with permissions checked. See [Neighborhoods](neighborhoods.md). |
| 15203 | NewspaperDynamicAdAction | C→S | decoded | — | **Sent when the player acts on a newspaper dynamic-ad story (story types 0x14 'Pda' dynamic_ad and 0x16 'Pdaw' dynamic_ad_2col): the sender queues the message, broadcasts it, and removes the local entry** (Medium, static). Body: VInt storyType (= object +0x1c; 0x14 = Pda, 0x16 = Pdaw). Addresses: dispatcher 0x68fff2 (cases 0x14 at 0x690101, 0x16 at 0x69011b -> 0x690129 call 0x38a8e2); sender 0x38a8e2 (VInt from [obj+0x1c], removal 0x22ef12); type-name map 0x4923b4 (0x14 -> Pda @0x492627, 0x16 -> Pdaw @0x492646, 0xb Pfb, 0x12 Pwb, 0x13 Pig, 0x15 Pyt); vtable 0xb2cdb4; encoder 0x1e2ec8. Server: Accept, log and remove the dynamic ad entry for this account; do not reply. |
| 15568 | RemoveFriendOrRequest | C→S | decoded | — | **The client sends a target player ID to decline an incoming request, cancel an outgoing request, or remove a friend** (Medium, static). Body: LogicLong target player ID (two big-endian 32-bit words). Addresses: vtable 0xb46e74; encoder 0x59e6b2; sender 0xebe22; friend callbacks 0x149402, 0x204c30, 0x9e490; constructors 0x52b12e, 0x6713dc, 0x537112. Server: Apply the appropriate removal or cancellation according to friend and request state; reply is unconfirmed. |
| 15840 | RequestDerbyLeagueLeaderboard | C→S | decoded | — | **Opening the Derby league leaderboard sends a request with an optional context identifier** (Medium, static). Body: bit-packed bool has_id; if true LogicLong context ID (two big-endian 32-bit words). Addresses: vtable 0xb3ae30; encoder 0x16e30a; sender 0x63f1a4; leaderboard callback 0xae1b6; constructor 0x6f9a96. Server: Provide Derby league leaderboard data when supported; the reply type is unconfirmed. |
| 16026 | UnblockFriend | C→S | decoded | — | **The blocked-friends UI sends the selected player identifier when Unblock is pressed** (Medium, static). Body: LogicLong target player ID (two big-endian 32-bit words). Addresses: vtable 0xb13b7c; encoder 0x59e6b2; sender 0x561a2e; callback 0x9e490; constructor 0x537112. Server: Remove the target from the requester's blocked-player list; the response is unconfirmed. |
| 16063 | BoatLeaderboardGlobalTabRequest | C→S | decoded | — | **Requests the non-friends boat leaderboard with an optional player identifier** (Medium, static). Body: bit-packed bool has_id; if true LogicLong id (two BE32). Addresses: vtable 0xb1daf0; encoder 0x23e82c; ctor 0x582cd6; sender 0x3ff60e; tab select 0x591da8; probable reply 0x550178. Probably answered by 25886. Server: Parse the optional identifier and return the compatible global boat leaderboard list; reply association is probable. |
| 16368 | AvatarHomeIdentityReport | C→S | decoded | Handled | client->server, 8-byte body, a raw copy of avatar +0x00/+0x04. Sent once; own-account vs loaded-home identity unresolved. |
| 16389 | FollowPlayer (descriptive) | C→S | decoded | — | Body (decoder 0x231362): LogicLong. Sent after the "add friend" confirm popup (caller 0x42a2b4: `TID_CONFIRM_POPUP_ADD_FRIEND_*`, `TID_MAX_FOLLOWERS`); the LogicLong is presumably the account to follow (Medium). |
| 16449 | GhostAccount | C→S | decoded | — | **Requests an account ghosting operation from either automatic or user-confirmed account-transition paths** (Medium, static). Body: bit-packed bool has_id; if true LogicLong id (two BE32); nullable string (BE32 byte length and UTF-8 bytes, -1 null). Addresses: vtable 0xb1792c; encoder 0x16a37a; ctor 0xea274; senders 0x12953c and 0x6f05a2. Server: Parse the optional ID and string, but do not assume permanent deletion without further evidence. |
| 16487 | LikeFarm (descriptive) | C→S | decoded | — | Body (decoder 0x23056a): LogicLong. Caller 0x3bfc50 references `TID_FARM_LIKED_SHORT` / `TID_FARM_ALREADY_LIKED_SHORT`; the LogicLong is presumably the liked farm's account id (Medium). |
| 16560 | — | C→S | decoded | — | Purpose not established (static). Body: BE32 signed length + opaque bytes (-1 = null). Sent by WVSCIDManager slot +0x30 (0xcd9d4) with bytes from the manager (+0x58/+0x64) when window 106 (Town Visitor Requests board, `TID_TOWN_REQUEST_BOARD_TITLE`) is entered (arm 0x3d5dc0). |
| 16627 | — | C→S | decoded | — | Body: empty. **The client never sends it** (Medium-High, static): no code outside the message factory constructs it (vtable 0xb17908; encoder 0x3ebf7e; decoder 0xe5f70; ctor 0xe04c2; factory call 0x3f637c). |
| 16707 | — | C→S | decoded | — | Body: VInt unknown (variable width). **The client never sends it** (Medium-High, static): no code outside the message factory constructs it (vtable 0xb485dc; ctor 0x545236; encoder 0x3180c0; getter 0x2d7c02). |
| 16843 | VerifyBillingReceiptMessage | C→S | decoded | — | Body (decoder 0x6783a8): 4× string, object(0xc32e0), object(0x42b5c0), object(0x2fc970), object(0x5f2da0), BE32, object(0x5f2da0), BE32. Purpose not established (static scan). Client class name `VerifyBillingReceiptMessage`, from the log string in its decoder (High). |
| 16858 | Unfollow | C→S | decoded | — | Friend Book "Unfollow" / "Stop following?" confirm. Body: LogicLong id of the followed player. No reply expected. |
| 16986 | — | C→S | decoded | Handled | Mode-entry notification for mode 5 (ModeManager). Handler not yet added. |
| 16990 | UnlockAccountMessage | C→S | decoded | — | Body (decoder 0x189b24): 2× string, LogicLong, string. Purpose not established (static scan). Client class name `UnlockAccountMessage`, from the log string in its decoder (High). |
| 17096 | LeaveNeighborhood (descriptive) | C→S | decoded | Handled | Empty body. Static analysis identifies the neighborhood leave action in dialog dispatcher 0x4b32c0 (states 5 and 7). The server should clear membership through command 135 in 28430 and notify remaining members. See [Neighborhoods](neighborhoods.md). Server: Persists leave, transfers leadership when needed and sends membership-clear command. See [Neighborhoods](neighborhoods.md). |
| 17263 | FriendBookRefresh (descriptive) | C→S | empty decoder | — | Fieldless. Built by helper 0x11517c (ctor 0x37e2ae with a constant argument, then send 0x34f4e6). That helper is called from 0x62a5bc, a method of the Friend Book "Requests" tab class (its vtable 0xb30e38 also holds `FriendBookGUIRequests::friendListUpdated`), and from 0x5f8936, a method of a sibling Friend Book tab class (vtable 0xb417fc). So the client sends it when a Friend Book tab is opened or refreshed, presumably to ask for the friend / friend-request list (Medium). A second path (0xb0d70) sends it after three state checks (0x4eb92a, 0x4bac44, 0x4b71e0) whose meaning is not established. Captured 9 times with an empty body, sometimes three times within 10 s, which fits tab switching. The reply is not identified; FriendListReply (26656) is the likely candidate. |
| 17274 | OptionalIds | C→S | decoded | — | phase-4 request with two optional int64s. Its send path has no caller in this build; answered by 20062. |
| 17337 | — | C→S | decoded | — | Purpose not established (static). Body: BE32 signed length + opaque bytes (-1 null). Sent by callback 0x3e9fea, which the LoginOk (29501) handler installs into global 0xee6b44 (0x55327b). The only caller of the callback is 0x2b9580 (vtable 0xb47d54 slot +0x24). The payload source is unknown. |
| 17462 | NewsInboxRequest (descriptive) | C→S | empty decoder | — | Fieldless. Sent once per session when the news inbox window is built (`InboxWindow`, `new_inbox`, `TID_SETTINGS_TAB_NEWS`): 0x50ffac checks a sent-once flag at +0x246 of a global, constructs the message (ctor 0x339ba2) and sends it with 0x34f4e6, then sets the flag. Presumably asks the server for news entries; the reply is not identified (Medium). |
| 17534 | — | C→S | empty decoder | Handled | Mode-entry notification for mode 4 (ModeManager). Handler not yet added. Mode 4 is the Fishing area (see 22852), so this is sent on entering the fishing lake. |
| 17556 | — | C→S | decoded | — | Body: one LogicLong at msg+0x34 (encoder 0x5d7270, decoder 0x1945cc). **The client never sends it**: the vtable is referenced only by its ctor 0x570552, and that ctor's only caller is the message factory 0x3f5942 (create-by-type, used for incoming messages). The type id appears only in the getter and the factory compare chain. The receive dispatcher drops server-sent messages in the C→S band, so sending it to the client does nothing either. Probably a class from the message library the client shares with the server. No server handling needed (High, static). |
| 17776 | — | C→S | empty decoder | — | Fieldless (encoder 0x333aa0 and decoder 0x615010 are bare `ret`). **The client never sends it**: ctor 0x480922 is called only from the message factory 0x3f5942. No other code references the vtable, and the type id appears nowhere else. No server handling needed (High, static). |
| 17887 | BoatLeaderboardFriendTabRequest | C→S | decoded | — | **Boat leaderboard, friends-tab request** (Medium-High). Encoder 0x587876: VInt count (capped at 50000), the friend account ids (LogicLong), then an optional LogicLong (bool present + value). Sender 0xd31c6 walks the friend manager (0x4b8df2, count 0xdd652), skips entries for which 0x2cf242 is true, and appends each account id (0x681610). The optional id is the account id of the tab's owner avatar (`[tab+0x20]`), i.e. the player. It was 0 in the capture, which matches the zero player id the server sends in the home messages. **When**: tab select 0x591da8, called from the Leaderboards window 0xb0174 (`Leaderboards`, `Tab%d`), sets the tab to waiting and sends at once if the connection is logged in (`[conn+0x220] == 2`) and the friend manager is idle. Otherwise it marks the request pending, and the tab tick 0x3877e8 retries every frame. If no list arrives within int `[cfg+0xe0]` seconds (default 30.0 when the config is missing), the tab switches to state 3, which is probably its error/empty display. The probable reply is 23917 (`boat_friends`). The server decodes this message and does not reply. Captured once (14:43:11): `03` + the server's three development friend ids (see 14690) + `01` + LogicLong 0. |
| 17914 | — | C→S | empty decoder | — | Fieldless (encoder 0x333aa0 and decoder 0x615010 are bare `ret`). **The client never sends it**: ctor 0x31936e is called only from the message factory 0x3f5942. No other code references the vtable, and the type id appears nowhere else. No server handling needed (High, static). |
| 17920 | Block | C→S | decoded | — | Friend Book "Block" button (may also be sent from other player popups). Body: LogicLong id of the blocked player. No reply expected. |
| 17970 | FacebookLikesCountRequest | C→S | decoded | — | **Asks the server for the own player's Facebook likes count (stat TotalLikes, shown as 'Likes Count:' in the Facebook-gated row of the profile statistics UI), sent only while that row's value is still unknown (-1)** (Medium, static). Body: LogicLong ownPlayerId; bool flag (flag = 0x5f104a // 0x2b6248 // 0x113642, short-circuit OR). Addresses: encoder 0x44b2f8; decoder 0x2f783e; sender 0x628f56 (UI+0xf0==-1 branch 0x628f73, send 0x62903e); caller 0x16f2c6 in stats UI 0x16efa8 (Facebook row: plugin 0x21e9e4 'Facebook' at 0x16f22b, label from config+0x508 at 0x16f270); TotalLikes key at 0x64f9b6 store +0x508 (TotalFollowers +0x504); LogicClientAvatar::decode 0x446a4c writes +0x508 at 0x446a88. Server: Reply with the own player's TotalLikes value; the S->C reply type is not yet identified, so do not guess a reply type until it is. |
| 18132 | RequestJoinNeighborhoodMessage | C→S | decoded | Handled | Body (decoder 0x461ee4): LogicLong, string. Caller 0x181cd6 builds the default text `TID_NEIGHBORHOOD_REQUEST_TO_JOIN_DEFAULT_MESSAGE` with `<NEIGHBORHOOD>`; the LogicLong is presumably the neighbourhood id and the string the request message (Medium). The proposed acknowledgment is empty message 24315; the leaders receive a join request entry via 27171. Client class name `RequestJoinNeighborhoodMessage`, from the log string in its decoder (High). Server: Persists join request and sends 24315 or 20162; authorized members receive a stream entry. See [Neighborhoods](neighborhoods.md). |
| 18167 | DiscardNeighborhoodTaskType1 | C→S | decoded | — | **Confirming the discard of a type-1 neighbourhood task (discard popup 0x65d44c, handler 0x625ea2) sends two ids and a task value; the other task types send 12771** (Medium, static). Body: LogicLong source_id (8 bytes, two BE32); LogicLong second_id (8 bytes, two BE32); VInt task_value. Addresses: vtable 0xb28144; encode 0x16e5fa; decode 0x69ff0c; popup 0x65d44c; handler 0x625ea2; sender 0x2ce15e. Server: Validate IDs, task and permission before handling the discard; investigate response. |
| 18322 | — | C→S | empty decoder | — | Body: empty (0 bytes). **The client never sends it** (Medium-High, static): no code outside the message factory constructs it (vtable 0xb47c10; encoder 0x333aa0; decoder 0x615010; ctor 0x672096; factory call 0x3f5cd0). |
| 18485 | VisitPlayer | C→S | decoded | Handled | client->server visit request for mode 2. VInt selector, then BE64 target account id. |
| 18569 | — | C→S | decoded | — | Purpose not established (static). Body: byte array A (BE32 len + bytes, -1 null) then byte array B (same). Sent by WVSCIDManager slot +0x20 (0x431bf2); no caller found. A candidate is 0x3fd5f0, which uses account-binding token strings. |
| 18785 | AskForAddableFriendsMessage | C→S | decoded | — | Body (decoder 0x389efa): VInt, object(0x815e30), string, object(0x7278a6), VInt, object(0x815e30), string, object(0x7278a6). Purpose not established (static scan). Client class name `AskForAddableFriendsMessage`, from the log string in its decoder (High). |
| 19080 | ChangeAccountSettingsMessage | C→S | decoded | — | Client->server push-notification registration (push token). Sent only at level >= 5 (MinLevelForPushNotification in game_config.csv). Client class name `ChangeAccountSettingsMessage`, from the log string in its decoder (High). |
| 19126 | BindFacebookAccountMessage | C→S | decoded | — | Body (decoder 0x715a8e): 2× string, bool. Purpose not established (static scan). Client class name `BindFacebookAccountMessage`, from the log string in its decoder (High). |
| 19214 | — | C→S | empty decoder | Handled | Mode-entry notification for mode 6 (ModeManager). Handler not yet added. |
| 19249 | SetReceiveFriendRequests | C→S | decoded | — | **The friend-book receive-requests switch sends its new on/off setting with an ID** (Medium, static). Body: LogicLong id (8 bytes, two BE32); bit-packed bool enabled (1 bit, stored in a byte). Addresses: vtable 0xb15264; encoder 0xfeb8e; decoder 0x1da822; UI ctor 0x5236bc; click 0x6d7b7e; sender 0x49aae6. Answered by 20227. Server: Validate the ID and persist the receive-requests preference; investigate state synchronization. |
| 19336 | PhaseFourPing | C→S | decoded | Handled | fieldless phase-4 ping, sent while world+0x234 != 2. Answered by 22151. |
| 19440 | AnalyticEventMessage | C→S | decoded | — | **Reports an analytics event and its JSON properties, including but not limited to ad-status events** (High, static). Body: string eventType (BE32 length + UTF-8); string JSON (BE32 length + UTF-8). Addresses: vtable 0xb348bc; encoder 0x3c342a; object encoder 0x1111b8; setter and class string 0x2b196a; validation 0x5fa604; sender 0x3f347e. Server: Decode and optionally log or ignore the analytics report. |
| 19445 | — | C→S | decoded | — | Purpose not established (static). Body: bool hasId (bit-packed, always 1 on the wire); LogicLong id (only if hasId) = clone of Derby-object G+0x60 or G+0x68, or a manager-derived id (0x6bea5e / 0x1691d2). Sender 0x301c4c always sets hasId and sets pending state 11 on its manager. The id is manager +0x60 or +0x68, chosen by two UI flags. The caller is the Derby "not in league" screen (0x43bf6c, `TID_DERBY_NOT_IN_LEAGUE_MESSAGE`). |
| 19446 | — | C→S | decoded | — | Body: bool hasId (bit-packed); if true LogicLong id (two BE32). **The client never sends it** (Medium-High, static): no code outside the message factory constructs it (vtable 0xb23f84; encoder 0x35c3b2; decoder 0x4891ea; constructors 0x58fa30 and 0x68c5d8; factory call 0x3f74cc). |
| 19471 | FriendTagSearch | C→S | decoded | — | **Friend Book: user types '#tag' in the SearchField and the client sends the parsed player id to look up that player** (Medium, static). Body: LogicLong accountId (parsed from the '#tag' text). Addresses: sender 0x472564; caller 0x3efa0d in text commit 0x3ef946 (prefix '#' at 0x3ef9bf); Friend Book builder 0x2aa2be (SearchField 0x2aa383, '#' 0x2aa498, ButtonSearch 0x2aa4c2, TID_FRIEND_BOOK_SEARCH_BUTTON 0x2aa501, TID_FRIEND_BOOK_YOUR_TAG 0x2aa5de, PlayerTag 0x2aa658); UI vtable 0xb30e40 slot0 0x324f58. Server: Resolve the tag to the player and return the player's friend-book entry (reply type not yet traced). |
| 19543 | UnhideFriend | C→S | decoded | — | **Requests unhiding the selected friend from the friend-book UI** (High, static). Body: LogicLong friend ID (two BE32 words). Addresses: vtable 0xb3a1f0; encoder 0x59e6b2; unhide button 0x1ef7da; handler 0x54a621; sender 0x310cb2. Server: Validate the friend ID and process the unhide request; response and persistence details remain unverified. |
| 19597 | BindGoogleServiceAccountMessage | C→S | decoded | — | Body (decoder 0x595c78): 2× string, bool. Sent by a `sendBindAccountMessage` (caller 0x4aa284) with the same "id is empty"/"token is empty" checks and the same layout as 11282; an account-binding request for another platform (Medium; which platform not established). Client class name `BindGoogleServiceAccountMessage`, from the log string in its decoder (High). |
| 19611 | — | C→S | decoded | — | Body: empty. **The client never sends it** (Medium-High, static): no code outside the message factory constructs it (vtable 0xb291a0; encoder 0x2b8d1e; ctors 0x5083b4, 0x53475e; factory call 0x3f7f9d). |
| 19797 | EditPetNameMessage | C→S | decoded | — | Body (decoder 0xf9b1a): string, BE32. Purpose not established (static scan). Client class name `EditPetNameMessage`, from the log string in its decoder (High). |
| 19838 | FriendListRequest | C→S | decoded | Handled | empty client->server request. Sent once when the friend state is 'none'; the reply is 26656. |
| 20000 | — | Connection layer | decoded | — | Purpose not established (static). Body: BE32 signed length + raw bytes (-1 null). Connection layer: `Messaging::onReceive` (0x3aad40) hands it to the listener at Messaging+0xac (vtable slot +8, call 0x3ab22d) before the game switch. The listener class is unknown. |
| 20062 | OptionalIdsReply | S→C | decoded | Builder only | reply that sets world+0x238=2 and releases the optional 17274 path. Game-switch arm 0x54fb51. |
| 20069 | GamecenterAccountBoundMessage | S→C | decoded | — | **Reports a Game Center account-binding result, with named timeout, authentication mismatch, and token-validation errors** (High, static). Body: VInt result code. Addresses: vtable 0xb0ff68; decoder 0x6d5116; switch 0x54ee0e; handler 0x5507d0; result table 0x861d8c; debug strings 0x55271b. Server: Send only for a verified Game Center account-binding workflow; triggering request remains unknown. |
| 20100 | ServerHello | S→C | decoded | Sent | login step 1 from the server. Verified against the session blob; the client then sends Login (10101). Decoder 0xf1a70. |
| 20103 | StatusNotice | S→C | decoded | Automatic kind 7 on content mismatch; builder for other kinds | server status/error. Handler 0x550839 sets world phase 3 and switches on kind 1–18; kind 9 shows the body's reason text as a custom message (see server-ui.md). This is the first of two factory rows for 20103; this one has a body decoder. Client class name `LoginFailedMessage`, from the log string in its decoder (High). |
| 20103 | StatusNotice | S→C | empty decoder | Builder only | Second factory row for 20103 (empty decoder). Which row the client uses is not established. |
| 20108 | — | S→C | decoded | — | Body: empty (0 bytes). **The client drops it** (High, static): its game-switch case (0x54ee26) jumps straight to the switch exit (0x54e94c). |
| 20162 | NeighborhoodJoinFailed | S→C | decoded | Sent | **Reports a neighborhood join failure and its reason, optionally with a formatting parameter** (Medium, static). Body: VInt parameter (+0x38); VInt reason (+0x34). Addresses: vtable 0xb36b68; decode 0x13a6e6; handler 0x5f746e; tables 0x863974 and 0x85a2e0. Server: Sent on request-to-join failure. See [Neighborhoods](neighborhoods.md). |
| 20214 | AvatarDataMessage | S→C | decoded | — | Body (decoder 0x4887e2): object(0x5f2da0), object(0xc32e0), object(0x2fc970), object(0x42b5c0). Purpose not established (static scan). Client class name `AvatarDataMessage`, from the log string in its decoder (High). |
| 20227 | ReceiveFriendRequestsState | S→C | decoded | — | **Server state push for the local 'receive friend requests' setting: the bool is stored to SoilSocialManager+0xe7, which the Friends Book settings row renders as On/Off; the VInt is stored to hub+0x108 and its meaning is still unknown** (Medium, static). Body: bool flag (msg+0x38); VInt value (msg+0x34). Addresses: decoder 0x5f6296 (bool 0x407af0, VInt 0x46f7b0); handler 0x5341b8 cmp 0x4f03 -> 0x53434f: bool getter 0x5d5214 -> [ecx+0xe7] at 0x53436b, VInt getter 0x3b8226 -> [ecx+0x108] at 0x534365; reader 0x2d2234 (mov al,[eax+0xe7]) called from 0x5237b3 in settings row 0x5236bc (TID_FRIEND_BOOK_RECEIVE_REQUESTS, key ReceiveRequests, On/Off strings 0x174d1e/0x1fbbd1); local setter 0x49aae6 writes [this+0xe7] (0x49ab05) and builds a 0x3c message (LogicLong-like id + bool) sent via 0x250e98 (likely 19249 body, unverified type constant). Reply to 19249. Server: Send the current receive-friend-requests bool when the setting changes or on login, and keep it consistent with the C->S toggle; send the VInt only after its meaning is known (or send 0). |
| 20247 | PlayerFollowerCountResponse | S→C | decoded | — | **Returns a follower-related count for a farm in response to a player-ID request** (Medium, static). Body: LogicLong farm/player ID (8 bytes, two BE32); VInt follower-related count (+0x34). Addresses: vtable 0xb10f98; decoder 0x124304; switch 0x5500e6; case 0x551e15; setter 0x188f40; follower UI 0x4a831e; request 0x71ac22. Reply to 14497. Server: Answer 14497 with the requested ID and actual follower count when known. |
| 20316 | FarmLikeStatusResponse | S→C | decoded | — | **Answers farm-like status request 10993, resolving the HUD like state when both IDs match** (High, static). Body: LogicLong id1; LogicLong id2; bool alreadyLiked. Addresses: vtable 0xb2c2b4; decoder 0x425e82; listener 0x5341c3; effect 0x46aae8; request sender 0x50d73e; click 0x3bfc50. Reply to 10993. Server: Reply to 10993 with the same two IDs and the stored already-liked flag. |
| 20360 | NeighborhoodInvitationFailed | S→C | decoded | Sent | **Reports a neighbourhood invitation failure and displays a reason-specific floater** (High, static). Body: VInt reason. Addresses: vtable 0xb32c70; decoder 0x23bc92; listener 0x5f6f7b; floater table 0x85a2e0. Server: Sent for invitation eligibility failures; reason mapping remains provisional. See [Neighborhoods](neighborhoods.md). |
| 20415 | MaintenanceWarning (descriptive) | S→C | decoded | — | Body (decoder 0x4838a2): BE32. Handled in the game switch (case code at 0x5500fe). Purpose not established (static scan). **Live-tested 2026-11-25:** body `00000001` sent after the farm loaded shows a "Maintenance coming" dialog: "Hey farmers, we're soon going into maintenance! The servers will reboot in 1 minutes and they should be back online in a few more." with an "Oink!" button. The session continued normally. Values 0 and 5 showed the same "1 minutes" text, so the number is not simply minutes; it is **seconds**: `0000012c` (300) showed "in 5 minutes". Small values show at least "1 minutes". |
| 20599 | BoatLeftReset | S→C | decoded | — | **If the LogicLong matches the owner's current boat (owner+0x7fc, owner state +0x14==2), sets that LogicBoat state to 5, clears its shared-crate list (+0x408) and refreshes the HUD** (Medium, static). Body: LogicLong boatId. Addresses: decoder 0x5e508e; arm 0x551049; owner gate 0x6067d8; boat getter 0x52eb60; state setter 0x6f3878; list clear 0x0a96f4; LogicBoat subTick 0x31e758 (state 5 at 0x31e864); LogicBoat init 0xab6d2. Server: Send only for the owner's current boat id while it is in the matching owner state; no reply expected. |
| 20890 | FriendListByKind | S→C | decoded | — | **Delivers a kind-tagged list of friend entries to friend-manager listeners, with kind 3 also updating an internal filtered list** (Medium, static). Body: VInt listKind; VInt count (-1 null; valid 0..100000); count * FriendEntry{LogicLong id; String name; String facebookId; String gamecenterId; VInt field0; VInt field1; VInt field2; VInt field3}. Addresses: vtable 0xb4014c; decoder 0x5854da; FriendEntry 0x0ce10c; listener 0x534281/0x5343c6. Server: Implement only when friend-book list kinds and request pairing are confirmed. |
| 20982 | AvatarStreamEntryFlagUpdate | S→C | decoded | — | **Sets a flag on a matching avatar-stream game-log entry and recalculates the manager count** (Medium, static). Body: LogicLong entry_id (two BE32 words). Addresses: vtable 0xb116b8; decode 0x50d234; listener 0x5f7100; manager 0x39aa9e; flag setter 0x44c958. Server: Only send when the corresponding game-log entry flag should be set; verify its exact meaning first. |
| 21086 | NeighborhoodHudMessage | S→C | decoded | — | **A nonzero value causes a gated neighborhood HUD or popup to receive the message type and value** (Medium, static). Body: VInt value. Addresses: vtable 0xb34220; decode 0x246e68; switch 0x54f542; HUD 0x3a36c6; popup setter 0x4a2ff8. Server: Do not send until the value's feature-specific meaning is validated. |
| 21309 | GamecenterAccountAlreadyBoundMessage | S→C | decoded | — | Game-switch arm 0x54ff26; no behaviour recorded. Client class name `GamecenterAccountAlreadyBoundMessage`, from the log string in its decoder (High). |
| 21395 | FriendMetas | S→C | decoded | — | **Delivers friend metadata for application to matching social and neighborhood records** (Medium, static). Body: VInt count; repeat count { VInt field_a; VInt field_b; LogicLong home_id }; count -1 denotes null. Addresses: vtable 0xb19d24; decode 0x579e0c; item decode 0xea3e2; switch 0x550b95; managers 0x6e75bc and 0x6d451a. Server: Provide verified friend metadata when required; do not fabricate unknown fields. |
| 21404 | FacebookAccountBoundMessage | S→C | decoded | — | **Reports a Facebook account-binding result, with code 0 invoking a client object and codes 1 through 3 logging specific errors** (High, static). Body: VInt result_code. Addresses: vtable 0xb13cb8; decode 0x5968aa; switch 0x54f11a; case 0x550c45; result table 0x861dac; diagnostics 0x552733-0x552754. Server: Send only as the result of supported account binding, with an appropriate result code. |
| 21444 | ReportPlayerOrMessageResult | S→C | decoded | Sent | **Displays one of five outcomes for a player or neighborhood public-message report** (High, static). Body: VInt unknown (+0x38); VInt result (+0x34). Addresses: vtable 0xb2aae4; decoder 0x1e763c; switch 0x54f126; result table 0x861d78; floaters 0x85a2e0. Probable reply to 10520. Server: Sent for validated player and public-notice reports. See [Neighborhoods](neighborhoods.md). |
| 21608 | ChangeHomeNameResponseMessage | S→C | decoded | Handled | Body (decoder 0x1D7F26): one VInt result: 1 success, 0 failure, 2 `BADWORD`. Game-switch arm 0x5503c6. On success the client commits the pending name to avatar +0x10, which lets tutorial step NameFarm (3600017) complete. See "Farm name" above (High for the format, Medium–High for the effect). |
| 21738 | OutOfSyncNotification | S→C | empty decoder | — | **Signals an out-of-sync debugger event and sets a singleton flag** (High, static). Body: empty. Addresses: vtable 0xb29ce0; decoder 0x615010; switch 0x54e9a6; arm 0x550440; flag 0x1bb3ac. Server: Avoid sending during normal operation; reserve for an intentional out-of-sync path. |
| 21817 | FruitTreeRevived | S→C | decoded | — | **Updates an eligible fruit tree on the matching loaded home to revival state with the supplied helper identity** (Medium, static). Body: VInt tree instance id; LogicLong reviver id; LogicLong home or owner id. Addresses: vtable 0xb18134; decoder 0x3a15a8; arm 0x54e9be; lookup 0x6d6f14; revive 0x483d5c. Server: Send only when a matching loaded home and eligible tree should receive a valid revival update. |
| 21823 | — | S→C | decoded | — | Purpose not established (static). Body: VInt count; count x (VInt flagsA; VInt fieldB; LogicLong homeId); count -1 or >10000 = null. For each listed home id, sets a bool on the matching manager record to (flags & mask at 0x86d204) != 0 (arm 0x551666, consumer 0x210130). It uses the same entry decoder as 21395 FriendMetas. |
| 21876 | NeighborhoodEditFailure | S→C | decoded | Sent | **Nonzero neighborhood edit failure codes drive text or description profanity feedback** (Medium, static). Body: VInt resultCode. Addresses: 0xb3839c; 0x211baa; 0x5516c3; 0x36bc56. Server: Code 0 is sent after editing as a provisional acknowledgement; editor response is unverified. See [Neighborhoods](neighborhoods.md). |
| 21895 | NeighborhoodRecommendations | S→C | decoded | Sent | **Provides neighborhood entries to the neighborhood recommendation listing UI** (Medium, static). Body: VInt count (negative = null); count × NeighborhoodFullEntry: VInt; VInt; VInt; bool; string name; LogicLong id; 3 VInts; string; VInt; LogicLong; bool [+ LogicLong]; 3 VInts; 18 VInts; VInt; VInt; VInt; bool [+ LogicLong]; VInt; bool [+ VInt count × 8 VInts]; VInt; BE32-length bytes; VInt; VInt; bool [+ LogicLong]; bool [+ LogicLong]. Addresses: 0xb2182c; 0x5d98ba; 0x1015d4; 0x5f710b; 0x3746da. Server: Sent for default recommendations using non-null lists. See [Neighborhoods](neighborhoods.md). |
| 21901 | RoadsideStandRefill | S→C | decoded | Builder only | Refills a roadside stand on a farm being visited (Medium). Body (decoder 0x490c34): VInt quantity, VInt stand index, VInt total price, VInt item global ID, then an owner ID (BE32 high, BE32 low). The arm (0x54f8ed) rejects the own farm, requires the ID to match the visited owner, grows the stand count if needed, clears the stand, stores item, quantity and price, and calls the stand-updated listener. Sets no buyer. |
| 22011 | FriendRelatedList | S→C | decoded | — | **Updates a social manager with a list of FriendEntry records and a boolean flag** (Medium, static). Body: bool flag; VInt count; count × FriendEntry {LogicLong id; string name; string facebookId; string gamecenterId; 4 × VInt}. Addresses: 0xb34004; 0x6c3e7a; 0xce10c; 0x551ae9; 0x6ff50a. Server: For a verified matching request provide a non-null list and a validated flag. |
| 22151 | PingReply | S→C | decoded | Sent | reply to 19336 that sets world+0x234=2. Game-switch arm 0x54fc84. Client class name `PreviousEventStatusResponseMessage`, from the log string in its decoder (High). |
| 22220 | ChatSilenceNotice (descriptive) | S→C | decoded | — | Body (decoder 0x11be5c): VInt. Handled in the game switch (case code at 0x5509a8). Purpose not established (static scan). **Live-tested 2026-11-25:** body `01` (VInt 1) shows a "Chat alert" dialog: "Other players have reported you for inappropriate comments. You have been silenced in the neighborhood chat." with an "Ok" button. The VInt probably selects the notice kind; other values not yet tested. **Live-tested values:** `00` (VInt 0) showed nothing and the session continued. `02` (VInt 2) crashed the client about 6 s later with a heap-corruption abort (scudo "header corruption" in free), `03` crashed it the same way, so values other than 0 and 1 are not safe to send. Only kind 1 (chat silence) is known. |
| 22242 | SecureConnectionOKMessage | S→C | decoded | — | Body (decoder 0x20134c): 2× string. Purpose not established (static scan). Client class name `SecureConnectionOKMessage`, from the log string in its decoder (High). |
| 22326 | ProductListMessage | S→C | decoded | — | Body (decoder 0x5e2d7a): VInt, object(0x815e30), string, object(0x7278a6). Handled in the game switch (case code at 0x5509df). The case code reaches PurchaseManager JNI calls (`addSku`, `updateDetails`), so it is probably the in-app product/SKU list (Low). Client class name `ProductListMessage`, from the log string in its decoder (High). |
| 22362 | — | S→C | empty decoder | — | Body: empty. **Unhandled in this build** (High, static): the game switch has no case for it and none of the four default listeners (0x5f6f1e, 0x607348, 0x59faa8, 0x534184) accepts it, so the client logs "Unknown message type received" (0xb32b64; 0x615010; 0x1fdb26; 0x3f61b6; 0x55215b). |
| 22533 | NeighborhoodRequestBoardUpdate | S→C | decoded | — | **Delivers the neighbourhood request board's entry list plus a cooldown (an int, kept as a float) to the request-board manager (global 0x39a384), which forwards it to its observers** (Low, static). Body: VInt count (>1000 or negative = null, no entries); count x {LogicLong id; BE32-length bytes; 8 VInt}; VInt value (stored as float at manager+0x18). Addresses: dispatch 0x552101/0x552126 (default tail); handler 0x59faa8 (case 0x5805 -> 0x59faf0); decoder 0x4148a8; entry decoder 0x5b94da; broadcast 0x4ba438; manager global 0x39a384 (VA 0xee9ecc) created 0x3b40da; UI user 0x532e0a, 0x533356 (38fef0). Reply to 29318. Server: Send only when the client's neighbourhood trading screen is open and the entry layout is confirmed live; the float value is unverified. |
| 22542 | UnlockAccountOkMessage | S→C | decoded | — | Game-switch arm 0x54ef00; no behaviour recorded. Client class name `UnlockAccountOkMessage`, from the log string in its decoder (High). |
| 22666 | BoatSharedCrateCompleted | S→C | decoded | — | **Gated by home identity, marks boat LOGIC crate crateIndex completed, creates or updates the shared-crate record with helperId and notifies the manager (listener label boatSharedCrateCompletedByPlayer)** (Low, static). Body: VInt a(+0x40); VInt crateIndex(+0x3c); LogicLong homeId(+0x34); LogicLong helperId(+0x38). Addresses: decoder 0x565bfa; arm 0x551e97; record ctor 0x6e1e44; setter 0x13133e; crate flag 0xa81dc; label ba5364/b77c9c. Reply to 26742. Server: Send only for a boat crate the server has completed via a helper, with a valid non-null helperId; a is not understood, send 0. |
| 22756 | HelperList | S→C | decoded | — | **Installs a FriendEntry list used by the helper bar and marks its request state complete** (Medium, static). Body: VInt count; count FriendEntry records: LogicLong player_id; String name; String facebook_id; String gamecenter_id; VInt a; VInt b; VInt c; VInt d. Addresses: 0xb37618 0x2caa44 0xce10c 0x550212 0x680c92 0x55024b. Reply to 10213. Server: Respond to the probable helper-list request with a non-null correctly encoded list; validate empty-list behavior. |
| 22852 | FishingDataMessage | S→C | decoded | — | Body (decoder 0x5c7530): object(0x3683f2), object(0x42b5c0). Handled in the game switch (case code at 0x55119b). Enters game mode 4, which is the Fishing area. Its body has the same two parts as OwnHomeData 26017 (own-avatar decoder 0x3683f2, then 0x42b5c0), so it is the player's own fishing lake. The client has a `FishingDataMessage` class (Medium–High). The case also clears a flag at +0x245 of a manager object. Each of the home-type messages sets a game-mode number in its game-switch case and jumps to a shared mode switch at 0x551adf: 26017 → 1 (own farm), 29950 → 2 (visit), 28383 → 3 (Greg), 22852 → 4, 28185 → 5, 26650 → 6, 26359 → 7, 28557 → 8. The farm JSON stores the Fishing area under mode 4 and the Town under mode 6 (`r13-home-json-schema.md`). Client class name `FishingDataMessage`, from the log string in its decoder (High). |
| 22879 | SCIDAccountBoundMessage | S→C | decoded | — | Body (decoder 0x19d0a6): BE32, object(0x4f1270). Handled in the game switch (case code at 0x551377). Name from the client's own log string in the case code (0x551377): "SCIDAccountBoundMessage: invalid result code". Supercell ID account-binding result; the case switches on a result code (High for the name). |
| 23066 | RoadsidePurchaseResult | S→C | decoded | Builder only | Roadside purchase result while visiting another farm (Medium). Body (decoder 0x490320): bool + optional buyer ID (BE32 high, BE32 low), bool + optional owner ID, then VInts kind (0–4; 2 rejected), quantity, amount, stand index, unknown, item global ID. The arm (0x54f7b8, jump table 0x861dd4) rejects game mode 1, checks the owner ID and that the visited stand still holds that item and quantity, then sets the buyer on it (kinds 0 and 3, via 0x5bb7d2). Not a way to sell the player's own stands. Earlier label "two optional strings" was wrong: the optional fields are IDs. See [Roadside shop](roadside-shop.md#how-a-stand-becomes-sold). |
| 23173 | RandomFarmVisitList | S→C | decoded | — | **Selects one supplied ID randomly and initiates an OtherHome visit** (Medium, static). Body: VInt count; count LogicLong farm/player IDs; negative count indicates absent list. Addresses: 0xb12608 0x4fcc02 0x1d780a 0x550054 0x551d5b 0x12433a. Server: Send valid nonempty candidate IDs only for the corresponding established visit workflow. |
| 23460 | RecoverLostFarmError | S→C | decoded | — | **Status 4 displays a lost-farm recovery error when the associated UI exists; other statuses are ignored here** (Medium, static). Body: VInt status (+0x34); 4 triggers the known error. Addresses: vtable 0xb18a38; decoder 0x2d05f0; dispatch 0x550060; error text 0x0bdc07. Server: Send status 4 only for a matching recovery failure; investigate request and other statuses. |
| 23549 | HomeSync | S→C | decoded | Sent | reply to 13447 that sets world+0x230=2. Body: three count-prefixed lists plus an int. Game-switch arm 0x550d76. |
| 23591 | FruitTreeReviveStarted | S→C | decoded | — | **Server tells the home owner that a helper has started reviving a dead fruit tree: finds the tree object by its int key (T+0x6c) in the home's tree lists, and if its state word is 1 (ready/dead) sets T+0x64 = reviverId and state 2** (Medium, static). Body: VInt treeKey (+0x3c); LogicLong homeId (+0x34); LogicLong reviverId (+0x38). Addresses: vtable 0xb268ec (enc 0x46d982, dec 0x4bc05a); arm 0x54f3b2 case 0x5c27 (0x54f3a6 cmp edi,0x5c27 in 0x54e9..); 0x6d6f14 tree lookup (int key T+0x6c); 0x3d1aba state predicate; 0x483d5c setter (T+0x62=2, T+0x64/+0x68 = copy of reviver LogicLong); sibling arm 0x54ea69 for 21817; strings FruitTreeRevived, ReviveStart, ReadyTree, LogicOwnerAvatarDebugListener::reviveFruitTreeRequested. Reply to 21817. Server: Only send when the tree is dead/ready to revive and a helper has taken it; the helper id must be a real account id; 21817 (FruitTreeRevived) is the later completion push. |
| 23594 | DerbyTaskLog | S→C | decoded | — | **Populates the neighbourhood derby task-log UI with two sections of entries and two additional scalar values** (High, static). Body: VInt count A (negative=null); A * [LogicLong; BE32-length bytes; VInt; VInt; VInt; VInt]; VInt count B (negative=null); B * [same entry]; VInt; VInt. Addresses: vtable 0xb1217c; decoder 0x1a6db0; entry decoder 0x589f86; handler 0x5505e4; UI 0x2fd81a. Server: Respond with genuine task-log data when its request is identified; avoid inventing entry fields. |
| 23597 | — | S→C | decoded | — | Body: BE32 unknown; bit-packed bool unknown. **The client drops it** (High, static): its game-switch case (0x54ec1d) jumps straight to the switch exit (0x54e94c). |
| 23631 | LayoutNameListMessage | S→C | decoded | — | Generic scene-setup arm (0x54ec35); no behaviour recorded. Client class name `LayoutNameListMessage`, from the log string in its decoder (High). |
| 23698 | AvatarStreamEntryAdded | S→C | decoded | Sent | **Adds one deduplicated neighborhood avatar-stream entry to the game log if its manager exists** (Medium, static). Body: VInt subtype; common base: LogicLong; LogicLong; string; VInt; VInt; bool; bool; subtype 3: LogicLong; string; string; 3 VInts; subtype 4: LogicLong; string; 3 VInts; bool; if true LogicLong; subtype 5: string; LogicLong; string; 3 VInts; subtype 6 or 7: string; LogicLong; string; VInt; 3 VInts. Addresses: 0x4b43b2,0x5bdcbc,0x2f2a0c,0x3530ce,0x5f7003,0x39aace,0x658604. Server: Pushes validated family-A inbox entries to connected accounts. See [Neighborhoods](neighborhoods.md). |
| 23809 | OwnStandSold | S→C | decoded | Builder only | Marks one of the player's own roadside stands as sold (High for the effect, static). Body (decoder 0x4c77ce): VInt stand index, BE32 buyer high, BE32 buyer low. The arm (0x551887) needs game mode 1 (own farm) and a valid stand, then sets the buyer (0x5bb7d2). It does not call the stand-updated listener and carries no item, price or coins; command 31 collects later. Not live-tested. See [Roadside shop](roadside-shop.md#how-a-stand-becomes-sold). |
| 23899 | AvatarInfoResponseMessage | S→C | decoded | — | Body (decoder 0x3786f4): 3× string, LogicLong. Handled in the game switch (case code at 0x551919). Purpose not established (static scan). Client class name `AvatarInfoResponseMessage`, from the log string in its decoder (High). |
| 23917 | BoatFriendsLeaderboard | S→C | decoded | — | **Provides the boat friends leaderboard list to the active game's leaderboard manager** (Medium, static). Body: VInt count (-1 null); repeat count times: 3 VInts; 2 BE32; string; VInt; 2 BE32. Addresses: 0x5f567c,0x40e2ba,0xb4b460,0x16615c,0x60f918,0x6bb7f0,0x54fa95,0x5501f1. Probable reply to 17887. Server: Answer the probable friends-tab request with a valid list including the player's entry when applicable. |
| 23933 | NeighborhoodListMessage | S→C | decoded | Sent | Body (decoder 0x466cd0): VInt count, count × header (decoder 0x1015d4), string. Client class name `NeighborhoodListMessage`, from the log string in its decoder (High). Server: Returns count, header records and an empty trailing string for name search. See [Neighborhoods](neighborhoods.md). |
| 24285 | NeighborhoodMemberDerbyOptStatus | S→C | decoded | — | **A neighbourhood member's next-Derby participation changed** (High for the effect, static). Body (decoder 0x477110): bool optedIn (bit-packed), LogicLong member id `msg+0x34`, LogicLong actor id `msg+0x38` (17 bytes for a fresh stream). The earlier "string/int scalars" reading was wrong. Handled by global listener 0x5f6f1e (arm 0x5f74e2), which passes the three values to every registered neighbourhood screen. The member-list screen (callback 0x3f3760; list variant 1, list loaded) checks that the actor id equals the player's own avatar id, finds the row whose member id matches, stores the bool as the member's next-Derby flag (byte +0x27, separate from the current-Derby flag +0x26) and refreshes the row. It then shows floater `TID_DERBY_LEADER_OPTED_OUT_MEMBER` ("<PARAM> is now opted out from the next Derby") whatever the bool. Probably the server's answer to 10166 and possibly sent to other members; the pairing and the recipient set are not proven (Medium). Server: not needed until neighbourhoods exist. |
| 24315 | NeighborhoodJoinRequestSent | S→C | empty decoder | Sent | **A neighbourhood join request was sent** (High for the effect, static). Fieldless (encoder 0x6d7760 and decoder 0x200ab6 jump to the empty base). Handled by global listener 0x5f6f1e (arm 0x5f7375): shows floater `TID_NEIGHBORHOOD_JOIN_REQUEST_SENT_OK`; if the Neighbourhood window (popup id 0x51) is open, it re-enables that window's second tab control (0x49a62a); if popup id 0x54 is open it calls its vt+0xcc with (3, 0, ""), not traced. It does not make the player a member. Probably the success reply to 18132 RequestJoinNeighborhoodMessage (Medium; no pending state links them). Server: Acknowledges a saved join request. See [Neighborhoods](neighborhoods.md). |
| 24728 | — | S→C | decoded | — | Body (decoder 0x5b90ca): VInt kind, then the kind's own body. Kind is built by the client's NotificationFactory 0x35b9fe (named by its "Unknown notificationType … for NotificationFactory" log; this decoder is its only caller): kinds 1 (vtable 0xb15a9c) and 2 (vtable 0xb384f4) each read one string (BE32 length, -1 = null, max 900000). Any other kind returns null and the decoder then dereferences it, so it would crash the client. **The client does nothing with it** (High, static): the game switch has no case and all four default listeners decline it, so it logs "Unknown message type received: %d" and frees it. Feature and meaning unknown. Server: never send. |
| 24855 | — | S→C | decoded | — | Body (decoder 0x49b44c): 2× VInt (`msg+0x34`, `msg+0x38`). **The client drops it** (High, static): its game-switch case (0x54fc4f, shared with 24878) jumps straight to the switch's exit (0x54e94c), bypassing the default listeners, and the only pre-switch receive hook is for type 20000. No class-specific reader of its fields was found. Feature and field meanings unknown. Server: never send. |
| 24878 | — | S→C | decoded | — | Body: empty. **The client drops it** (High, static): its game-switch case (0x54fc5b) jumps straight to the switch exit (0x54e94c). |
| 24979 | NeighborhoodPassengerDelivered | S→C | decoded | — | **When the neighbourhood popup is open, calls LogicAvatarChangeListener::passengerDelivered(1) (listener slot +0xdc). 25362 reaches the same callback unconditionally** (Medium, static). Body: VInt unknown; LogicLong unknown (two BE32). Addresses: 0x5cee22,0x54ee4f,0x5508e0,0x360570,0x6759c2,0x55091f,0xb2e134,0x40d914. Server: Emit only for a validated passenger-delivery event. |
| 25045 | — | S→C | decoded | — | Purpose not established (static). Body: LogicLong id; VInt value (id consumed by base decode, only VInt reaches observers). SoilSocialManager (global 0xee9d04) frees the id and passes the VInt to every observer's slot +0x38 (handler 0x534184). The observers are not identified. |
| 25067 | — | S→C | decoded | — | Purpose not established (static). Body: bool present; if present: LogicLong id; string name; string facebookId; string gamecenterId; VInt f0; VInt f4; VInt f1c; VInt f20. SoilSocialManager passes the optional FriendEntry to every observer's slot +0x34. The friend event is not identified. |
| 25282 | AvatarStreamEntryFlagged | S→C | decoded | — | **GameLogManager finds the avatar stream entry by id, sets its +0x18 flag, and recomputes an eligible-entry count** (Medium, static). Body: LogicLong entryId (two BE32). Addresses: vtable 0xb2001c; decoder 0x63756c; dispatch 0x5f6fdd; manager 0x39aa18; setter 0x110344; recount 0x44dcf0. Server: Only send for an existing stream entry once the precise flag semantics are verified. |
| 25362 | PassengerDelivered | S→C | decoded | — | **Calls LogicAvatarChangeListener::passengerDelivered(1) (listener slot +0xdc) without reading its id. 24979 reaches the same callback only while the neighbourhood popup is open** (Medium, static). Body: LogicLong id (two BE32). Addresses: vtable 0xb1d2a4; decoder 0x66e74a; switch 0x550160, 0x5508fd; debug vtable 0xb2e134+0xdc; listener 0x40d914. Server: Send only for a verified passenger delivery and do not rely on the client using the id. |
| 25491 | EntityBatch | S→C | decoded | Builder only | count-capped list of 148-byte entities plus ints; the best farm-grid shape. Handled on the listener path (0x607348), not the game switch. Client class name `LeagueMemberListMessage`, from the log string in its decoder (High). |
| 25492 | — | S→C | decoded | — | Body: VInt scalar; VInt count (unsigned 0..1000 accepted, otherwise null); repeat count times {three times [bool and, if true, LogicLong]; bytes; bool and, if true, three VInts; LogicLong; VInt; VInt}. **Unhandled in this build** (High, static): the game switch has no case for it and none of the four default listeners (0x5f6f1e, 0x607348, 0x59faa8, 0x534184) accepts it, so the client logs "Unknown message type received" (vtable 0xb2f04c; decode 0x6c8128; entry 0x5adcd6; factory 0x3f721d; default 0x5520c4). |
| 25733 | AvatarStreamPostResult | S→C | decoded | Sent | **Reports an avatar stream posting result, adding an entry on zero or displaying a neighborhood public-message-limit warning for result 1** (Medium, static). Body: VInt result; bool entry-present; if true VInt subtype and subtype-specific AvatarStreamEntry body. Addresses: vtable 0xb19a3c; decode 0x6719b2; listener 0x5f6fe8; manager 0x39aae4; warning 0x2c3046. Server: Reports public notice posting results. See [Neighborhoods](neighborhoods.md). |
| 25886 | BoatGlobalLeaderboard | S→C | decoded | — | **Updates the global boat leaderboard ranking list** (Medium, static). Body: VInt count (negative=null); repeat count times VInt a; VInt b; VInt c; BE32 id1_hi; BE32 id1_lo; string; VInt d; BE32 id2_hi; BE32 id2_lo. Addresses: vtable 0xb2aa0c; decode 0x534b22; entry 0x16615c/0x60f918; switch 0x55016c; setList call 0x5501f1. Probable reply to 16063. Server: Answer the probable global boat leaderboard request with a valid ranking list. |
| 25892 | OtherDeviceConnected | S→C | decoded | Builder only | server disconnect. Body: BE32 reason only. Reason 1 = another device is connecting (live-tested). Other reasons log on the client but are not acted upon. |
| 25985 | MailList | S→C | decoded | — | Mailbox entries: VInt count, then MailEntry objects (decoder 0x1a4e7c) with custom subject and custom body strings. Sent unprompted after login: no visible effect (live-tested). Client handler not found. See server-ui.md. |
| 26008 | NewsInboxEntries | S→C | decoded | — | **Replaces the cached list of news inbox entries and refreshes the open inbox UI** (Medium, static). Body: VInt count (negative=null); repeat count times seven BE32-length byte arrays and one BE32 integer. Addresses: vtable 0xb462c4; decoder 0x4ecb50; entry 0x41d182; switch 0x54f598/0x55114a; UI 0x459528/0x2e83da. Probable reply to 17462. Server: Answer the probable news inbox request with properly encoded entries or an empty list. |
| 26017 | OwnHomeData | S→C | decoded | Sent | own farm/home payload. Game-switch arm 0x54f5b0. Certain all-zero body lengths crash the client in this arm. Client class name `OwnHomeDataMessage`, from the log string in its decoder (High). |
| 26204 | — | S→C | decoded | — | Body: VInt unknown. **Unhandled in this build** (High, static): the game switch has no case for it and none of the four default listeners (0x5f6f1e, 0x607348, 0x59faa8, 0x534184) accepts it, so the client logs "Unknown message type received" (decoder 0x570822; default 0x5520c4; listeners 0x5f6f1e 0x607348 0x59faa8 0x534184; unknown 0x55215b). |
| 26279 | AvatarStreamMessage | S→C | decoded | Sent | News stream: count, then entries of type 3–7 (all neighbourhood entries; most carry raw message text and a neighbourhood name). See server-ui.md. Server: Delivers stored neighborhood inbox entries on login. See [Neighborhoods](neighborhoods.md). |
| 26306 | ManagerEvent | S→C | decoded | — | body is a single string key (not displayed text), routed to global manager 0x1990c2. Best farm-state candidate so far. |
| 26339 | — | S→C | decoded | — | Body: LogicLong unknown (two BE32 words). **The client drops it** (High, static): its game-switch case (0x550043) jumps straight to the switch exit (0x54e94c). |
| 26359 | OtherTrainStationDataMessage | S→C | decoded | — | Body (decoder 0x58e390): object(0x6db62c), object(0x42b5c0). Handled in the game switch (case code at 0x550ca6). Enters game mode 7, the "other player" counterpart of TrainStationDataMessage 26650 (mode 6, the Town). Same two parts as OtherHomeData 29950 (other-avatar decoder 0x6db62c, then 0x42b5c0). The client has an `OtherTrainStationDataMessage` class (Medium). See 22852 for the mode numbers. Client class name `OtherTrainStationDataMessage`, from the log string in its decoder (High). |
| 26513 | NewsInboxBadgeCount | S→C | decoded | — | **Sets the manager count used for the news inbox badge and resets the request flag when positive** (Medium, static). Body: VInt inbox badge count. Addresses: decoder 0xb9ba2; switch 0x54f186; handler 0x550d46; badge 0x5b9408 0x4e146a; request 0x5100af. Probable reply to 17462. Server: Respond with an appropriate news inbox badge count, subject to integration testing. |
| 26650 | TrainStationDataMessage | S→C | decoded | — | TrainStationDataMessage: train station data. Decoder 0x545268. Game-switch arm 0x54f19e. Enters game mode 6 (the Town; see 22852). |
| 26656 | FriendListReply | S→C | decoded | Sent | friend list of FriendEntry records. An empty list is body 00. Game- switch arm 0x5504bf. |
| 26697 | SetUnbotifyEnabled | S→C | decoded | — | **Forwards a server-provided boolean to the Unbotify Java manager enable method** (Medium, static). Body: bool enabled (bit-packed). Addresses: decoder 0x9b7f8; switch 0x54eaf1; arm 0x5505d3; JNI 0x367c40. Server: Send only when intentionally controlling the Unbotify integration. |
| 26742 | NotifyOnBoatHelpRequestedMessage | S→C | decoded | — | **Owner's boat crate crateIndex is shared: creates the shared-crate record {crateIndex, b} if absent; if already present logs 'crate is already shared' and refreshes UI** (High, static). Body: VInt crateIndex(+0x38); VInt b(+0x3c); VInt c(+0x40, unread in arm); VInt d(+0x44, unread in arm); LogicLong homeId(+0x34). Addresses: decoder 0x1151ca; arm 0x54eb09; create 0x5535a4; already-shared block 0x553855 (only reached from 0x54ebcc); lookup 0x2f8e0a; 0x1ef4dc. Server: Send only when the server accepts a crate share for that owner; do not resend for an already shared crate. |
| 26837 | RoadsideStandSold | S→C | decoded | Sent | Marks a roadside stand as sold and redraws it (High for the effect, static). Body (decoder 0x2c9f50): VInt stand index, BE32 buyer high, BE32 buyer low, BE32 seller high, BE32 seller low. The arm (0x5516fb) requires seller = current owner and buyer ≠ owner; outside mode 1 it first grows the stand count to cover the index (0x12754e). Then it sets the buyer (0x5bb7d2) and calls the stand-updated listener. **Live-tested 2026-11-25:** body `01` + ID (0,9) twice produced no visible change; buyer and seller were equal, which the arm rejects. See [Roadside shop](roadside-shop.md#how-a-stand-becomes-sold). |
| 26950 | AvatarStreamEntryUpdate | S→C | decoded | — | **Single-entry upsert: the arm builds one stream-entry object from the subtype and inserts/replaces it in the list manager at global 0x39b80c via 0x4ce57e(manager, obj, 1, 1); no scene switch. Entries of type 4 with flags trigger 0x2b8c16/0x6b88a2 side effects** (Low, static). Body: VInt subtype; polymorphic AvatarStreamEntry subtype object (decode via vtable +0x0c; subtype class from factory 0x42b710 for subtypes 2..10). Addresses: decoder 0x614fba (VInt -> factory 0x42b710 -> vtable +0xc); encoder 0x5ce5a4; arm 0x55180f (manager global 0x39b80c, upsert 0x4ce57e at 0x55187d); factory switch 0x42b718 (jump table 0x42b72b). Server: Send a single stream entry with the subtype and its object payload once subtype layouts are mapped; the upsert semantics (replace by key) are as the code shows. |
| 26968 | NeighborhoodFullUpdate | S→C | decoded | Sent | **Provides full neighborhood data to registered listeners and conditionally updates retained header state** (Medium, static). Body: NeighborhoodFullEntry: string; NeighborhoodHeaderEntry (22 wire items); VInt memberCount; memberCount * NeighborhoodMemberEntry; VInt extraCount; extraCount * VInt. Addresses: 0xb1c400 0x5ca2b4 0x56d0e6 0x1015d4 0x2c888e 0x5f71b4 0x5f7218. Server: Sent on membership updates, login, and group refresh. See [Neighborhoods](neighborhoods.md). |
| 26973 | NeighborhoodOnlineCount | S→C | decoded | Sent | **Current number of online neighbours; stored on the global HUD/neighbourhood object (+0x48) and shown in the Neighborhood chat header as '<ONLINE> of <MAX> neighbors online' (TID_NEIGHBORHOOD_ONLINE_MEMBER_COUNT)** (Medium, static). Body: VInt onlineCount. Addresses: arm 0x5f74d7/0x5f74da (case 0x695d in 0x5f6f1e); caller 0x5520c4-0x5520dc (this=[ebx+0x397534]); object ctor 0x60bee3; reader 0x484b88 (0x484be4 load, 0x484bf5 read +0x48); decoder 0x1b349a; texts.csv line 4783. Server: Sent when online membership or connection state changes. See [Neighborhoods](neighborhoods.md). |
| 27066 | AmazonAccountAlreadyBoundMessage | S→C | decoded | — | Body (decoder 0x4d7954): VInt, string, bool, LogicLong, string, object(0x20cb3c), object(0x446a4c). Purpose not established (static scan). Client class name `AmazonAccountAlreadyBoundMessage`, from the log string in its decoder (High). |
| 27105 | ReceiptVerificationMessage | S→C | decoded | — | Varint plus a named field with default 900000 ms. Minimal arm: one call (0x67aae6). Client class name `ReceiptVerificationMessage`, from the log string in its decoder (High). |
| 27171 | NeighborhoodStreamEntries | S→C | decoded | Sent | **Adds deduplicated neighborhood stream entries to the game log** (Medium, static). Body: VInt count (negative = null); count × { VInt subtype; StreamEntry base: VInt, VInt, bool, bool, LogicLong, LogicLong, string, VInt, VInt, VInt; subtype suffix: 2 chat: string; 3 join request: string, string, VInt; 4 event: VInt, LogicLong, string, VInt; 5: VInt; 6: VInt, LogicLong, VInt, VInt; 7: 3 VInts; 8 notification: string, string, 3 VInts; 9: VInt; 10: VInt }. Addresses: 0xb19368,0x325134,0x3cdcfc,0x42b710,0x38d8bc,0x5f70f0,0x39aa5f,0x2a68b8. Server: Delivers history and live chat/events with viewer-specific seen flags. See [Neighborhoods](neighborhoods.md). |
| 27458 | SCIDLogoutAllDevicesResultMessage | S→C | decoded | — | Body (decoder 0x5a0b56): VInt. Handled in the game switch (case code at 0x551b33). Name from the log string in the case code (0x551b33): "SCIDLogoutAllDevicesResultMessage: invalid result code". Result of a Supercell ID "log out all devices" request (High for the name). |
| 27466 | — | S→C | decoded | — | Purpose not established (static). Body: VInt resultOrKind; VInt value. Listener 0x607348 (global 0x3971dc): kind 1 with value > 0 shows a number floater (0x6e3c00, category 0x54) and stores the value at +0x50; otherwise observer slot +0x18 is called. |
| 27491 | NotifyVisitorsOnBoatHelpReceivedMessage | S→C | decoded | — | **A neighbour helper finished the owner's shared boat crate crateIndex: the existing shared-crate record gets helperId, the LOGIC crate is flagged completed and the manager is notified** (High, static). Body: VInt a(+0x40, unused on success path); VInt crateIndex(+0x3c); LogicLong helperId(+0x38); LogicLong homeId(+0x34). Addresses: decoder 0x611d80; arm 0x54fdc6; labels 0xb76eba 0xbccdfd 0xba59ea (only reached from this arm); helper 0x1faa06. Reply to 26742. Server: Send only after the server has created a shared-crate record for that crateIndex (26742); never for a crate without a record. |
| 27508 | PickUpPassengerResponseMessage | S→C | decoded | — | **Reports a passenger-pickup outcome; code 1 displays an already-picked warning** (High, static). Body: bool hasIdA; if true LogicLong idA; bool hasIdB; if true LogicLong idB; VInt value; VInt responseCode. Addresses: 0xb3b0a4,0x4f671a,0x6e9cd4,0x54efe9,0x550a61,0x5536b0,0x5536e8,0xbadac3. Server: Send only for a verified passenger pickup, after confirming the ID and value meanings. |
| 27554 | AvatarStreamEntries | S→C | decoded | — | **Server pushes a batch of neighbourhood/news stream entries (AvatarStreamMessage family: join/kick/promote/derby/help events) that the client merges into GameLogManager's stream list** (Medium, static). Body: VInt count (-1 = null); count x { VInt subtype; AvatarStreamEntry body: LogicLong, LogicLong, string, VInt, VInt, bool, bool, then subtype-specific tail (factory 0x42b710 by subtype, decode via +0x0c) }. Addresses: vtable 0xb47d54; enc 0x1e5430; dec 0x1a4258 (count 0x1a427d, subtype 0x1a42dc, factory 0x42b710, entry dec +0x0c 0x1a4315, error 'Invalid stream entry type: %d' 0x1a4336); type getter 0xff606 (mov eax,0x6ba2); switch 0x54eff5 -> 0x550b21 (getter 0x54d9a4, per-entry 0x4ce57e upsert); GameLogManager strings 0x5f7344/0x5f734c. Server: Do not send until the subtype tails are enumerated; if implemented, send a list of valid subtype-encoded AvatarStreamEntry objects. |
| 27626 | FacebookAccountAlreadyBoundMessage | S→C | decoded | — | Game-switch arm 0x54f00d; no behaviour recorded. Client class name `FacebookAccountAlreadyBoundMessage`, from the log string in its decoder (High). |
| 27996 | HomeEntityUpdate | S→C | decoded | — | **Server sends one home/farm entity update: the client finds the existing entity in the home entity list by identity and replaces it (or removes it when absent), then notifies listeners** (Medium, static). Body: VInt a (msg+0x38); VInt b (msg+0x3c); VInt marker (-1 = absent, 1 = present); if marker==1: HomeEntity (148-byte element, same as 25491 element: decoder 0x666052, ctor 0x5e3eea) at msg+0x34. Addresses: vtable 0xb1e4a4; enc 0x4a93d4; dec 0x5615d4 (VInt 0x5615f9/0x561604/0x56160f, object alloc 0x561644 size 0x94, ctor 0x5e3eea, element decode 0x666052 at 0x56165d); type getter 0x2d6caa (mov eax,0x6d5c); dispatcher 0x607348 arm 0x60738e..0x607b87 (identity match = +0x24 and +0x00 of entity, 0x607410..0x607459, replace 0x607abd); dispatcher called 0x552101 via default tail 0x5520c4 (listener B global 0x3971dc). Reply to 25491. Server: Do not send until the a/b meanings and the add/remove path are confirmed; partner is the batch of the same entity list (25491). |
| 28004 | HelpWithBoatOrderResponseMessage | S→C | decoded | — | Body (decoder 0x6d10d8): 2× object(0x815ea0), bool, LogicLong, bool, LogicLong, 11× VInt. Handled in the game switch (case code at 0x552082). Name from the log string in the case code (0x552082): "HelpWithBoatOrderResponseMessage RESPONSE_CODE_SERVER_ERROR". Reply to helping fill another player's boat crate (High for the name). |
| 28054 | DynamicAds | S→C | decoded | — | **Server pushes dynamic advertising entries (image/link URLs and pre/post-tap text) plus a second list of six-field entries, to the client's ad/promo manager** (Medium, static). Body: VInt ad_count (-1 = null); ad_count x DynamicAdEntry { VInt, VInt, VInt, bool, string, string, string, string, string } ; VInt other_count (-1 = null); other_count x OtherEntry { VInt, LogicLong, VInt, VInt, VInt, VInt }. Addresses: vtable 0xb35908; enc 0x1f995c; dec 0x5fc984 (ad_count 0x5fc9a5, DynamicAdEntry 0x4e43de with strings 'DynamicAdEntry::decode - image url mobile/image url/link url/pre tap text/post tap text' at 0x4e4433..0x4e452e, other_count 0x5fca3c, OtherEntry decode 0x181b10); type getter 0x48a292 (mov eax,0x6d96); switch 0x550266 -> arm 0x550272 -> manager 0x4b8df2. Server: Only send when implementing dynamic-ad delivery; the OtherEntry list semantics are still open, so send an empty other list (-1 or 0) if needed. |
| 28057 | JoinNeighborhoodResponse | S→C | decoded | Sent | **Reply to a neighbourhood join request: result 1-6 shows a 'JOIN_FAILED' floater (full, not open, already member, level too low, avatar banned, join not allowed until time), result 7 with the full neighbourhood entry shows success; any other code shows generic error 0x2e** (Medium, static). Body: bool present; if present: NeighborhoodFullEntry (decoder 0x56d0e6; debug label 'NeighborhoodFullEntry::decode' at 0x56d103); VInt result (msg+0x34); VInt detail (msg+0x38). Addresses: vtable 0xb39b54; enc 0x0ebbba; dec 0x69bc9a (bool 0x69bcbf, NeighborhoodFullEntry 0x56d0e6, VInts 0x69bcf9/0x69bd04); listener 0x5f6f1e arm 0x5f7422 (cmp 0x6d99) -> 0x5f757a (popup 0x51, result 0x48383a, detached entry 0x162c12, switch 0x5f75bd, table 0x863988); floater ids 2b/2c/41/2a/2d/3e/2e -> TID_NEIGHBORHOOD_JOIN_FAILED_TEXT_{IS_FULL,IS_NOT_OPEN,TARGET_ALREADY_IN_NEIGHBORHOOD,LEVEL_TOO_LOW,AVATAR_BANNED,AVATAR_JOIN_NOT_ALLOWED_UNTIL} (table 0x85a2e0). The proposed reply is to 13902 (direct join); 18132 requests admission and is acknowledged by 24315. Use result 7 + NeighborhoodFullEntry for success, 1..6 for failures (detail carries the time for 6 and an arg for 5). See [Neighborhoods](neighborhoods.md) for wire layouts and flows. Server: Sent on direct joins with success or reason-specific failure. See [Neighborhoods](neighborhoods.md). |
| 28185 | OtherFishingHomeDataMessage | S→C | decoded | — | Body (decoder 0x3be34e): object(0x6db62c), object(0x42b5c0). Handled in the game switch (case code at 0x5513f7). Enters game mode 5. Its body has the same two parts as OtherHomeData 29950 (other-avatar decoder 0x6db62c, then 0x42b5c0), so it is another player's fishing lake; the client has an `OtherFishingHomeDataMessage` class (Medium). See 22852 for the mode numbers. Client class name `OtherFishingHomeDataMessage`, from the log string in its decoder (High). |
| 28328 | MailListUpdate | S→C | decoded | — | **Delivers mail entries into the client's mail manager and refreshes an open popup** (Medium, static). Body: VInt count (negative = null); count × MailEntry: VInt; VInt; 64-bit; string sender name; 5 VInts; string subject; string body; VInt; string Facebook id; string Game Center id; 6 VInts; string custom subject; string custom body; 2 VInts; BE32-length bytes ×2. Addresses: 0xb1a6e0; decode 0x32fa5a; entry decode 0x1a4e7c; handler 0x551497; append 0x43a3d8. Server: Use only in a verified mail-list flow; send a non-null list. |
| 28383 | AiHomeData | S→C | decoded | Sent | AIHomeData: visited AI farm ('Greg's Farm') payload. Shares the 26017 body layout. Decoder 0xc1516, arm 0x54f836. |
| 28430 | ServerCommand | S→C | decoded | Sent | One command (VInt type, fields, tick) that the client executes as a player action and echoes in an immediate 11292. The client's normal checks still apply. Live-tested with command 10. See [Server-injected commands](server-commands.md). Server: Sends membership commands 134/135 to connected accounts; other commands can be injected through configured replies. See [Neighborhoods](neighborhoods.md). |
| 28439 | ReturnToHomeMode | S→C | decoded | — | **Triggers a mode-manager transition, selecting mode 3 for selector 1 and mode 1 otherwise** (Medium, static). Body: VInt mode selector. Addresses: 0xb11d48; decode 0x4ba850; handler 0x5500c6; mode transition 0x245180; mode manager 0x12433a. Server: Send only in a verified corresponding mode transition. |
| 28557 | AITownDataMessage | S→C | decoded | — | Body (decoder 0x360adc): object(0x3683f2), object(0x42b5c0). Handled in the game switch (case code at 0x550eb1). Enters game mode 8. Same two parts as OwnHomeData 26017 (own-avatar decoder 0x3683f2, then 0x42b5c0), so it is another area of the player's own game. Its decoder names it AITownDataMessage, so mode 8 is Greg's (AI) town. See 22852 for the mode numbers. Client class name `AITownDataMessage`, from the log string in its decoder (High). |
| 28630 | NeighborhoodInvitationSent | S→C | decoded | Sent | **Acknowledges a successful neighborhood invitation and displays Invitation sent when the HUD exists** (High, static). Body: empty. Addresses: 0xb14918; decode 0x6ba2fa; handler 0x5f742d; floater table 0x85a3a8; text 0x2224e6. Server: Acknowledges a saved invitation. See [Neighborhoods](neighborhoods.md). |
| 28708 | RankingList | S→C | decoded | — | **Delivers a ranking-entry list to registered ranking listeners and changes listener state** (Medium, static). Body: VInt count; count * (3 VInts; 2 BE32 ID words; string; 3 VInts; VInt); negative count is null. Addresses: 0xb3aa74; decode 0x6a229e; entry 0x534790 and 0x60f918; handler 0x607940. Server: Send only in a verified ranking-list flow. |
| 28882 | GoogleServiceAccountAlreadyBoundMessage | S→C | decoded | — | Body (decoder 0x5e30da): VInt, string, bool, LogicLong, string, bool, object(0x20cb3c), object(0x446a4c). Handled in the game switch (case code at 0x550f3d). Purpose not established (static scan). Client class name `GoogleServiceAccountAlreadyBoundMessage`, from the log string in its decoder (High). |
| 28885 | FriendOperationResult | S→C | decoded | — | **A friend-related operation result conditionally adds or forwards a FriendEntry through the social manager** (Medium, static). Body: VInt operation; VInt category; bool hasFriend; if true FriendEntry{LogicLong id; string name; string facebookId; string gamecenterId; VInt a; VInt b; VInt c; VInt d}. Addresses: vtable 0xb23dac; decoder 0xb9d40; FriendEntry 0xce10c; switch 0x54f4b7; 0x330416. Server: Only send for a verified friend operation and verified operation/category values. |
| 29258 | — | S→C | decoded | — | Purpose not established (static). Body: LogicLong id (consumed, not passed); VInt value. SoilSocialManager frees the id and passes the VInt to every observer's slot +0x3c. |
| 29281 | FriendEntryUpdated | S→C | decoded | — | **A FriendEntry update is routed to the social manager, where entry subtype selects collection or state changes and observers receive the entry** (Medium, static). Body: FriendEntry{LogicLong id; string name; string facebookId; string gamecenterId; VInt a; VInt b; VInt c; VInt d}. Addresses: vtable 0xb4939c; decoder 0x18dfb8, 0xce10c; handler 0x534309, 0x53451c. Server: Send only for an established friend update and verified subtype semantics. |
| 29318 | NeighborhoodRequestBoardList | S→C | decoded | Sent | **Reply to 14275: replaces the request board's pending list on manager 0x39a384, clears the +0x14 pending flag that 14275 set, and notifies observers** (Medium, static). Body: VInt count (-1 null, 0..1000); count × { LogicLong id; 4 VInts; VInt n (-1 null, 0..1000); n × { LogicLong; BE32-length bytes; 8 VInts }; bool hasId; if true LogicLong }. Addresses: handler 0x59fad3 -> 0x49b41c (takes msg+0x34) -> 0xa05e0 (store at obj+0x10, notify tree obj+4); decoder 0x455f10; nested 0x5b94da; manager global 0x39a384. Reply to 14275. Server: Sends a non-null empty board list pending request-posting and settlement research. See [Neighborhoods](neighborhoods.md). |
| 29365 | — | S→C | decoded | — | Body: LogicLong; string(BE32 len); VInt x5; bool x4 (bit-packed); VInt. **The client drops it** (High, static): its game-switch case (0x54ecea) jumps straight to the switch exit (0x54e94c). |
| 29501 | LoginOk | S→C | decoded | Sent | server accepts the login. Game-switch handler 0x5506a1 needs phase 2 and world+0x278 set, then sets phase 4. Decoder 0x2021fe. Client class name `LoginOkMessage`, from the log string in its decoder (High). |
| 29506 | — | S→C | decoded | — | Purpose not established (static). Body: LogicLong X; LogicLong Y; VInt A; VInt B; VInt C. Listener 0x607348 case at 0x607490: a UI effect fires only when the last VInt is 1, the active object's flag +0xfd is set and the second id matches the active object. |
| 29545 | FarmLikesCountUpdate | S→C | decoded | — | **When the LogicLong matches the farm id from the shared farm-id getter 0x62694c, stores the VInt at the open popup's +0xf0 and refreshes the UI (texts: 'Farm Liked! Total Likes: <NUMBER>'), i.e. the farm's total-likes count; not a reply to 17970** (Medium, static). Body: LogicLong farmId; VInt totalLikes. Addresses: decoder 0x31c674; listener 0x534184 (case 0x7369 at 0x534314); handler 0x606f38 (getter 0x62694c at 0x606f57; id compare 0x3d4c70 at 0x606f7b; store [popup+0xf0] at 0x606f8b; UI 0x145bf0 at 0x606fa9). Reply to 10993. Server: Send only for a farm id the client is showing with its like UI open; the VInt is the total likes count. |
| 29637 | AccountSummary | S→C | decoded | Builder only | player/account summary, applied as a list on the listener path (arm 0x6074a6). Decoder 0x6e04c8. |
| 29748 | SCIDAccountAlreadyBound | S→C | decoded | — | **Server notice that the Supercell ID account is already bound: the handler ignores the body and calls WVSCIDManager slot +0x50, which relays to Java SupercellId.accountAlreadyBound()** (Medium, static). Body: BE32-length bytes; bool; if true LogicLong; BE32-length bytes; LogicClientAvatar (decoder 0x446a4c); BE32-length bytes. The handler does not read the body. Addresses: arm 0x551a29 (case 0x7434 @0x54fb10), relay 0x327fc0, member vtable 0xb166ec (ctor 0x680150, init 0x59ae50 stores +0x24 @0x59af74), member +0x24 relay 0x42e7a0 -> 0x4fe040 (Java accountAlreadyBound), decoder 0xfd930. Server: Send only to make the client show the already-bound notice; body fields unused by this arm. |
| 29950 | OtherHomeData | S→C | decoded | Builder only | visited home (another player's farm) payload, rendered from ai.json. Decoder 0x171336 has no reader calls, so this catalogue entry may be wrong. Client class name `OtherHomeDataMessage`, from the log string in its decoder (High). |
| 29997 | SessionReady | S→C | decoded | Builder only | tiny ack. Game-switch arm 0x5522c8 sets the game singleton's ready flag; queued at login state 5. Decoder 0x6efdd0 reads nothing. |
