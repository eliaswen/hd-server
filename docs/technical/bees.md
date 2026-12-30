# Bees, nectar bushes and honey

Hay Day 1.43.150, build 1598. These are static client findings, checked against
shipped data and the example AI farm. The server does not yet replay the bee
cycle or commands 154–157. No live reload test has verified these rules.

**Nectar delivery, honeycomb collection and honey production are separate.** A
returning bee adds one nectar to its hive and one point to its tree's mastery.
At 100 nectar the hive is ready, but nothing enters the barn until the player
collects. The Honey Extractor then uses honeycomb as an ingredient.

## Commands

Fields follow the command type in [EndClientTurn](end-client-turn-commands.md).
All integers here are signed VInts. Instance IDs select individual objects in
the current world; they are not the data IDs or saved indexes listed below.

| ID | Fields in wire order | Client effect |
| --- | --- | --- |
| 154 | bee data ID, x, y, hive instance ID, mirrored (bool), tick | Buy a bee and assign it to the specified hive. |
| 155 | tree instance ID, tick | Spend diamonds to reach the next mastery threshold. |
| 156 | hive instance ID, tick | Collect one honeycomb from that hive. |
| 157 | hive instance ID, tick | Pay to fill this hive with nectar. Collection still requires 156. |

### Placement and purchase

The BeeHiveTree costs 4,000 coins and starts with one hive. A Dandelion
(nectar bush) costs 120 coins. The generic placement handler selects command 4
for both. `MaxBeeHabitats` limits matching trees owned at the current level;
it is not an allowance added each level. Unlock checks are separate.

Purchase and reload have different creation rules. On purchase the tree
constructor (`0x9b3da`) creates one hive. Registration (`0x1ebfc8`) assigns
the tree an instance ID first, then registers its children in reverse order.
On reload it creates **no** children. The loader registers saved objects in
`Objects` order and links hives to trees, then bees to hives, in a second
pass (`0x68bb86`). Creating a default hive on load would duplicate it.

Bees unlock at level 39. Command 154 (`0x6233dc`) looks up the hive (class
147) and bee definition (149). It checks compatibility, availability, space
and funds before creating and linking the bee. Each hive holds three bees.
The client does not choose the first free hive. The two middle integers
appear to be coordinates: the client subtracts the hive position from them.
The price helper (`0x593896`) charges `1500 + 500 * floor(owned bees / 3)`
coins, counting matching bees before purchase across hives, not just the
selected hive.

## Flight and nectar

The bee update (`0xffe82`) runs between commands. The client accounts for
nectar already on its way: a bee may start only if **stored nectar + active
bees + 1 ≤ 100** in its hive. A bee counts once if its timer is active or it
is carrying nectar. At 99 nectar with one bee out, no other bee should leave.

| `AIState` | What happens |
| --- | --- |
| 1 | Idle. Check capacity, select an available bush and reserve a flower. |
| 2, 3, 4 | Take off, fly to the target and land. Retarget if it moved. |
| 5 | Wait until the remaining timer is at most `TravelTime`. Finish gathering, clear the bush link and mark the bee as carrying nectar. |
| 6, 7, 8 | Take off, fly home and land. Deposit one nectar. |

### Tick order and movement

The fast pass runs at 30 Hz and visits bees in forward vector order. On odd
**pre-increment** ticks a second pass runs after it (`0x4d8294`, `0x4d82a9`).
It updates trees, hives, bushes and then bee timers in that order. A delivery
that crosses a mastery threshold can expand the tree on the same odd tick.
An even-tick delivery waits for the next eligible odd tick.

Takeoff uses 700 ms and landing 1,000 ms. Test the countdown against zero
before subtracting 33 ms, including on the transition tick. The resource
timer starts at selection, not on landing: `floor(60000 / 66) = 909` timer
ticks. It decrements after bee state logic on odd ticks. The bee records
elapsed outbound timer ticks as `TravelTime` on arrival. In state 5, only a
bee with a linked bush consumes nectar and sets `CarryingResources`.

Movement states 3, 7 and 9 use the target minus current position. For normal
farm distances let `d = 10 * isqrt(dx² + dy²)`. Arrive if `d <= 140`;
otherwise add `trunc(140 * dx / d)` and `trunc(140 * dy / d)` to the two
axes, rounding toward zero. The client squares in wrapping 32-bit arithmetic;
this formula is not a general replacement for its overflow behavior.

### Shared random draws

