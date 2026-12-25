# Neighborhood protocol

Target: Hay Day 1.43.150 (build 1598).

Status: the server implements persistent neighborhood membership, roles,
invitations, join requests, chat, public notices, history, reports and online
notifications. The protocol is derived from static analysis of the x86 client
native library. Local storage, encrypted-session and two-client TCP tests
cover creation, joining, chat, kicking, persistence and avatar refresh.
Real-client validation of the neighborhood UI is still outstanding. Item
request posting, donation settlement and collection still lack complete wire
and replay specifications.

The avatar block, event-kind table, role and membership-type labels, and
command class strings were checked against the native binary. Addresses are
ELF virtual addresses. Confidence labels are H (high), M (medium), and L (low).
Derby gameplay is outside the scope of this specification.

## Server implementation

Neighborhood state is stored in `neighborhoods.json` alongside the account
index. It contains groups, member roles, settings, join delays, pending join
requests, inbox entries, stream entries, per-member seen flags and reports.
Membership has one authoritative record. The optional block in 26017 and
28383 is derived from that record at delivery. Existing accounts without a
membership keep the original empty avatar block.

The neighborhood building can be repaired from level 10 using command 4,
replacing broken data ID 12400000 with a construction site targeting 12400001.
The shipped building table sets the repair price to 200 coins, construction
time to 120 minutes, full speed-up to 19 diamonds and claim reward to 8 XP.
The repair cost is debited when construction starts, including when the client
creates the broken building at the fixed farm spot (9,37). Duplicate repairs
and repairs with insufficient coins are rejected. Commands 16 and 17 speed up
and claim the site respectively. The 500-coin neighborhood creation charge is
separate.

The shared account-store lock serializes membership and chat updates. Creation
charges 500 coins through the normal economy helper, saving the new
neighborhood and the debited home using a durable creation intent. Startup
replays an interrupted intent before loading the account data. All membership,
chat and inbox IDs come from a persisted monotonic counter.

Connected sessions register when their own farm is delivered. Committed
changes are sent using per-session bounded queues and the normal session
cipher, including to idle TCP connections. Unique account IDs determine
the online count. On initial delivery the server sends 26968, recent 27171
history, pending inbox entries and 26973. Ordinary chat is visible to all
members; join requests are restricted to members with acceptance rights.

Commands 134 and 135 are sent via 28430 when membership changes. Their 11292
echoes only acknowledge the change; the backend membership is already committed.
Command 138 is handled using the signed-in actor's rights and the target account
ID. An exact repeated kick turn is suppressed within the current session.
After a membership echo, or a role or badge change on the next own-farm turn,
the server delivers a fresh 26017 so the client receives the complete avatar
membership block. Real-client acceptance of this refresh sequence remains open.

The local policy preserves a single leader and prevents co-leaders from
promoting or removing equal- or higher-ranked members. Leadership transfers
demote the previous leader to co-leader; a leaving leader is replaced by the
highest-ranked remaining member. Empty neighborhoods are removed.
Join delays use the shipped delay table, escalating after short stays and
resetting after the configured stay duration. Name search matches substrings;
default recommendations prefer neighborhoods with friends and the requested
language. Advanced search filters and the exact native delay escalation rules
remain unverified. Motto and preferred language are saved; the native header
fields for displaying them have not been identified. Recent history retains 100 ordinary chats/events separately
from pending requests and the maximum of five pinned notices.

The board returns an empty 29318 list while posting, collection and donation
semantics remain unresolved. Donation requests do not debit goods. Trading
statistics requests are decoded and logged. Reports are persisted and return
a provisional outcome; there is no moderation workflow yet. Deleting a public
notice removes it from stored history, but a live removal notification for
other clients has not been identified.

## 0. Overview

1. **Membership lives on the player's avatar** (the 26017 avatar block): presence bool, then neighborhood id, name, role and badge. The client
   commands 134 (join, sets the id) and 135 (clear) change it mid-session, and the server injects them with 28430. Kicks are a
   client command (138) that the server must relay to the victim as 135. (H for layout, M-H for the commands)
2. **Neighborhood content** = NeighborhoodFullEntry: name, header record (0xc0-byte native object, 22 wire items), member list. It is pushed
   with 26968, and returned with 28057 on join. Search results (23933, 21895) carry header records only. (H wire, M meanings)
3. **Chat and events are server-authoritative.** The client never inserts its own chat line. Every chat message and every
   membership event must come back as a 27171 stream entry with a unique id; duplicate ids are dropped silently. (H)
4. **Request board**: refresh 14275 → list 29318. Donations 12886. Posting a request and collecting donations are still
   unidentified (§7). (M)
