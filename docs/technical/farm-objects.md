# Farm object state

Notes on fields the client saves in the farm JSON (blob `c`, `Objects`) and
how the server must write them. Static analysis of the x86 `libg.so` unless
marked live-tested. See also
[end-client-turn-commands.md](end-client-turn-commands.md).

## Decoration storage (commands 93 and 4)

Stored decorations are quantities in the first avatar stat map delivered
by OwnHomeData (26017), keyed by their **data ID**. For example, stat
`300164 = 1` represents one stored Panda Statue. The stock is independent
of the farm's `Objects` list and the helper inventories. There is no
separate decoration-storage key in the farm JSON.

The `DecoStorage` feature is enabled in the shipped feature table. It
permits storing decorations (class 3), deco fences (48) and deco ditches
(170).

- **Command 93** receives the instance ID of a placed decoration. Replay
  increments its data-ID stock by one and removes the addressed object,
  preserving the order of the remaining objects and the live per-class
  instance allocation counter. No currency or XP changes.
- **Command 4** is used for both purchases and placement from storage.
  If the item is storable, DecoStorage is enabled and its stock is
  positive, replay consumes one stored item and places the object with
  the supplied coordinates and orientation. It bypasses coin, diamond
  and voucher charges, BuyExp and MoneySpentOnDecorations. When stock
  is exhausted, ordinary purchase rules apply.
- The second VInt in command 4 identifies an existing instance to replace
  (`-1` for no replacement). Storage placement uses the same wire format
  as a purchase. Support for replacing an existing instance remains open.
- Reload reconstructs instance IDs in Objects order. The live counter
  continues increasing after removal and subsequent placement.

The client refuses some storage requests with error code 3. Its precise
eligibility condition remains unresolved; replay checks the feature,
the target's existence and its class. Local tests cover saving stock,
encoding it into the first 26017 stat map, storage and placement after
reload, and paid purchases after stock is exhausted. The user confirmed
decoration storage works in a live client test on 2026-12-19; the exact
items and test steps were not specified.

## Temporary shop object placement (command 4)

The second packed boolean in command 4 requests temporary shop object
placement. The client registers the `TempShopObject` feature at 0x5ad6a0;
the shipped feature table disables it. Validator 0x4533a6 returns error
0xb when this boolean is true and the feature is disabled. Server replay
rejects this flag before creating or charging for an object. A false flag
follows the ordinary purchase and placement path.

Static analysis of the feature-enabled path (0x406682–0x406694) shows
that temporary placement would take effect only when the flag is true
and the normal placement check fails. The client creates and marks the
object (0x4067b1), notifies the UI and returns success (0x406925–0x40694c),
bypassing the storage check, price, XP and spend tracking. The strings
`addAvatarDataObject with temp shop object` and `All decos to shop`
suggest the flag would allow decorations to be parked in the shop for
free when they cannot fit on the farm. This purpose is inferred; the
feature gate and execution branch are established by static analysis.

## Fruit trees and berry bushes (class 62)

The `fruit_trees` table groups one named tree row with its subsequent unnamed
phase rows. The three phases yield 2, 3 and 4 fruits, respectively. The
corresponding `fruits` row supplies the unlock level, item and pick XP; the
named tree row supplies the purchase price, removal tool and clear XP. Growth
uses the phase row's `TimeMin` and `InstantComplete`.

| JSON key | Meaning |
| --- | --- |
| `Phase` | Current harvest phase, from 0 to 2. |
| `GrowTimer` | Growth timer, `StartSeconds` and `TicksLeft` (66 ms units). Present while growing. |
| `Fruits` | One boolean per ripe slot. False means available, true means picked. Omitted while growing or exhausted. |
| `RState` | 0 = unused help, 1 = help requested, 2 = helped, 3 = help accepted. |
| `HID` | Help request key, farm clock times 1000 plus tick (32-bit arithmetic). |
| `RH`, `RL` | Helper account ID high and low words. Saved while helped or while eligible to send a thank-you. |
| `GiftTimer` | Thank-you timer after accepting help, when Gifting is unlocked. |
| `Gifted` | Thank-you sent flag. |
| `DestructionStarted` | Removal initiated by command 60. |

Command 4 plants the tree and starts phase 0. Online and offline timer expiry
fills the appropriate number of ripe slots with false. Command 59 charges
the proportional diamond cost using the unboosted phase time and then ripens
all slots. Command 62 checks silo room and credits the fruit, its base XP and
the appropriate fruit or berry counter. The last pick of each of the first
two phases immediately starts the next phase. A tree with finished growth,
no available slots and the final phase is exhausted. An exhausted tree can
be cleared with command 60 (consumes the tool) and command 61 (credits XP,
forest bonus drop and removes the tree).