1. Filter to matching bushes with `MineCount > reservations` and positive
   nectar. No candidates means no draw. Otherwise draw uniformly, even for
   one candidate. Keys sort as decimal strings of runtime instance IDs,
   not data IDs, distance, remaining nectar or current vector positions.
2. Draw a visual flower index from 0 through 7. The target is the bush's
   global position plus that flower's offset minus the hive's global position.
3. Reserve a slot as described below. Only the fallback consumes another draw.

On arrival the target may match any flower on that bush. If none matches,
selection runs again without first releasing the old reservation. Reload
also rebuilds reservations and can consume fallback draws. Replaying only
the two visible choices loses synchronization with the shared world RNG.

## Bush depletion and revival

A Dandelion starts with 250 nectar and eight unused flower flags. These are
different counters. The bee reserves the first unused flower with no other
owner. If none is free, the client draws another random flower index and
increments the reservation count without recording an owner. The visual
flower (`FlashFruitIndex`) need not be the reserved slot.

Gathering (`0x3ee354`) marks a valid reserved flower used and releases its
owner. It subtracts one reservation and one nectar even when the bee had no
recorded slot. The bee earns no XP here. Used flags stay set until refill,
so after all eight are used, every further reservation consumes a fallback
RNG draw. A bush with `MineCount = 0` is dead. There is no timed regrowth:
speed-up (59) has no running growth timer, and manual picking (62) accepts
only fruit trees.

| Action | State change on the owner's farm |
| --- | --- |
| Request help (65) | `RState` 0 → 1. The request validator itself does not check exhaustion. |
| Visitor helps (63) | Requires an exhausted bush not being removed. The visitor sees a refill and earns 8 base XP. The owner receives the helper ID and `RState = 2` **without** a refill. |
| Accept help (66) | `RState` 2 → 3. Restore 250 nectar, reset all eight flags and clear reservations. The bush cannot be revived again. |
| Start removal (60) | On an exhausted bush, spend one Axe and set `DestructionStarted`. |
| Finish removal (61) | Award 5 base XP, roll the forest bonus drop and remove the bush. Do not spend a second Axe. |

## Mastery

Delivery (`0x104044` → `0x95be0`) increments the hive's `GatheredResource`
and the tree's cumulative `Gather`. Crossing a threshold sets
`MasteryUpgraded`. Collection does not reset or advance mastery.

| Cumulative nectar | Hives supported | Full diamond price for this advancement |
| ---: | ---: | ---: |
| 0 | 1 | — |
| 4,000 | 2 | 199 |
| 44,000 | 3 | 699 |
| 444,000 | 4 | 1,499 |

Command 155 (`0x394636`) rejects a missing tree, maximum mastery or
insufficient diamonds. For a valid tier, `0x398830` charges
`max(1, floor(full price × (next − Gather) / (next − previous)))`.
The first previous threshold is zero. Set `Gather` to the next threshold;
do not credit the difference to the hive.

Neither delivery nor payment creates a hive immediately. Both set
`MasteryUpgraded` on crossing a threshold. The next tree update (`0xaee54`)
in game mode 1, 4 or 6 compares the actual hive count with the unlocked count.
It creates each missing hive, links it to the tree, then registers it at the
end of the hive list and clears the flag. No bees are added. Command 124
with class 147 supplies the hive's precise position (`AccurateX`, `AccurateY`)
from the tree artwork. It moves an existing hive; it does not create one.
Linking a hive marks its visual component dirty (`0x210056`). Emission of
124 depends on artwork, validation and queue state; do not assume every
reload sends it.

### Filling a hive is not buying a mastery tier

Command 157 (`0x1a404c`) rejects a missing hive, wrong mode, hive state 3
(full) or 4, or insufficient diamonds. It computes the charge before adding
`100 − stored` through the same delivery helper as a bee. This credits tree
mastery and leaves in-flight bees alone. It does **not** grant honeycomb.
The ordinary price (`0x134c16` → `0x3090ee`) is the output's instant price
(3 diamonds) prorated by the missing fraction, rounded **up** with a minimum
of one. The shared helper can waive the charge (`0xc3ac6`). This differs
from command 155, which rounds down and advances tree mastery only.

## Collection and processing

Command 156 (`0x350eb0`) requires a valid hive, ready state 3 (at least 100
nectar) and inventory acceptance for one item. On success `0xbd540` grants
one honeycomb (`15000000`), awards 8 base XP, subtracts 100 nectar, and
increments the `Honeycombs` achievement stat (`1900146`) by one. Preserve
any excess nectar. XP modifiers and event side effects are not fully traced.