5. Many fire-and-forget requests have no reply in the client (kick, leave, role change, accept/decline invitation).
   The server applies them and pushes the resulting state (26968 + 27171 + 135/134).

## 1. Wire primitives (H)

- **VInt**:
  - 0..63 is one byte.
  - -64..-1 is `0x40|(v&0x3f)`, so -1 = `0x7f`.
  - Larger values use six data bits, the sign bit (0x40), and continuation bit
    (0x80) in the first byte, followed by seven-bit groups with continuation.
    Negative values are sign-extended.
- **string**: BE32 length + UTF-8; -1 = null.
- **bytes**: BE32 length + raw.
- **LogicLong**: BE32 hi + BE32 lo.
- **bool**: bit-packed, LSB-first. Consecutive bools share a byte.
  - Any VInt, string or bytes read resets the bit cursor, so a bool after one of those starts a new byte.
- **Lists**: a negative count = null. **Send 0, not -1, for empty lists.** A null list crashes 21895 (deref at 0x5f7169).

## 2. Data structures

### 2.1 Avatar neighborhood block (inside the 26017/28383 avatar, decoder 0x446a4c @0x446b0c, H)

| field | avatar off | meaning |
|---|---|---|
| bool inNeighborhood | — | 0 means nothing follows |
| LogicLong id | +0x48c | neighborhood id (`0x1ebcca` "in neighborhood" = id != 0) |
| string name | +0x490 | neighborhood name |
| VInt role | +0x498 | **role**: KickOutMember checks `hasRight(role, right)` on it (M-H) |
| 3× VInt badge | +0x494 | background, pattern, symbol. Each is `colour << 24 \| data ID`; see below |

**Badge parts (H; static and live 12793 captures).** The low 24 bits are the global data ID, `12500000 + row` in
`neighborhood_badges.csv` (table 125, zero-based rows). The high byte is a 7-bit colour. Setters 0x187ec2 (background)
and 0x42b286 (symbol) pack it; getters 0x647440, 0x58d966 and 0x2edd88 mask it off. The editor never sets a pattern
colour, so it is 0. The random badge generator (0x348178) uses colours 0-11; the editor's own colour limit is unverified.
Example: 146717760, 12500005, 79608878 is Background9 colour 8, Pattern2, Symbol7 colour 4.
The server checks each part's type and colour in 12793 and 11362.

### 2.2 Roles and types (H)

- **Roles** (parser 0x4f2626; `neighborhood_member_rights.csv`):

  | Value | CSV name | Shown as | Rights |
  |---|---|---|---|
  | 1 | Member | Member | none |
  | 2 | Leader | Leader | all |
  | 3 | Admin | Elder | Invite, Accept, DiscardDerbyTask |
  | 4 | CoLeader | Co-Leader | all (same CSV rows as Leader) |

  Never send 0.
- **Neighborhood type** (header +0xc; map 0x2d007a): 0 = Anyone can join, 1 = Request to join, 2 = Invite only.
- **Limits:**
  - Max members **30**, a literal in the client.
  - Name length 3..25, motto ≤ 80, description ≤ 160.
  - Create price 500 coins.
  - Max 5 pinned public messages.
  - Feature unlocks at level 10 (requests 12, Derby 18).
  - Join delays come from `neighborhood_join_delays.csv` (levels 1..8: 0,5,10,20,60,90,120,480 min).

### 2.3 Header record (decoder 0x1015d4, wire order, H)
The native object is 0xc0 bytes. The serialized length is variable. Each item
is listed as wire type → object offset (meaning).

1. VInt → +0xc (**type** 0/1/2, H)
2. VInt → +0x10 (**member count**: the search row shows "x/30", M-H; the chat header may treat it as MAX, still open)
3. VInt → +0x14 (min level to join?, L)
4. bool → +0x18
5. string → +0x4 (**name** shown in search rows, M-H)
6. LogicLong → +0x0 (**neighborhood id**, H)
7. 3× VInt → +0x8 (**badge**)
8. string → +0xb0 (description?, L)
9. VInt → +0xac
10. LogicLong → +0xb4 (leader id?, L)
11. bool [+LogicLong] → +0x1c
12. 3× VInt → +0x24..+0x2c
13. 18× VInt → +0x30..+0x74
14. 3× VInt → +0x90/+0x98/+0x9c (ctor -1)
15. bool [+LogicLong] → +0x20
16. VInt → +0x94 (ctor -1)
17. bool [+ VInt n (<10001) + n×8 VInt] → +0xa0
18. VInt → +0xa4
19. bytes → +0xa8
20. VInt, VInt → +0x78, +0x7c (search-row condition icons, L)
21. bool [+LogicLong] → +0xb8
22. bool [+LogicLong] → +0xbc