Command 65 saves an owner help request with RState 1 and HID. Command 63 is a
visitor-only action: on an exhausted requested tree it records the helper,
starts growth in the visitor's copy and awards the visitor XP and a revival
counter. Message 23591 sets the owner's tree to RState 2 with the helper,
leaving growth to command 66. Message 21817 sets the same state and starts
growth in other visitors' copies. Both look up the tree by HID. Command 66
accepts a saved helper, sets RState 3, clears HID and starts the last growth
again. The tree can therefore supply up to 13 fruits with help. Gifting
opens a thank-you timer when unlocked. The server persists cross-account revival
and sends the matching notification to the owner or other visitors. Command
102 marks the tree thanked and creates a letter for the helper. Revival
includes the modeled XP booster. The real-client revival and mail paths
remain unverified.

Older server saves used inverted fruit slots and a private `Timer` and
`RefillFruits` in `ObjectStates`. On load the server converts that metadata
into `GrowTimer`, inverts legacy slots, and removes obsolete tree metadata.
The slot count identifies a phase where possible; otherwise phase 0 is
assumed for legacy data. An old completed first harvest starts phase 1.
A legacy own-farm `Revived` marker cannot establish a real helper identity.
Client-native saves use their original boolean interpretation, and a
missing or non-boolean slot counts as picked. If such a tree has finished
growth, no available slots and a non-final phase, loading advances growth
as the client does. A timer that expires during offline catch-up is saved
with its ripe slots before delivery, so the client can harvest that phase.

## Barn and silo capacity

Static analysis of the x86 client establishes that the capacity and usage
calculations read the player's avatar rather than farm objects. The server
shares the same capacity lookup between storage validation and the turn
checksum.

| Storage | Avatar rank stat | Capacity table |
| --- | --- | --- |
| Silo | SiloRank (1900006) | `silos.csv` |
| Barn | WarehouseRank (1900007) | `warehouses.csv` |

Capacity is the `Capacity` value at the zero-based row
`clamp(max(rank, 1) - 1, 0, lastRow)`. A missing or zero rank gives the
first row (50 units); ranks 2 and 3 give 75 and 100. The farm object's
`Rank` and the presence of the barn or silo object do not affect the
calculation (native readers 0x2cb1f6 and 0xf9750).

Usage is the sum of avatar inventory counts for the following fixed data
types (the data ID divided by 100000).

- Silo (0x14c154) — 4 (crops), 61 (fruits).
- Barn (0x6b1150) — 15, 16, 22–30, 38, 60, 64–66, 69, 75, 82, 84,
  101, 109, 117–119, 121, 129, 145, 150, 152, 153, 166–169, 176, 177,
  202 (38 types).

Decoration stock, achievement cells, currencies, special item storage and
helper inventory do not contribute to these sums. Ordinary production and
animal collection and Greg purchases check the requested amount against
remaining space. Mystery-box eligibility checks whether at least one unit
of space is available. Additional action-specific overflow and special
inventory rules remain to be established.

## Production building state

Class-6 buildings store purchased queue capacity in their own `Rank` key.
Missing `Rank` means 1; omit it for buildings with no purchased slots.
Capacity is base `Slots` from the first row in `processing_buildings.csv`
plus `clamp(Rank, 1, M) - 1`. A Bakery with `"Rank": 2` therefore has
3 slots (base 2 plus 1). No avatar stat is involved.

Command 11 type 0 charges diamonds from the `Price` continuation row at
index `rank - 1` and saves `Rank = rank + 1`. Bakery purchases cost 6, 9,
12, 15, 18, 21 and 24 diamonds. The server clamps rank to the CSV block row
count and rejects further purchases at that rank. This interpretation of
maximum rank M remains inferred; the client HUD hides the button at
9 slots. Slot state, prices and command type come from static analysis.

Command 10 checks the active production count against this capacity before
consuming ingredients. The same calculation applies to classes 6, 100 and
106, using the addressed building’s data table. A separate validation checks
the number of finished products against `MaxSurplusProductionGoods` (50 by
default). The native predicate at 0x70ca70 reads active and finished list
counts separately through 0x334ecc and 0x483dbe; the configuration loader
at 0x13c7ac–0x13c7d1 identifies the finished-product limit. Both checks precede
automatic collection. A rejected command leaves its ingredients and queue
untouched. Existing over-capacity saves can finish or collect their queued
items and must return below the limit before adding more.

The exact native maximum rank and any separate nine-slot command limit
remain open. The capacity checks have local regression coverage; further
client verification at the limits remains outstanding.