The Honey Extractor is a separate processing building. `processing_buildings.csv`
lists level 39, 35,000 coins, 1,440 minutes to build and two initial slots.
The server counts both honeycomb and extractor goods against barn capacity.
These are the base recipes from `honey_extractor_goods.csv`, not live tests.

| Product | Data ID | Level | Honeycombs | Minutes | Base XP |
| --- | ---: | ---: | ---: | ---: | ---: |
| Honey | 15200000 | 39 | 2 | 20 | 19 |
| Beeswax | 15200001 | 48 | 3 | 45 | 28 |

## Saved objects

Store each object separately in the farm's flat `Objects` array. The link
writer (`0x4b9184`) uses **zero-based indexes within the referenced class**.
Missing integer keys read as zero; a null link is `-1`. Omitting a bee's
`GathererMineIndex` therefore selects bush zero rather than no bush. Preserve
per-class order or remap links after removal or reordering.

| Object | Data ID | Fields in addition to the base object |
| --- | ---: | --- |
| Tree | 14600000 | Building fields, `Gather`, `MasteryUpgraded` |
| Hive | 14700000 | `GathererHabitatIndex`, `GatheredResource`, `AccurateX`, `AccurateY` |
| Nectar bush | 14800000 | Fruit-tree fields including `Fruits`, `Phase`, `DestructionStarted`, plus `MineCount` |
| Bee | 14900000 | `GathererNestIndex`, `GathererMineIndex`, `FlashFruitIndex`, `AIState`, `CarryingResources`, `Timer`, `TravelTime`, `TargetX`, `TargetY`, `AccurateX`, `AccurateY` |

Active timers use `StartSeconds` and `TicksLeft`. The shipped `ai.json`
contains a tree at `Gather = 444000` with four hives, three holding 100
nectar each. Its bushes have eight `Fruits` entries and independent
`MineCount` values. Do not count those eight flags as remaining nectar.
Only a legacy array of exactly 250 entries overrides `MineCount` with the
number of true entries (`0x3ca93a`). The configured initial count is 250;
a missing saved count loads as zero.

## Time skips and reconnects

**Loading a farm is not evidence of a time skip.** The traced home loader
(`0x195708`) restores objects and links, then normal simulation resumes. No
call to the bulk advance routine was found on that path. Command 38 and debug
paths do call it. Whether the original server ages a disconnected farm is
not observable from this client trace. Do not apply a second elapsed-time
credit just because a snapshot was loaded.

For explicit skips (`0x55ff1c`), convert elapsed seconds to
`T = floor(seconds * 1000 / 66)`. Non-bee objects age first. With the shipped
Nectar period of 909 ticks, split `T` into whole periods and a remainder.

1. For each whole period visit bees **last to first**. Only a running timer
   or a carried unit qualifies. Idle bees never start here. If no bee remains
   active after a pass, stop without processing the remainder.
2. An outbound bee with an active timer consumes its reserved nectar and
   clears the link. Each active bee deposits one unit without clamping. This
   can exceed capacity after a paid fill. Mastery changes now; new hives wait
   for an eligible normal tree update.
3. Reselect only if `stored + active <= 100`, counting this bee. On failure
   clear the timer, carrying flag and bush link, and idle at the hive. On
   success an outbound bee moves to its new target without restarting the
   timer. A carrying bee skips the visual flower draw, immediately consumes
   the new reservation and remains carrying. Including reservation fallback,
   successful selection costs 2–3 draws outbound or 1–2 while carrying.
4. Process the remainder in reverse order. Subtract it from running timers
   with a zero floor when enabled and set the bee at its target. A carrying
   bee with no running timer moves to its target only if `TravelTime` fits
   in the remainder. The remainder alone never deposits nectar.

Do not split an interval arbitrarily. Two 59-second calls each yield zero
whole periods; one 118-second call yields one period and 878 remaining ticks.

## Verification boundaries

These are static findings, not a live synchronization test. The exact
serializer class filter, unusual overflow inputs and the trigger for the
isolated carrying-flush helper `0x1708fa` remain unverified.

A reconnect test should compare the same hive's nectar, the tree's mastery,
the bush count and the barn before and after collection. A matching barn
alone cannot establish that the right hive or bush was updated.