Items 21 and 22 share one byte when the first is false. Zero values for the
unknown fields are proposed for minimal test payloads.

### 2.4 NeighborhoodFullEntry (decoder 0x56d0e6, H)
`string name | header (2.3) | VInt memberCount | members (2.5) | VInt extraCount | extraCount × VInt`

### 2.5 NeighborhoodMemberEntry (decoder 0x2c888e, H wire)
`LogicLong account id | string name | 5× VInt (unknown) | 4 bools in one byte (bit3 = +0x27 next-Derby opt-in) | VInt role (H-L: role 1..4 hypothesised)`

### 2.6 Stream entries

- **Family S** (factory 0x42b710, subtypes 2..10; used by 27171, 27554, 26950, 25733). The base is 0x38d8bc:

  | # | Wire | Offset | Meaning |
  |---|---|---|---|
  | 1 | VInt | +0x20 | |
  | 2 | VInt | +0x18 | |
  | 3 | bool | +0x1e | **unseen** |
  | 4 | bool | +0x1c | |
  | 5 | LogicLong | +0x4 | **entry id**, the dedup key |
  | 6 | LogicLong | +0x8 | author id |
  | 7 | string | +0xc | author name (the text's subject) |
  | 8 | VInt | +0x10 | |
  | 9 | VInt | +0x14 | |
  | 10 | VInt | +0x24 | |

  The +0x14 VInt may be the actor's role, which would pick the row header variant (M).
- **Family S subtype tails:**

  | Subtype | Entry | Tail |
  |---|---|---|
  | 2 | chat | string text |
  | 3 | join request | string name, string message, VInt |
  | 4 | event | VInt **kind**, LogicLong (other player), string (other player's name = `<name>`), VInt (seconds, kind 8) |
  | 5 | | VInt |
  | 6 | | VInt, LogicLong, VInt, VInt |
  | 7 | | 3 VInt |
  | 8 | notification / leader message (M-L) | string, string, 3 VInt |
  | 9 | | VInt |
  | 10 | | VInt |
- **Event kinds (subtype 4, table 0x857d64, verified against the binary).** The text is "\<author\> \<text\>":

  | Kind | Text |
  |---|---|
  | 1 | "has been kicked out of the neighborhood by \<name\>" |
  | 2 | "was accepted to the neighborhood by \<name\>" |
  | 3 | "joined the neighborhood" |
  | 4 | "has left the neighborhood" |
  | 5 | "was promoted by \<name\>" |
  | 6 | "was demoted by \<name\>" |
  | 7 | "was reported" |
  | 8 | "is silenced in the chat for \<TIME\>" |
  | 9 | "Message from \<NAME\> was reported." |

  Kind 0 or ≥ 10 shows no text.
- **Family A** (factory 0x5bdcbc, subtypes 3..7; player inbox/news: 26279, 23698). The base is 0x2f2a0c: LogicLong, LogicLong,
  string, VInt, VInt, bool, bool. Subtypes:
  - 3 = JoinNeighborhoodResponse
  - 4 = NeighborhoodInvitation (accepted with 10556 / declined with 14543 on the entry id)
  - 5 = NeighborhoodKickOut ("neighborhood name", "message text"; this is what a kicked player sees)
  - 6 = NeighborhoodSettingsChanged
  - 7 = NeighborhoodDerbyOpt

## 3. Request / reply table

| C→S | Body | Server reply | Minimal reply | Conf. |
|---|---|---|---|---|
| 13902 JoinNeighborhood | LogicLong neighborhood | 28057: `bool 1, FullEntry, VInt 7, VInt 0` on success; `bool 0, VInt r, VInt d` on failure (r: 1 full, 2 not open, 3 already in one, 4 level too low, 5 banned, 6 not until \<TIME\> (d), other = generic) | `000200` (failure, neighborhood not open) | H wire / M codes |
| 18132 RequestJoinNeighborhood | LogicLong neighborhood, string msg | 24315 (empty) = "request sent" floater; 20162 (VInt detail, VInt reason) on failure. Authorized members get a 27171 subtype-3 entry | empty | H |
| 15174 NeighborhoodRequestResponse (leader) | LogicLong requester, bool accept | none to the leader. On accept: inject 134 to the requester + 26968 to all + 27171 kind 2 | — | M |
| 12651 InvitePlayerToNeighborhood | LogicLong target | 28630 (empty) on success / 20360 VInt reason on failure. Target gets a 26279/23698 family-A subtype 4 entry | empty | H/M |
| 10556 / 14543 Accept / Decline invitation | LogicLong entry id | none. On accept: treat as join (134 + 26968 + 27171 kind 3) | — | M |
| 12793 CreateNeighborhood | empty writer, 3 VInt badge, name, motto, description, VInt type, VInt (min level?), bool, language, LogicLong (0 for create) | no reply found. Do: inject 134 + 26968 (player as leader, role 2) | — | M wire / L reply |
| 11362 ChangeNeighborhoodSettings | 3 VInts badge, 2 VInts type/min level, bool, 3 strings (motto, description, language), 2 BE32 trailing words | failure: 21876 VInt code (2 = profanity in text, 5 = profanity in description, 4 = dialog only, others silent). The editor sets a wait flag `[editor+0x10e]` that only 0x36bc24 clears (link from 21876 unproven). Success: 21876 code 0 (provisional editor release), 26968 to all + family-A subtype 6 | — | M |
| 13765 ChangeNeighborhoodMemberRole | VInt role, LogicLong member | none. Push 26968 + 27171 kind 5/6. Role 2 = transfer leadership (confirm popup first) | — | M |
| 17096 (unnamed: **leave**) | empty | none. Inject 135 to the leaver + 26968 to the rest + 27171 kind 4 | — | M-H |
| cmd 138 KickOutMember (inside 11292) | LogicLong member, tick | client checks rights. Server: inject 135 to the victim (+ family-A subtype 5 kick entry) + 26968 + 27171 kind 1 | — | M-H |
| 12392 SearchNeighborhood | string, 3 BE32, optional LogicLong (end-of-stream test 0x5f2da0) | 23933 (probable) | `0000000000` (0 results, empty string) | M |
| 14690 NeighborhoodDefaultSearch | VInt n, n LogicLong friend ids, string lang | 21895 (probable; used by server) | `00` | M-L |
| 11023 ChatToNeighborhoodStream | string text | none. **Echo** a 27171 subtype-2 entry (new id) to every member including the sender | see §6 | H |
| 12857 PostNeighborhoodNotificationStream | string | 25733 `VInt 0, bool 1, entry` (probable) or `0100` = too many public messages | `0000` | M-L |
| 10860 DeleteNeighborhoodPublicMessage | LogicLong entry | none found | — | M |
| 13568 NeighborhoodStreamEntriesSeen | VInt n (≤100), n LogicLong | none. Server stores the entries as seen | — | H |
| 10520 ReportPlayerOrMessage | LL, LL, VInt reason | 21444 `VInt ?, VInt result 1..5` | `0001` | M |
| 14821 (unnamed: pivot refresh) / 11415 (unnamed: neighborhood refresh) | LL own, LL neighborhood / LL neighborhood | reply unknown. 26968 is the obvious answer; 11415 sets a pending flag (+0x44) whose clearer is unidentified | — | L |
| 14275 NeighborhoodRequestBoardRefresh | LL, LL | 29318 list (clears pending `[mgr+0x14]`) | `00` | M-H |
| 12886 DonateNeighborhoodOrder | VInt, VInt, LL, LL, LL | unknown. Refresh 29318 | — | L |
| 12688 RequestNeighborhoodTradingStats | LL, LL | unknown | — | L |

Unsolicited S→C:

| Type | Purpose | Body |
|---|---|---|
| 26968 | full update | FullEntry |
| 26973 | online count | VInt |
| 27171 | chat/events | VInt n + family-S entries |
| 27554 / 26950 | upsert lists | |
| 20982 / 25282 | entry flag set | LogicLong |
| 22220 | chat silence | VInt kind, **1 only** |
| 22533 | request board update | list + cooldown VInt |

## 4. Server flows

1. **Login.** Write the avatar block (2.1) in 26017. After login, send 26968 for the player's neighborhood, then 27171 with the
   recent history (the chat window sends **no** history request, so the server must push it), then 26973.
2. **Join (open, type 0).** On 13902:
   - validate the player is not in a neighborhood, the level ≥ 10, the join delay has passed and the neighborhood has < 30 members;
   - send 28057 success;
   - inject 28430 cmd 134 {LogicLong neighborhood, string name?, bool, 3 VInt badge, VInt, VInt, bool, VInt server-cmd id ≠ -1, VInt tick};
   - push 26968 to all members;
   - push 27171 kind 3 (author = joiner).
   - The order 28057 → 134 → 26968 matters: the 26968 handler only refreshes the retained header when avatar+0x48c
     already equals the header id.
3. **Request to join (type 1).** 18132 → 24315 to the requester, 27171 subtype 3 to the leaders. On 15174 accept, run flow 2 for
   the requester plus kind 2 ("accepted by \<leader\>").
4. **Create.** 12793 → charge 500 coins (the client probably deducts locally; check with replay) → create the neighborhood with the
   player as Leader (role 2) → 134 + 26968.
5. **Leave / kick.** Inject 135 {LogicLong neighborhood, VInt id, VInt tick} to the leaving player (it only clears the id if it
   matches), push 26968 to the remaining members and 27171 kind 4 (leave) or 1 (kick, `<name>` = kicker). A kicked
   player also gets a family-A subtype 5 (KickOut) inbox entry.
6. **Role change.** 13765 → validate the rights from §2.2 → update the member → 26968 + 27171 kind 5/6. A promotion to
   Leader demotes the old leader (convention; not seen in client code).
7. **Chat.** 11023 → store → 27171 subtype 2 with a fresh id to all online members. Unseen = 1 for the others, 0 for the sender.

## 5. Protocol constraints

- 21895 / 23933 / list counts: send 0, never -1 (21895 null → crash).
- Stream subtype outside 2..10 (family S) or 3..7 (family A) → NULL deref in 25733/23698.
- Duplicate stream entry ids are dropped silently. Use a monotonic id per neighborhood.
- Bool packing: the 4 member bools are ONE byte. Two adjacent stream-base bools share one byte.
- 22220 kinds 2 and 3 crash the client (live-tested earlier). 21086 is not a HUD message: it carries name-validation codes 1..5.
  Do not send it outside the editor flow.
- 26968 for a neighborhood other than avatar+0x48c: the observers fire, but nothing is retained.
- 0x5693b0 (the 11415 sender) busy-waits while global byte 0x86612b is non-zero.
- 134 requires a server-command id ≠ -1 ("LogicServerCommand::decode() id is not set!"). The client echoes 134/135 back in
  11292; the replay must accept and apply them.

## 6. Example payloads (derived from the traced decoders)

- **26968, 1 member as Leader** (neighborhood (0,1) "Test", member (0,2) "Leader"): synthetic example with one member, role 2.

  `0000000454657374000100000000000454657374000000000000000100000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000010000000000000002000000064c65616465720000000000000200`
- **28057 success** = `01` + the 26968 body + `07 00`.
- **27171, one chat line** (id (0,1), author (0,42), text "hi", unseen):
  `01 02 00 00 01 0000000000000001 000000000000002a 00000000 00 00 00 00000002 6869`
- **28430 cmd 134:** `8602 0000000000000001 00000000 00 000000 00 00 00 <id> <tick>`. 135 = `8702 0000000000000001 <id> <tick>`.

## 7. Open questions and validation

1. **Item request post and collect:** commands 197 (donor donation, M), 200 and 201 are candidates; the post command is unknown.
   Live: capture 11292 while posting and collecting.
2. **Avatar name / badge / role after 134:** 134 sets only the id. Is a fresh avatar block needed mid-session (26017 re-send)?
   Live test: join and observe the avatar name, badge and role without reconnecting.
3. **Replies to 14821 / 11415** (pending +0x44), create 12793, search spinner (obj+0xb0), donation 12886 and stats 12688:
   send 26968 / 23933 and watch the spinner/flags.
4. **Header fields** other than type, count, name, id and badge, plus member VInts +0x10..+0x20: live field toggles.
5. **Header +0x10 as COUNT vs MAX in the chat header:** send +0x10 = 5.
6. **Settings editor:** decoder 0x604078 allocates the trailing object using 0x6539a0 and reads two BE32 words through 0x6bb7f0. Encoder 0x41dc40 writes the same two words. The meaning of the words, the settings field interpretations and the editor-release reply need a live check.
7. **Command 135's class name** and **138's right index 0 = KickOutMember** (M-H).

## 8. Implemented scope and remaining validation

1. Storage: neighborhoods {id, name, type, badge, motto, description, language, min level, members {id, name, role}}
   and the stream {entry id counter, entries}.
2. Encoders: avatar block (2.1), header (2.3), FullEntry (2.4), member (2.5), family-S stream entry (2.6), 28057, 26968,
   23933, 27171, 28430 cmd 134/135.
3. Handlers: 13902, 18132, 15174, 12651, 10556/14543, 12793, 11362, 13765, 17096, cmd 138, 11023, 13568, 12392/14690.
   Decode and log the rest.
4. Replay: accept 134/135 echoes in 11292, and command 138.
5. Login push: avatar block, 26968, 27171 history, 26973.
6. Remaining live tests in this order: login with a pre-made neighborhood (avatar block + 26968) → chat echo → join/leave via 134/135 →
   create → role change → search.
