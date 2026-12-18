# Roadside shop (player stands)

Evidence: static analysis of the Hay Day 1.43.150 x86 client (`libg.so`); no
live capture of these commands yet. Research reports:
`hayday-research/analysis/r55-a-cmd30.md`, `r55-b-cmd32.md`, `r55-c-cmd31.md`
and `r55-d-stand-json.md` in the research repository. Addresses are ELF virtual
addresses. Greg's AI shop (command 47) is a separate system; see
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

The stand list is grown, never shrunk, to that count with empty stands
(`0x164486`).

Probable cause of the live "one purchase unlocks five" report: new accounts are
sent no 1900008 stat, so the client counts 0 stands. On command 30 the client
goes 0 → 1, but the server reads the missing stat as 4 and stores 4 + 1 = 5.
The next login then shows five. A second mechanism exists: `0x12754e` raises
1900008 to `index + 1 − 1900027` when a server message references a stand index
beyond the count. Either way, the fix is to seed 1900008 = 4 at account
creation and treat a missing stat as 0, as the client does. Not live-tested.

## Stand record and how it reaches the client

Each stand is 0x14 bytes:

| Offset | Field | JSON key (debug save) |
| --- | --- | --- |
| `+0x00` | item global data ID (`type × 100000 + row`, e.g. Wheat 400001); 0 = empty | `Data` |
| `+0x04` | quantity | `Count` |
| `+0x08` | total price in coins (for the whole stack) | `Price` |
| `+0x0c` | pointer to the buyer identity (two 32-bit words, high then low); null = not sold | `BH`, `BL` (both, only when the buyer is non-zero) |
| `+0x10` | advertised flag (byte) | `Advertised` |
| `+0x11` | unknown byte, cleared with `+0x10`; never saved | — |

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

The server's own-home prefix sends this count as part of its opaque bytes
(currently 0). It sits after the stat containers decoded by `0x61e270` and
before the vector at body offset 372. Its exact byte position in the minimal
body has not been measured. This is why listings disappear on reconnect: the
server stores listings only in its replay metadata and always sends an empty
list.

The client also has a JSON form of the list, written by a debug save
(`Avatar.roadside_shop.Stands[]`, saver `0x43cbe0`, loader `0x341b8c`). No path
was found that reads it from the farm JSON blobs of 26017; do not rely on
putting it there.

## Command 30: buy an extra stand

Wire: `VInt tick` only (decoder `0x620336` calls the base tick decoder
directly). Execute `0x25109a`, validator `0x2eb6d4`.

Checks, in order (failure code in parentheses):

1. Game mode (context `+0x14`) is 1, 4 or 6; the mode values are not named (1).
2. A roadside shop object exists (2).
3. `1900008 + 1900027 < MaxRoadsideShopStandCount` (500) (3).
4. Two feature/owner gates, `0x579f40` on globals `+0x11c` and `0x12878e` on
   `+0x118`; meaning unresolved (4, 5).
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
1900145 = P + 2. The current server matches the price rule, but reads a
missing 1900008 as 4 (see above).

## Command 32: list goods on a stand

Wire (decoder `0x674ac2`, encoder `0x663352`):

| Order | Field | Width |
| --- | --- | --- |
| 1 | stand index | u16 big-endian (stream slot `+0x90`, `0x259990`) |
| 2 | item global data ID | VInt |
| 3 | quantity | u16 big-endian |
| 4 | total price | VInt |
| 5 | advertise | bool |
| 6 | alternate source | bool |
| 7 | tick | VInt |

Execute `0x3f5310`, validator `0x6d70ae`. Checks, in order (failure code):

1. Game mode allows it (1).
2. Stand index is inside the stand list (2).
3. Item resolves (3).
4. Item is sellable (`0x602476`: rejects boosters, type 17, and others outside
   a 38-type list) (4).
5. Quantity > 0 (5) and ≤ RoadsideShopMaxStackAmount, 10 (6).
6. Price ≤ `trunc(itemValue × quantity × 360 / 100)` (7), and price > 0 (8).
   `itemValue` is the item's `DumbValue` column (virtual `+0x44`). Example:
   3 Wheat (DumbValue 1) → maximum 10 coins.
7. Stand is not sold (9) and is empty (10).
8. A roadside shop object exists (11).
9. Enough stock (12). With alternate source off, stock is the sum of two
   storage buckets; with it on, the total minus those two buckets. Which
   storage each bucket is (barn, silo, or something else) is unresolved.
10. If advertising: a free ad token exists, or the advert cooldown has expired (13).
11. Owner gate `0x12878e` (14); item unlocked (16, with a special-case 15 for
    some type-16 items).

Effects, in order:

1. Remove `quantity` of the item (`0x2df270`, reason 0x32), or through
   `0x472f74` when alternate source is set.
2. Clear the stand, then store item, quantity and price (`0x589d20`).
3. If advertise: spend one ad token (1900030) if any; otherwise restart the
   advert cooldown timer (5 minutes, possibly scaled by a modifier). **No
   diamonds are spent here.** Set the stand's advertised flag and add 1 to
   AdsPlacedToNewspaperCount (1900028).
4. Per-stand bookkeeping in two arrays on the shop owner (`+0x74`, `+0x80`);
   meaning unresolved.
5. Daily counters: if the day index differs from 1900127, reset 1900128 to 0;
   then 1900128 += 1, 1900127 = today, 1900129 = max(1900129, 1900128).

Differences from the current server: it spends diamonds when no token is
left (the client uses the free cooldown and rejects when the cooldown is
active); it does not check the maximum price, sellability, unlock or stock
buckets; it skips the alternate-source case; it does not update the daily
counters; and it never sends the listing back at login.

## Command 31: collect a sold stand

Wire: `u16 stand index` (big-endian), `VInt tick`. Execute `0x302e88`,
validator `0x9762a`.

Checks, in order (failure code):

1. Game mode is 1, 4 or 6 (1).
2. Stand index is inside the stand list (2).
3. A roadside shop object exists (3).
4. Owner gate `0x12878e` (4).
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

No goods and no XP are given.

**How a stand becomes sold.** Only `0x5bb7d2` sets a stand's buyer. It is
called by command 47 (Greg's stand when the player buys) and from four places
in the server-message handler switch (`0x5517d3`, `0x55190f`, `0x553dfc`,
`0x553e30`). The client's AI visitor code only reads stands. So the player's
own stands are sold by a **server message**, not by a client timer or RNG. Which
message type it is, and its payload, is not yet identified. Until it is, the
server cannot make a sale happen in the client. The current server accepts
command 31 for any listed stand, without a sold check.

## Open questions

- Which server-to-client message marks a stand sold, and its payload
  (handler paths `0x5517b0`, `0x551887`).
- The exact byte offset of the stand-list count in the 26017 own-home body.
- Which storage buckets the two stock helpers (`0x52933a`, `0x250d3c`) read, and
  what the alternate-source flag means in the UI.
- The meaning of the owner gates `0x12878e` and `0x579f40`.
- Where the advert cooldown timer is saved.