Building-level `ProductionTime` holds [mastery](#building-mastery) minutes. It is
not the slot count and is distinct from the per-entry `ProductionTime` below.

## Production queue entries

Machines keep `ProductionList` with `Productions` (queued or running) and
`FinishedProductions`. Each queued entry has these keys:

| Key | Meaning |
| --- | --- |
| `ID` | Product data ID |
| `Timer` | Production timer |
| `HelperType` | Which helper queued the item. **Omit the key for items the player queued.** |
| `BoosterID` | Booster applied, if any. Omit when none. |
| `ProductionTime` | Full production time, seconds |
| `ReducedProductionTime` | Time after reductions, seconds |

### HelperType

- Loader (`0x5fb406`): reads `HelperType` and accepts only 0 or 1; any other
  value keeps the default.
- Saver (`0x2eb3fa`): writes `HelperType` only when the field is not −1, so
  −1 (key absent) means "queued by the player".
- Helpers (texts.csv): `TID_HELPER_CARETAKER` = **Rose**; the other helper is
  Ernest. Value 0 is Rose. The mapping of 1 to Ernest is inferred.

Writing `"HelperType": 0` makes the client show Rose's portrait on items the
player queued (live-observed). The server's `start_production`
(`src/replay/production/`) omits both keys for player-queued items with no
booster. The client saves `BoosterID` only when a booster is present
(`0x2eb436`). Existing saved queue entries are not rewritten.

## Farm helper walking

Rose (Caretaker) and Ernest (Miller) have session-local character state in
class 181. The client adds any missing characters on its first tick, even
below the helpers' unlock level. Saved characters keep their farm-list order;
missing ones are appended Miller first, then Caretaker. A character the client
adds starts at position (0, 0), a saved one in the middle of its tile. Positions,
paths, idle timers and the reappearance flag reset on every farm load and
are never written into the saved home.

The walking gate opens in helper states 2, 3 and 4, except when an offer in
state 3 or 4 has been declined. The characters wander near their configured
production buildings, return home when blocked or full, and wait at home
after a hire expires. Their decisions use current orders, helper inventory,
main storage, queued products and fed animals. Order targets compare against
that helper's inventory alone. Ingredient checks count main stock plus the
helper map associated with the ingredient's type: Ernest can use milk stored
by Rose. Native ingredient lookup (`0x1f35a0` through `0xb0f14`) confirms this
cross-helper availability. Crop ingredients retain a reserve of ten when
deciding whether work is possible. Feed does not count toward Caretaker
storage capacity.

Replay uses the same occupancy grid and ordered walk regions as pets. Region
queues retain duplicate tiles because their order and length determine the
random destination. A grid rebuild replans a helper's active path to its
existing endpoint when the regions still match, or clears it otherwise. The
movement constants come from `helper_characters` resources. Destination and
idle choices consume the farm's shared random stream; pathfinding and walking
do not.

Fast character movement runs on every logic tick. On odd ticks, production
and animal timers advance before the helper house works; then both characters
make their slow decisions in list order. Replay interleaves those passes so
same-tick work and hire expiry affect the next decision. Checksum mismatches
are reported while helpers are active, using the same reporting rule as other
farm activity.

Local validation includes predicate and tick-interleaving tests and an
optional native-trace comparison enabled with `HELPER_WALK_FIXTURES`. The five
trace cases cover 58,000 ticks and 386 helper draws, matching character modes,
timers, draw order and positions while stationary. Those traces supply the
native RNG state at helper pass boundaries, so they establish helper behavior
without proving the full farm's combined random stream. Live-client walking
and checksum parity remain unverified, as do the native reference's unlocked
expansion and whole-map fallback cases.

## Building mastery

Classes 6, 100 and 106 earn up to three stars from their production time. The
`BuildingMastery*` columns of the building's table give the hours, bonus and
diamond price of each star. The `BuildingMasteries` feature unlocks at level 15.

A building saves its own minutes in `ProductionTime`. Stars depend on the sum
over all buildings with the same data ID (`0x526170`, `0x5aab82`).

- **Progress:** a production adds `StartSeconds / 60` minutes when it leaves
  the queue, also when finished with diamonds (`0x4a917c`, `0x1ebf30`). The
  timer of the new head then restarts with the current star and booster.
- **Speed:** a new timer takes `seconds * (100 + percent) / 100`. From 60
  seconds up, it is rounded down to whole minutes, at least one (`0x1e305a`).
  Boosters apply afterwards.
- **Truck orders:** each good adds `amount * OrderPrice * percent / 100` coins,
  and the same with `OrderExp` for XP, at least 1 per good. The sums are scaled by
  `100 + CashExpMultiplier` and `100 - CashExpMultiplier` percent (`0x1fff5c`,
  `0x4f3afc`). The truck keeps them in `BonusCash` and `BonusExp`. Boosters do
  not raise them.
- **Buying a star (command 96):** costs `price * missing hours / hours between
  the stars`, at least 1 diamond (`0x2c4504`). The missing minutes go to the
  addressed building.
- **`MasteryUpgraded`:** makes the client announce a new star, after which it
  clears the flag (`0x3e84f4`). The server sends it only for stars gained
  offline.

The star, price and speed rules match the client's own code run in an
emulator. Mastery has not been tested in a live game.

## Dock

The dock is class 56 (`docks.csv`), fixed at (-4, 13). Command 4 with data ID
5600001 (`Pier`) and the broken dock 5600000 as the replaced instance starts
the repair once the `Boat` feature unlocks at level 17. It costs 14000 coins
and places construction site 2100005 for 32 hours. Commands 16 (68 diamonds for
the full duration) and 17 (27 XP) finish it like any other construction. As
with the mine, the client creates the broken dock on load when the save has none.

Claiming the dock also adds the boat (5800000) in state 7, so its first
[order](#boat-orders) is made in the same tick, after the ambient step.

A recorded level-17 session that repairs, speeds up and claims the dock matches
the client's turn checksums, including the turns after the claim.

## Ore mine

The mine is class 63 (`mines.csv`), with rewards in class 64
(`mine_goods.csv`). The fixed farm position is (18, −3). Class 148
(`gatherer_mines.csv`) describes the Dandelion nectar bush, whose actions are
handled by commands 59–61.

| Data ID | Object | Meaning |
| --- | --- | --- |
| 6300000 | Mine | Broken mine, repair price 21000 coins |
| 2100006 | MineConstruction | Construction site targeting 6300001 |
| 6300001 | RepairedMine | Repaired mine, 36-hour construction time, 28 construction XP |

Command 4 replaces the broken mine with the construction site once the Mine
feature unlocks at level 24. Older saves can omit the broken mine because the
client creates it on load. The server accepts its initial instance at the fixed
position in that case. Command 16 can speed up construction using the ordinary
proportional diamond cost (full duration costs 71 diamonds). Command 17 claims
the finished mine and gives 28 XP without incrementing construction counters.
The exact command-4 replacement fields are inferred from the fixed-building
repair flow.

### Mining (command 64)

The mine stores a signed 32-bit `RandomSeed` in its object JSON alongside
`ProductionList`. A missing or zero seed initializes from the farm clock sent
in OwnHomeData (26017), including on a fresh claim. The exact client
initialization moment has medium confidence. Subsequent tool uses advance the
private xorshift (13/17/5) state and save it with the queued rewards.

The client validates command 64 in this order.

| Failure code | Required condition |
| --- | --- |
| 1 | Own-farm mode |
| 2 | Known tool from table 22 |
| 3 | Mine feature unlocked |
| 4 | Repaired mine |
| 5 | Fewer than `MaxSurplusProductionGoods` (50) finished entries |
| 6 | At least one of the tool in inventory |

An accepted use can exceed the surplus limit. Each use consumes one tool and
performs exactly one diamond draw followed by one draw per ore, in table order.

| Tool | Data ID | Ores | Bonus diamond chance |
| --- | --- | --- | --- |
| Dynamite | 2200000 | 2 | 6% |
| Demolition Charge | 2200001 | 3 | 9% |
| Shovel | 2200004 | 4 | 12% |
| Pickaxe | 2200005 | 5 | 10% |

Known tools absent from the mine's tool rows (Axe and Saw) have zero base
reward and zero diamond chance, but still consume a tool and a diamond draw.
Ore selection uses the level-unlocked rows in table order with these weights.

| Ore | Data ID | Unlock level | Weight | Collection XP |
| --- | --- | --- | --- | --- |
| Silver | 6400000 | 24 | 3 | 5 |
| Gold | 6400001 | 24 | 2 | 6 |
| Platinum | 6400002 | 24 | 1 | 7 |
| Coal | 6400003 | 33 | 2 | 3 |
| Iron | 6400004 | 34 | 2 | 4 |

A successful diamond roll adds a `FreeDiamonds` entry (1900015) ahead of the
ores. The first reward uses a one-second timer (15 timer ticks); the remaining
entries have zero duration and become finished in order. Command 13 collects
one finished entry per call. Ores require barn space, give one unit and their
collection XP, and increment the corresponding row of `MineProducts`. The
bonus diamond credits the diamond balance and leaves `MineProducts` untouched.

The `MiningMoreOres` booster adds one ore per 100 percent, with `BoosterID` on
the additional entries. Active booster storage is unresolved, so replay
currently produces the base yields. Possible inclusion of the mine seed in
the turn checksum remains unverified. These rules come from static client
analysis and local replay tests; live mine repair and mining remain unverified.

## Crop fields (growth timer)

Static analysis of the x86 APK. The server behaviour below has been
live-tested: growth stays in sync across reconnects, and speed-up costs match
the client.

### JSON format

The field saver is `0x237a2a` (vtable slot +0x54) and the loader is
`0x44bfe4` (slot +0x60) (High). Keys: `ID`, `X`, `Y`, `Timer`, plus the
optional `Mirrored` and `BoosterList`.

| Timer key | Meaning |
| --- | --- |
| `StartSeconds` | Total growth duration in seconds. This is a duration, not a timestamp. |
| `TicksLeft` | Remaining simulation ticks (about 66 ms each): `trunc(1000*s/66)` |

- The saver writes `Timer` only when `TicksLeft > 0` and the field's flags are
  clear. A field with no `Timer` is a finished (ripe) crop (High).
- A missing `Timer`, a non-object `Timer`, or missing members all load as 0,
  which also means ripe (High).
- The 66 ms tick conversion was live-confirmed: server-simulated growth stays
  in sync with the client.

```json
{"ID":400001,"X":19,"Y":20,"Timer":{"StartSeconds":120,"TicksLeft":1818}}
```

That is a growing field. The same object without `Timer` is ripe. Wheat being
data ID 400001 has not been independently confirmed.

### Planting and ripeness

- **Planting (command 1):** jump case `0x53bb80`, decoder `0x700060`, handler
  `0x6ae562`. The timer is initialised by `0x611c94` → `0x61d094`, and
  `0x44197a` converts seconds to ticks (High).
- **Duration:** `0x4e31fe` computes `TimeMin*60 + TimeSec`. An optional
  modifier is applied, and what that modifier is remains unknown (High).
- **Ripeness:** predicate `0x2e7364` treats a crop as finished when its ticks
  left are ≤ 0, or when `StartSeconds` is missing or 0. Progress is counted in
  ticks, not compared against a timestamp (High for the predicate, Medium for
  the whole trigger chain).
- **Command 24:** this command does more than notify. Handler `0x16432a`
  (call site `0x1643c0`) gets the timer through `0x6011ea` (`field+0x50`), then
  sets `TicksLeft` to 0 through `0x6a7fe8` (High). See
  [command 24](end-client-turn-commands.md).
- Q2's `+0x54`/`+0x58` are the same fields as `Timer+4`/`Timer+8`
  (`StartSeconds`/`TicksLeft`).

### On reload

- The loader copies `TicksLeft` as-is. It reads no clock and subtracts no
  elapsed time (High).
- The per-field update `0x169192` → `0x1f38a2` lowers the remaining ticks by a
  delta (High).
- A bulk update chain (`0x4aae32` → … → `0x563ce4`) can also advance timers.
  The live test shows a normal reconnect does not apply offline time a second
  time on top of the server's.

The loader expects the server to supply the remaining ticks, so the server
applies offline catch-up itself (live-confirmed).

### Server behaviour (live-tested)

- **Planting (command 1):** sets
  `Timer: {StartSeconds: TimeMin*60 + TimeSec, TicksLeft: trunc(1000*s/66)}`.
  The client's optional duration modifier is not modelled.
- **Growth:** field timers advance with turn ticks during play, and with wall
  time (`elapsed_home`) on load. A crop that reaches 0 loads as ripe.
- **Speed-up (command 24):** costs diamonds, then removes `Timer`. The cost is
  `ceil(InstantComplete * remaining_s / total_s)`, at least 1, and free below
  level 3 (`FREE_DIAMOND_SPEED_UP_BEFORE_LEVEL`). This is the same formula as
  for animals and production. The diamond balance matched the client's in a
  live test. With too few diamonds the command is rejected and the timer
  keeps running.
- **Server already counts the crop as ripe:** when a speed-up or harvest
  arrives and the server's timer has already run out, nothing is charged. A
  warning is logged.
- **Harvest before the server's timer ends:** the harvest is still credited,
  because the client is authoritative. A warning reports the remaining ticks.
- Fields planted before this change have no `Timer` and stay ripe.
- Still not modelled: the client's optional duration modifier (possibly a
  field booster). Boosted crops may grow at a different speed on the server.

## Truck order board (object 3200000)

`Seed` plus nine `Orders` slots. An active order has `Lvl`, `Cash`, `Exp`,
`CashExpMultiplier`, `Datas`, `Amounts` and `Receiver`; an empty slot has
`Lvl` and `Timer`. Newly generated orders also carry `"New": true`.
The key is omitted once an order has been seen.

- **`Receiver` is a global ID**, `3400000 + row` of `orders.csv` (kind 34),
  as in every client-written farm we have. Writing the bare row index makes
  the client show every server-generated order as "Kindergarten" (row 0)
  (live-observed). The client picks free receivers by `Receiver % 10`, so
  both forms pick the same receivers; only the display is wrong.
- **Generation (live-tested):** ordinary order generation has matched the
  client for completions (28) and trash followed by diamond speed-up (27,
  29). The former receiver mismatch is addressed in the generator:
  `0x63bacc` uses the available-receiver list to bound the random index,
  then indexes the receiver table directly, rather than selecting that
  entry from the available list (GDB finding recorded in the code).
  Receivers can therefore repeat. The 2026-12-12 Waydroid test matched a
  replacement for School requiring 23 wheat and paying 31 coins / 30 XP;
  the client and saved order agreed on its receiver, goods and payout.
- **Refill time:** the slot timers lose one unit per odd world tick, not one
  per 66 ms. The order is generated in the odd tick that ends the timer
  (0x6b85b2). Commands 28 and 29 generate it at once.
- **Vouchers:** from level 20, a special order (`special_orders.csv`) comes
  with a voucher. The client picks it by `Probability` with one draw from the
  shared world RNG (0x4baad8, called at 0x335475), so a missed voucher shifts
  every later prediction. In a timed refill the draw comes after those of the
  farm animals and before Tom and the pets. The order saves the voucher's type,
  counted from 1, in `Voucher`. Command 28 moves it to `ItemGlobalID` on the
  truck, and collecting the reward pays one voucher. Running the client's code
  on a recorded session confirmed the draw, the type and the payout.
- **Mark orders as seen (command 26):** the client executor (0x6c1ea4)
  looks up the class-32 board by instance ID. Its validator (0x31a7ce)
  requires world state 1, 4 or 6, an existing board and at least one
  occupied slot with the new flag set. The scan (0x4a5878) clears the flag
  at order offset +0x28 for every new order. The order loader (0x2002d6)
  defaults that flag to zero, and the saver (0x5b0dbc) writes `New` only
  when true. Generation (0x3b223e) sets it; the card state picker (0x559e96)
  selects state 2 for new orders, likely the new-order badge.
  Server generation sets `"New": true`, and replay removes the key from
  active slots on the addressed board, including any orders whose cooldown
  expired by the command tick. Already-seen orders and legacy
  saves without the key are handled as a no-op. This effect is limited
  to the flag. Local regression tests cover generation and replay; the
  user confirmed command 26 works in a live client test on 2026-12-19.
  The exact test steps were not specified.
- **Pending truck reward:** the client keeps the reward of the last
  completed order until the next completion (28) or collection (41). The
  truck (object `200000`, `LogicCar`) saves this payout in `Cash` and `Exp`
  (native save `0x71ba3a`, load `0xe206e`). Missing reward keys load as zero;
  loading does not grant the reward. The server mirrors
  `replay_state.OrderReward` onto this object in the delivered farm.
- **Truck travel:** state 1 is parked, 2 outbound, and 3 returning. A live
  timing probe measured 441 outbound ticks and 576 return ticks at 30 Hz
  (33.9 seconds total) on the standard level-7 farm. Replay tracks these
  legs separately from the 66 ms crop timers, in `replay_state.TruckTravel`
  (remaining time in units of 1/30 ms). Turn ticks advance it directly;
  offline catch-up advances it with the existing saved-time clock.
- **Truck movement on reconnect:** the native saver maps state 2 to 3,
  and the loader resets the travel counter. Accordingly, a still-active
  trip loads in state 3 and restarts the 576-tick return leg; an elapsed
  trip loads parked in state 1. Legacy rewards without travel metadata
  remain parked. Arrival does not pay or discard the pending reward.
  The durations depend on path lengths; other farm layouts are not yet
  measured. Local replay tests cover travel boundaries and offline/reload
  behavior; live verification of this implementation remains pending.
- **Collection:** command 28 pays the previous pending reward before
  consuming the next order's goods and storing its payout. Command 41 pays
  the pending reward without checking movement state. The native payout
  clears the ordinary reward fields without changing movement state; the
  server clears `OrderReward`, removes the truck's `Cash`/`Exp` without changing
  its travel state. Repeated collection grants nothing. Bonus rewards
  and payout booster modifiers remain unmodeled.

**Live reward checks (2026-12-12, x86 build 1598):** using an isolated copy
of a level-7 farm, a delivery staged 42 coins / 84 XP while client and
server stayed at 64 coins / 178 XP. Reconnecting preserved that payout;
collection brought both to 106 coins / 262 XP. A second tap emitted no
second collection, and another reconnect retained the cleared reward and
balances. A later delivery staged 13 coins / 21 XP; submitting the next
delivery collected that reward, bringing both to 119 coins / 283 XP while
staging the new 40-coin / 23-XP payout. Trashing a level-7 order started a
four-minute cooldown; diamond speed-up charged three diamonds on both
sides and generated the matching replacement described above. A level-6
order's three-minute cooldown also expired naturally into the same
Kindergarten order on both sides: four sugarcane and four eggs, paying
51 coins / 47 XP. Test goods
were added only to the isolated farm copy for the consecutive deliveries.
Opening the board also emitted command 26, subsequently identified by
static analysis as marking orders as seen. These checks covered ordinary
rewards and replacement; bonus/item rewards, boosters and level-up
transitions remain outside their scope.

## Mirrored objects (command 53)

Objects carry `"Mirrored": true` when flipped; the key is absent otherwise
(Greg's farm uses it). Flipping swaps the footprint's width and height.

## Mystery boxes (commands 44–46 and 48)

Class 53 contains the 2×2 boxes defined in `mystery_boxes.csv`, with data IDs
`5300000 + row`. The client spawns them locally. Each spawned instance has a pre-rolled reward selected
from the table using the spawner's private RNG, seeded from the avatar stat
`MysteryBoxRandomSeed` (1900094). The reward amount and item are held at
object offsets +0x50 and +0x6c.

The server reconstructs an unknown home-farm box instance when it receives
command 46 and selects its reward using the private RNG. It models the
following lifecycle.

| Command | Replay effect |
| --- | --- |
| 46 | Reconstructs a client-spawned box if necessary and checks its lock once. |
| 44 | Prepares the reward and diamond cost, removes the box, and updates the spawner and free-open cooldown. |
| 45 | Discards a checked box, updates the spawner, and preserves the cooldown. |
| 48 | Deducts the prepared diamond cost, credits the reward once, and advances the private RNG seed. |

Class 54 is the spawner object. Its saved state includes `Timer` (count-up),
`LastOpened` and `OpenedBoxTimer`, with corresponding friend variants.
The 24-hour free-open cooldown advances across turns and reconnects.
Server reconstruction uses `GoodGlobalId`, `GoodAmount` and `DiamondCost`
on the reconstructed box. The pending opening and special reward
entitlements use replay metadata.

The shared-world lock draw, exact client eligibility and special reward
storage still have unresolved behavior. For the full RNG, timer, reward,
reconnect and verification details, see [Mystery box replay](mystery-boxes.md).

## Tom (objects 7000000 and 7100000)

Tom unlocks with the `Boy` feature (level 14). The client creates him and his
box (`BoyBox`, tile 26,33) when an unlocked farm loads without them. When the
level is reached during play, he waits locked until command 33. The values
below come from `boy.csv`; its three rows are the three offers and hire options.

| Key | Meaning |
|---|---|
| `State` | See below; the client derives Tom's position from it on load |
| `HireTimer`, `CooldownTimer` | Remaining hire and rest |
| `OfferTimer`, `IntervalOfferTimer` | Running promotion, and time until the next one |
| `FoundItemID`, `FoundItemAmounts`, `FoundItemPrices`, `SelectedIndexToBuy` | Current offers |
| `HireEnded`, `IntervalOfferActive` | A promotion is due; the running one came from the interval |
| `ItemID`, `Count` (box) | Goods waiting for collection |

| State | Tom |
|---|---|
| 1, 2 | Walks in, then waits for the free first hire |
| 3 | Idle, or standing with offers |
| 10, 11 | Searches, then returns with offers |
| 4, 5 | Leaves to buy, then brings the goods to the box |
| 12 | Goods collected (until command 75) |
| 6, 13 | Rests, or sleeps without a hire |
| 14 | Promotion: offers a hire at `DiscountHirePrice` |
| 9 | Locked (saved as 1) |

### Offers

For each row, in order, the client makes two shared world RNG draws when the
search starts (`0x5c92bc`), before Tom leaves:

```text
quantity = ItemCountMin + draw(ItemCountMax - ItemCountMin)
percent  = 100 - ItemVariance + draw(2 * ItemVariance)
total    = max(1, percent * PriceCoefficient * DumbValue * quantity / 1000)
```

A bound of 0 does not advance the generator, so a search advances it five
times. All sellable goods, crops included, are priced by `DumbValue`.

### Time

Tom moves 75 units per tick in a straight line, so each trip takes 519 ticks
out and 519 back. His timers count 66 ms units. The cooldown starts with the
purchase (`CooldownMinutes`) or rejection (`CancelMinutes`). A hire that ends
also ends the rest, but not an errand.

A promotion lasts 10 to 15 minutes (one draw of 300). It starts when a hire has
ended and Tom is idle with an empty box, and every `OfferIntervalDaysMin` days
without a hire. When it runs out, a balloon is created, which draws once more
(180) unless there already is one.

The client does not advance his timers on load, so the server does. Promotions
that would have passed unseen are skipped.

### Verification

Walking times, timers, hire prices and 120 offers for 12 items match the
client's own code. In one live session at level 14, turn checksums matched through
the free hire, the search and the walks, and the purchase left the same coins as
the client showed. Not modelled: boosters that
shorten the rest, and whether a balloon is already present for other reasons.

## Bonus drops

Collecting can drop a tool or an expansion item from the `events` table. The
client runs one rule (`0x679caa`) after the action's XP:

| Action | Commands | Counter | Raised by |
|---|---|---|---|
| Harvest | 22 | `CounterFieldCollect` | 1 |
| Animal good | 14 | `CounterAnimalCollect` | 1 |
| Obstacle or dead tree | 20, 61 | `CounterForestCollect` | 1 |
| Woken pet | 87, 89 | `CounterAnimalCollect` | `SpecialDropCounterIncrease` of the pet |
| Finished product | 10 (automatic collection), 12, 13 | `CounterProcessingBuildingCollect` | 0 |

1. If the counter is below the level's `EventCounterClicks`, raise it and stop.
   Finished products never raise theirs, so they only drop when a saved
   counter is already full.
2. Otherwise make one shared world RNG draw over the total weight of the
   unlocked items (`UnlockLevel`), in table order. The weight column is
   `Group(1 + avatar ID low word mod 27)`.
3. If `DailyEventCountToday` has reached the level's `MaxEvents`, or storage has
   no room, nothing is awarded and the counter stays full. The draw has already
   been made, so every further action draws again.
4. Otherwise award `GoodAmount`, reset the counter and update the
   `DailyEventCount...` stats.

The client does not report which item it picked. The server makes the same draw
in its world RNG prediction and credits the item once the turn's checksum
confirms that prediction. An unconfirmed drop stays in `PendingDrops`, where it
can cover a later missing tool. Commands whose world RNG draws are not modelled
yet can cause a turn to be unconfirmed.

The draw and the selected items were checked against the client's own code. One
animal drop at level 9 was also checked against recorded client checksums. The
daily limit, full storage and dead trees are based on static analysis. The
sanctuary commands that use the same rule are not implemented.

## Boat orders

At farm load from level 17, the server supplies object 5800000 at (-10,-10)
with a complete order in state 3. Its initial private seed comes from the
farm clock. Later orders continue from `boat_order.RandomSeed`. The avatar
stores the crate count, help count, streak, score and special-boat calendar.
The account store saves a new boat or offline payout before sending the home.

| State | Transition |
| --- | --- |
| 7 | Generate the first order on the next tick and enter 3 |
| 3 | Dock after 400 ticks |
| 4 | Pay each filled crate immediately. Send or expire into 2 |
| 2 | Generate the next order on the next tick and enter 5 |
| 5 | After 400 ticks enter 1, or 3 if accelerated |
| 1 | At Eta enter 3 |

StateTimer counts up at 30 Hz. Offline catch-up adds two ticks per 66 ms.
A docked expiry pays a full order once or resets the streak. It carries
excess time into state 1 and defers generation to the first live tick.
Commands 55–58 cover sending, filling, discarding and accelerating.

Crate generation uses level ranges, ordered goods tables and the boat
blacklists. Stay time uses a separate difficulty-seeded draw and a world
draw. Vouchers start at level 20. Replay takes boat draws after the ambient
step on a shared tick. That ordering still needs a client comparison.
Server metadata `ActiveBoosters` accepts records with booster data `ID` and
Unix-second `ExpiresAt` for FasterBoat and EasierBoat. Activation and inventory
are separate work. Normal farms lack a SanctuaryManager. For custom homes
with one, the capacity estimate uses 432 slots less PendingBoatPieces and
does not account for owned animals or other pending prizes. Calendar events
are not generated.

### Help requests and timed offers

Commands 91 and 259 use scope 1 for general requests and 2 for neighborhood
requests. The avatar carries boat and truck requests in lists 12 and 17.
BoatHelp metadata stores crate and scope until the next order. The first
wire value is provisionally zero. Truck orders store HID and HRD and the
board tracks daily usage. The server settles validated boat and truck help
on the helper’s matching echo. The remaining truck goods eligibility
rules need real-client validation.

Command 97 uses stats 1900069–1900071. The server models the timer at 30 Hz,
chooses among the least-stocked eligible tools in table order, rerolls once
on a repeat, and selects a matching offer with the world RNG. It infers
spender status from TotalPurchaseCounterUSD. The client's candidate pools
and exact timer units still need confirmation. As the purchase command
contains only a tick, a different prediction could change the goods or price.

Command 204 stores the hire on the helper house under Caretaker or Miller.
The timer ages during play and offline. Automated work and the state after
expiry are unresolved, so an expired hire can still block another hire.
