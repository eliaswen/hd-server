# Roadside shop (player stands)

Evidence: static analysis of the Hay Day 1.43.150 x86 client (`libg.so`). A real
client has since sent commands 30–32, but their on-screen results are not
confirmed; see [live evidence](../live-evidence.md). Addresses are ELF virtual addresses. Greg's AI shop (command 47) is a separate system; see
[Greg's shop](greg-shop.md).

The player's roadside shop is a list of stands owned by the **avatar**, not by
the RoadsideShop farm building. The building (`roadside_shop.csv`, data type 35)
is only the visual object. Three commands change the stands: 30 buys a stand,
32 lists goods on a stand, 31 collects a sold stand. Command 37 (discard) and
36 (advertise an existing listing) touch the same list and are not covered
here.

## Stats involved

| Stat | ID | Globals slot | Used by |
| --- | --- | --- | --- |
| RoadsideShopStandCount | 1900008 | `+0x488` | 30 (+1), stand list size |
| RoadsideShopStandCountFromFriendGate | 1900027 | `+0x48c` | stand list size |
| RoadsideShopStandDiamondPriceCurrent | 1900145 | `+0x490` | 30 (price, then set) |
| Diamonds | 1900001 | `+0x3f8` | 30 (spend) |
| FreeCash | 1900131 | `+0x428` | 31 (credit) |
| RoadsideShopSoldGoodsValue | 1900024 | `+0x524` | 31 (credit) |
| AdvertisementDiamondPurchases (free ad tokens) | 1900030 | `+0x3c4` | 32 with advertise |
| AdsPlacedToNewspaperCount | 1900028 | `+0x3c0` | 32 with advertise (+1) |
| RoadsideShopPutStuffLastDayIndex / CountToday / MostPutsInDay | 1900127 / 1900128 / 1900129 | `+0x528` / `+0x52c` / `+0x530` | 32 (daily counters) |
| LastProfitDayIndex / ProfitToday / BiggestProfit | 1900047 / 1900048 / 1900049 | `+0x4f8` / `+0x4fc` / `+0x500` | 31 (profit tracker) |

Config (`game_config.csv`): RoadsideShopStandDiamondPrice 5,
RoadsideShopStandDiamondPriceIncrease 2, InitialRoadsideShopStandCount 4,
MaxRoadsideShopStandCount 500, RoadsideShopMaxStackAmount 10,
RoadsideShopMaxPricePercentage 360, RoadSideShopStandAdvertisementCooldownMinutes 5.

## Stand count

The client's stand count is `stat 1900008 + stat 1900027` (`0x702852`).
`InitialRoadsideShopStandCount` is **not** added by the client anywhere we
found. The server must therefore store the full count in 1900008: a new
account needs `1900008 = 4` (InitialRoadsideShopStandCount minus any friend-gate
stands), and each command 30 adds 1.

The client also adds free stands for its number of friends
(`FriendGateRequiredFriends` in `roadside_shop.csv`) without sending a command.
The server raises 1900027 by one when command 32 lists goods on the stand right
after the last known one. This was seen once in a live session.

The stand list is grown, never shrunk, to that count with empty stands
(`0x164486`).

Probable cause of the live "one purchase unlocks five" report: new accounts
previously had no 1900008 stat, so the client counted 0 stands. On command 30
the client went 0 → 1, but the server read the missing stat as 4 and stored
4 + 1 = 5. The next login then showed five. A second mechanism exists: `0x12754e` raises
1900008 to `index + 1 − 1900027` when a server message references a stand index
beyond the count. Either way, the server now seeds 1900008 = 4 at account creation and treats a missing stat
as 0. Existing legacy listings are migrated and their stand count is raised
only as necessary to cover retained listings. Client display remains untested.

## Stand record and how it reaches the client

Each stand is 0x14 bytes:

| Offset | Field | JSON key (debug save) |
| --- | --- | --- |
| `+0x00` | item global data ID (`type × 100000 + row`, e.g. Wheat 400001); 0 = empty | `Data` |
| `+0x04` | quantity | `Count` |
| `+0x08` | total price in coins (for the whole stack) | `Price` |
| `+0x0c` | pointer to the buyer identity (two 32-bit words, high then low); null = not sold | `BH`, `BL` (both, only when the buyer is non-zero) |
| `+0x10` | advertised flag (byte) | `Advertised` |
| `+0x11` | "Greg purchase requested" latch, set when the client sends 12215; cleared with `+0x10`; never saved | — |

**Own-home login (26017).** The stand list is part of the binary avatar, read
immediately after the avatar's stat containers (`0x446af0` → `0x61e270`, then
`0x446b02` → `0x481bf2`). Layout:

```
VInt  standCount
repeat standCount:
    bool  sold                ; buyer present
    if sold: BE32 buyerHigh, BE32 buyerLow
    bool  advertised
    VInt  price
    VInt  count
    VInt  itemGlobalId
```

Booleans are bit-packed: two consecutive bools share a byte, and any non-bool
read resets the bit position. So an unsold stand starts with one byte holding
both flags. After the loop the client grows the list to the stat count, so a
count of 0 on the wire still gives the right number of empty stands.

**Position in the server's 26017 body.** `0x61e270` reads three item maps,
each a VInt count followed by pairs: the normal inventory (the stat map the
server models at byte 365), then the two farm-helper inventories (bytes 366 and
367, see [command 32](#command-32-list-goods-on-a-stand)). In the minimal body
the stand count is therefore **byte 368**. Bytes 369–371 are the reads that
follow (`0x446b0c` bool, then two VInts), and 372 is the boat help count. The truck help count
is at 377 in the minimal body. Both counts move with the preceding lists. Example with two stands
(stand 0: 3 Wheat for 10 coins; stand 1: sold to buyer `(0, 12345)`,
advertised, 1 Egg 1500000 for 8 coins), starting at byte 368:

```
02                      stand count
00 0a 03 81 ea 30       flags (not sold, not advertised), price 10, count 3, 400001
01 00000000 00003039    sold flag, buyer high, buyer low
01 08 01 a0 8d b7 01    advertised flag, price 8, count 1, 1500000
```

Every byte after the list shifts by its length (22 bytes here, since the empty
list was one byte), including the presence byte at 395. Static derivation, not live-tested.

Previously listings disappeared on reconnect because the server kept listings
only in replay metadata and sent an empty list. The server now stores typed
stand records in the account home and encodes them in the binary avatar. Stat
1900008 + 1900027 must be at least the number of stands sent, because the client
grows the list but never shrinks it.

The timers are not in this list. They live on the RoadsideShop farm object
and are saved in its JSON (see [Greg's purchases](#gregs-purchases-ai-buyer)).

The client also has a JSON form of the list, written by a debug save
(`Avatar.roadside_shop.Stands[]`, saver `0x43cbe0`, loader `0x341b8c`). No path
was found that reads it from the farm JSON blobs of 26017; do not rely on
putting it there.

## Shared checks

Commands 30, 31 and 32 share three kinds of check:

- **Game mode** (`0x16101c`, context `+0x14`) must be 1, 4 or 6. The home
  loader `0x104ec4` uses these numbers for the Farm, Fishing and Town areas, so
  the commands work in the player's own areas and are rejected while visiting.
  The link between that loader and this exact field is well supported but not
  fully traced.
- **Feature `RoadsideShop`** (`features.csv`: enabled, UnlockLevel 7), checked
  by `0x12878e` through the feature registry slot `+0x118`. The registry is
  built by `0x5ab682` from `features.csv` row names. Command 30 also checks
  **`RoadsideShopDiamondStands`** (slot `+0x11c`; enabled, no threshold).
  `0x579f40` returns false when the feature is disabled or the player's level,
  reputation level or achievement points are below its thresholds.
- **A roadside shop object exists** on the farm.

## Command 30: buy an extra stand

Wire: `VInt tick` only (decoder `0x620336` calls the base tick decoder
directly). Execute `0x25109a`, validator `0x2eb6d4`.

Checks, in order (failure code in parentheses):

1. Game mode 1, 4 or 6 (1).
2. A roadside shop object exists (2).
3. `1900008 + 1900027 < MaxRoadsideShopStandCount` (500) (3).
4. Feature `RoadsideShopDiamondStands` (4), then feature `RoadsideShop` (5).
5. Diamonds (1900001 only, not FreeDiamonds) ≥ price; no code is written,
   and the client may open the buy-diamonds screen instead.

Price: `P = max(stat 1900145, RoadsideShopStandDiamondPrice)` (`0x1e9042`),
so a fresh account pays 5.

Effects, in order:

1. 1900008 += 1 (reason 0x19); the stand list grows by one empty stand.
2. Diamonds −= P (`0x6e3c00`, reason 0x19).
3. 1900145 is **set** to `P + RoadsideShopStandDiamondPriceIncrease`
   (`0x230e2c`), so the price goes 5, 7, 9, …

Server rule: check the cap and balance, spend P, add 1 to 1900008, and set
1900145 = P + 2. The server implements the count, cap, balance and price rules, including a
zero default for the missing stat.

## Command 32: list goods on a stand

Wire (decoder `0x674ac2`, encoder `0x663352`):

| Order | Field | Width |
| --- | --- | --- |
| 1 | stand index | u16 big-endian (stream slot `+0x90`, `0x259990`) |
| 2 | item global data ID | VInt |
| 3 | quantity | u16 big-endian |
| 4 | total price | VInt |
| 5 | advertise | bool |
| 6 | from regular storage | bool |
| 7 | tick | VInt |

**Field 6 picks the storage, and true is the normal case.** The New Sale
screen has three tabs (`HUD+0xc4`). The first two list ordinary goods and send
**true**. The third, "Farm helper items" (`TID_ROADSIDE_SHOP_NEW_SALE_HELPERS_TITLE`),
sends **false** (`0x5a7ed1..0x5a7ef3`: `c < 3 && (c | 1) == 1`).

The avatar holds three item maps, all sent in 26017 by `0x61e270`:

| Map | What it holds | Read by |
| --- | --- | --- |
| `S+4`, index 0 | normal barn and silo inventory | `0xb0f14` (total) |
| `S+8`, index 1 | helper inventory for types 15 and 16 (animal goods and feed; probably Rose) | `0x52933a` |
| `S+0xc`, index 2 | helper inventory for types 23 and 27 (dairy and sugar mill goods; probably Ernest) | `0x250d3c` |

`0xb0f14` adds the helper maps to the total for items of their types. With
field 6 true, the stock is total − helper stock, i.e. map 0, and the client
spends from map 0 (`0x472f74`, index 0). With field 6 false, the stock is the
helper stock, and `0x2df270` spends map 1, then map 2.

Execute `0x3f5310`, validator `0x6d70ae`. Checks, in order (failure code):

1. Game mode 1, 4 or 6 (1).
2. Stand index is inside the stand list (2).
3. Item resolves (3).
4. Item is sellable (4). `0x602476` rejects items whose data byte `+0x19` is
   set, and boosters (type 17). It accepts these types: 15, 16, 22, 23, 24, 25,
   26, 27, 28, 29, 30, 38, 60, 64, 65, 66, 69, 75, 82, 84, 101, 109, 117, 118,
   119, 121, 129, 145, 150, 152, 153, 166, 167, 168, 169, 176, 177, 202 (animal
   goods and feed, tools, every production good, mine and fishing goods,
   collection tools). It also accepts fruits (61) and crops (4), except one
   crop row that has not been identified. Every other type is rejected.
5. Quantity > 0 (5) and ≤ RoadsideShopMaxStackAmount, 10 (6).
6. Price ≤ `trunc(itemValue × quantity × 360 / 100)` (7), and price > 0 (8).
   `itemValue` is the item's `DumbValue` column (virtual `+0x44`). Example:
   3 Wheat (DumbValue 1) → maximum 10 coins.
7. Stand is not sold (9) and is empty (10).
8. A roadside shop object exists (11).
9. Enough stock in the chosen storage (12).
10. If advertising: a free ad token exists, or the advert cooldown has expired (13).
11. Feature `RoadsideShop` (14); item unlocked (16, with a special case 15 for
    some type-16 items).

Effects, in order:

1. Remove `quantity` from the chosen storage (reason 0x32).
2. Clear the stand, then store item, quantity and price (`0x589d20`).
3. If advertise: spend one ad token (1900030) if any; otherwise restart the
   advert cooldown timer (5 minutes, possibly scaled by a modifier). **No
   diamonds are spent here.** Set the stand's advertised flag and add 1 to
   AdsPlacedToNewspaperCount (1900028).
4. Greg timers ([Greg's purchases](#gregs-purchases-ai-buyer)): `AITimer[stand]`
   becomes −1 (unscheduled) because `AIBuysOneAtATime` is enabled; otherwise it
   would be the delay from `0x166a1e`. `AdTimers[stand]` becomes 180 minutes
   in ticks if advertised, else 0.
5. Daily counters: if the day index differs from 1900127, reset 1900128 to 0;
   then 1900128 += 1, 1900127 = today, 1900129 = max(1900129, 1900128).

Server implementation:

- Normal and helper stock are persisted separately and the field-6 selector
  uses the documented direction. The two helper maps and stand list are encoded
  in the avatar.
- Listing validation checks the supported item types, positive DumbValue,
  unlock thresholds and available unlock bits, quantity, total price and stock.
- Advertising consumes a token or starts the free cooldown, and the counters,
  AI scheduling and advert expiry use the persisted shop state.
- The unresolved item data-byte flag, special feed unlock details and exact
  advertisement modifier remain open. The running `FreeAdTimer` uses the
  server's existing `StartSeconds`/`TicksLeft` timer representation pending a
  client check.

## Command 31: collect a sold stand

Wire: `u16 stand index` (big-endian), `VInt tick`. Execute `0x302e88`,
validator `0x9762a`.

Checks, in order (failure code):

1. Game mode 1, 4 or 6 (1).
2. Stand index is inside the stand list (2).
3. A roadside shop object exists (3).
4. Feature `RoadsideShop` (4).
5. The stand is sold: buyer pointer set, buyer identity non-zero, item non-zero
   (`0x234596`). No code is written on failure.

Effects, in order:

1. Read the stand's total price.
2. Clear the stand (item, quantity, price, flags and buyer all zeroed).
3. FreeCash (1900131) += price (reason 0x6c). Cash is not touched, and nothing
   is multiplied.
4. RoadsideShopSoldGoodsValue (1900024) += price.
5. Profit tracker: update LastProfitDayIndex, ProfitToday and BiggestProfit
   (1900047–1900049) for today.

No goods and no XP are given. The server requires a nonzero buyer and credits FreeCash separately from Cash.
It preserves the FreeCash balance across subsequent roadside snapshots and
records the UTC day index using the same policy as Greg visit stock.

## How a stand becomes sold

Only `0x5bb7d2` sets a stand's buyer. It is called by command 47 (when the
player buys at Greg's) and by three server-to-client messages
(the type IDs, decoders and dispatch compares below were checked in the binary). None of these messages
carries an item, price or coins; the stand keeps its listing until command 31.

| Type | Body | Handler behaviour |
| --- | --- | --- |
| 23809 | VInt stand index, BE32 buyer high, BE32 buyer low | Own farm only (`0x6f3ab0`, mode 1). Sets the buyer on the player's stand `index`. Does not call the stand-updated listener, so the stand may not redraw until something else refreshes it. |
| 26837 | VInt stand index, BE32 buyer high, BE32 buyer low, BE32 seller high, BE32 seller low | Seller must be the current owner and the buyer must differ from it. Outside mode 1 it first raises the stand count to cover `index` (`0x12754e`). Sets the buyer, then calls the stand-updated listener (`vt+0x34`). |
| 23066 | Optional buyer ID, optional owner ID, then VInts: kind, quantity, amount, stand, an unknown value, item | Rejected in mode 1. Used while visiting another farm: the visitor's purchase result. Not a way to sell the player's own goods. |

Example 23809 body, stand 2, buyer `(0, 42)`: `02 00 00 00 00 00 00 00 2a`.

The login message 26017 can also deliver sold stands (the `sold` flag and
buyer ID in the stand list above). A fourth message, 21901 (VInt quantity, VInt
stand, VInt price, VInt item, then an owner ID), refills a stand on a farm being
visited. It is rejected on the own farm and sets no buyer.

The buyer ID is an 8-byte account-style ID; `(0, 0)` means not sold. Greg's own
identity in the client is `(0xFFFFFFFF, 0xFFFFFFFF)` (`0x368e9e` builds it with
`0x571d60(−1, −1)`; lead-checked). The stand screen that shows a buyer has not
been traced, so the on-screen result for any ID still needs a live check.

## Greg's purchases (AI buyer)

The client does time the AI purchase, then asks the server to carry it out
(the formula, the 12215 class and encoder, and the sender's stand choice
were checked against the binary). The buyer is
Greg: the config key is `MinTimeHoursGregComesToBuy`.

**Timers.** The RoadsideShop farm object (ctor `0x44f670`, vtable `0xb215a4`)
keeps two int arrays, one entry per stand, sized to stat 1900008 + 1900027:

| JSON key | Field | Meaning |
| --- | --- | --- |
| `AITimer` | `+0x74` | Ticks until Greg buys from this stand; −1 = not scheduled; 0 = due |
| `AdTimers` | `+0x80` | Ticks left on this stand's newspaper advert |
| `FreeAdTimer` | `+0x68` | Free-advert cooldown |

Ticks are the 66 ms timer ticks (`0x44197a`: `ticks = 15·s + trunc(10·s / 66)`).
The farm object saves and loads these keys (`0x2d9a98` / `0x1bef0c`). The
shipped AI farm `ai.json`, written by the client, shows the saved form in the
farm JSON `Objects` list:

```json
{"AITimer":[-1,-1,-1,-1],"AdTimers":[0,0,0,0],"Y":32,"X":12,"FreeAdTimer":{},"ID":3500000}
```

ID 3500000 is `roadside_shop.csv` row 0, at the `level_0.csv` RoadsideShop spot
(12, 32). The original starter farm resources contain no 3500000 object. The server
now includes one at this spot, and migrates older generated farms missing it.
Whether the client creates one when omitted remains unverified.

**Delay** (`0x166a1e`, no RNG), with `H = MinTimeHoursGregComesToBuy` = 4:

```
pct     = trunc(price * 100 / (DumbValue * quantity))
excess  = max(pct - 100, 0)
minutes = H*60 + trunc(excess * H*60 / 100)
seconds = minutes * 60
```

A listing at or below the item's value waits 4 hours. At the 360 % maximum it
waits 14.4 hours.

**Scheduling** (`0x44a75c`, own areas only). `AIBuysOneAtATime` is enabled in
`features.csv`, so command 32 sets the new stand's `AITimer` to −1 and Greg
handles one stand at a time:

1. If any listed, unsold stand has `AITimer ≥ 0`, do nothing.
2. Otherwise walk the listed, unsold stands by increasing index. Compute each
   one's delay and keep the **minimum delay**, but remember only the **first**
   eligible index. Give that first stand the minimum delay. (The index and the
   delay can come from different stands; this is what the code does.)

With the feature disabled, every listed stand gets its own delay instead.
Positive timers count down each tick (`0x2c56b8`), stopping at 0.

**Request** (`0x508aa4`). The client walks stands from the highest index down
and picks the first listed, unsold stand whose `AITimer` is 0 and whose `+0x11`
latch is clear. Further gates at `0x508b6e..0x508ba1` were not traced. It sets
the latch and queues **C→S 12215**:

| Order | Field | Width |
| --- | --- | --- |
| 1 | stand index | VInt |
| 2 | item global ID | VInt |
| 3 | quantity | VInt |
| 4 | total price | VInt |

The client does not mark the stand sold itself. If nothing answers, the stand
stays listed with the latch set until the next login.

**Advert timers** (`0x6c320e`): `AdTimers[i]` starts at
RoadsideShopStandAdvertisementLifeMinutes (180) when a stand is advertised. When
it runs out, the stand's advertised flag is cleared. Adverts do not shorten
Greg's delay in this code; they only matter for friends, who see advertised
stands in the newspaper.

## Server rule for Greg's purchases

Implemented from the static derivation and tested with synthetic encrypted
sessions. One real-client request has been recorded and answered; what the
client then showed remains unverified:

1. **On 12215:** check that the stand exists and is listed and unsold, and that
   item, quantity and price match. Set the buyer to Greg `(−1, −1)` and persist
   it. Then send **26837** with seller = the player's account ID, so the stand
   redraws. For a controlled fallback experiment, `--reply-every
   12215=23809:...` can override the default response with the matching stand
   index and Greg buyer ID. Coins still arrive through command 31.
2. **Offline:** the client's timers only run while it runs. To let Greg buy
   while the player is away, mirror the client: keep `AITimer` per stand,
   schedule with the one-at-a-time rule above, advance it by elapsed ticks
   (the same clock as other farm timers), and when it reaches 0 mark the stand
   sold to Greg. Then send it sold in the 26017 stand list.
3. **Consistency:** send the server's `AITimer` values in the 3500000 object's
   JSON so the client and server count down together.
   Otherwise the client restarts its own schedule from −1 at each login, which
   is harmless: a sold stand is no longer eligible.
4. **Deduplicate:** a 12215 for a stand the server already sold is a no-op.

## Player purchases and newspaper

The newspaper request (10219) returns up to 36 or 60 listings in 28054. The
server selects advertised, unexpired and unsold stacks belonging to other
accounts. A short list repeats in the client layout.

While visiting, command 242 asks to buy the displayed item from a stand.
The server checks the current stack, capacity, cash and eligibility, reserves
the listing and sends command 243 in 28430. Message 23066 updates the buyer's
view and reports a reservation conflict or coin shortage. If the stack
changed, 21901 refreshes it.

The matched 243 echo repeats the balance and capacity checks and atomically
transfers the goods and marks the stand sold. The seller receives 26837 if
their farm is active, and collects the proceeds separately with command 31.
Disconnecting before the echo releases the reservation.

## Open questions

- Whether the client creates the RoadsideShop object 3500000 when the server's
  farm JSON omits it, and what `FreeAdTimer` holds when running (it is `{}`
  when idle).
- The extra gates in the 12215 sender (`0x508b6e..0x508ba1`) and the call path
  that runs it each frame.
- Which reply the official server sends to 12215 (23809 or 26837), and how the
  stand shows Greg as the buyer.
- The one crop row `0x602476` excludes, and the item flag at data `+0x19`.
