# Greg's roadside shop

Evidence: static analysis of the target client and its asset tables. The server
implementation has synthetic tests, external-resource checks and an encrypted
session test covering purchases and repeat visits. Stock parity with a running
client has not been verified.

The client generates Greg's stock on visit load, using the visiting player's
avatar from message 28383. The internal replay module uses
`StockRules::from_resources()` and `generate()` to
reconstruct item IDs, quantities and prices. It reads the external `ai_roadside_shop`
table in `replay-tables.json`, resolving goods through the starter tables.
Commercial asset rows are not embedded in source or tests.

Pass the avatar's stats and the exact unlock words sent to the client, including
saved bit overrides. Generator inputs include type 4 from the separate
`fields_unlocked` crop word. Animal feed uses its animal's unlock reference,
resolved through the `animals` table's `Feed` column; checking the feed bit itself
would incorrectly remove it from the candidate list. This reference was checked
statically through the feed virtual getter and the animal-to-feed setter.

The runtime visit adapter supplies the level cap from the `exp_levels` named-row
count, matching the client's cap getter. Greg's stand counts come from the
`game_config` AIAvatar vector, with zero for an absent friend-gate stat. The
ordinary count is six in the target assets. The counts belong to Greg; the
player's own stand count does not determine his stock.

| Input | Effect |
| --- | --- |
| ExpLevel, 1900002 | Clamp to 1 through the supplied cap, then select the last qualifying tier in file order |
| Avatar unlock words | Filter eligible goods before drawing |
| LastVisitDayIndex, 1900018 | Seed the private RNG; zero is replaced by -1 |
| AIRoadsideShopBits, 1900017 | Leave purchased stands empty after consuming their random draws |
| Greg's ordinary and friend-gate stand counts | Sum to determine the number of output positions |

Each stand draws a good using `max(Probability, 1)` as its weight. Selected
entries are removed until the eligible list is exhausted, then that list is
rebuilt in its original order. MinAmount is clamped to at least one; MaxAmount
is clamped to at least that minimum. The quantity is `min + random(max-min)`;
the upper bound is exclusive and a zero range consumes no draw.

The RNG uses 32-bit wrapping left shifts by 13 and 5, with an arithmetic right
shift by 17 between them. Each draw uses signed wrapping absolute value and
signed remainder. Nonpositive bounds return zero without advancing the state.
It does not consume the shared world RNG or use player ID.

The helper returns one optional stock entry per stand. `None` means purchased;
stock entries contain item ID, amount and total price. Price is exactly
`amount * DumbValue` from the good's external item table, with no multiplier,
percentage or rounding. Missing prices and arithmetic overflow fail explicitly,
as do empty eligible lists and invalid inputs. Counts above 32 are rejected
because their purchase-mask behavior has not been established.

## Purchase replay

A persistent-account visit creates a separate Greg replay context from the
avatar actually delivered in 28383. It retains that generated stock for the
visit, so later purchases cannot change the other stands' draws. Nonpersistent
snapshot experiments remain capture-only. Nonpersistent level/XP overrides also
leave purchases capture-only when they change the delivered avatar from storage.

Command 47 contains a stand index and tick. Replay checks that the visit's day
still matches the saved day, the stand is in range and unbought, storage has room,
and the player can afford the generated price. It debits cash, credits the item
and sets the purchase bit in one candidate home. The account store commits that
home before advancing the replay context. Repeated turns and repeated purchases
cannot award an item twice; a failed command rolls back while later commands
continue.

The player can also spend diamonds during the visit. Command 39 buys missing
coins (context −8, followed by command 47 for the stand) or other goods, and
command 97 buys the current tool offer. Both follow the same rules as on the
player's own farm, with the same rollback. Command 39 is refused for contexts
−24, −38 and −45, which refer to objects on the player's own farm.

Greg replay never writes his farm objects into the player's saved home. Other
visit commands are captured with warnings and left unapplied. The player's home
replay is suspended separately and resumes on return without a new snapshot.
Storage checks use the player’s avatar rank stats and the client’s fixed barn
and silo item-type lists. A missing storage rank selects the initial capacity
of 50, irrespective of the presence of storage buildings. The purchase checks
the full requested quantity against remaining space. See
[Barn and silo capacity](farm-objects.md#barn-and-silo-capacity).

## Daily refresh policy

On a persistent-account visit, the store computes `floor(unix_utc_seconds / 86400)`.
If this differs from LastVisitDayIndex, it updates that stat and clears
AIRoadsideShopBits under the same store lock, saving both before creating 28383.
Repeated visits on the same UTC day retain the mask. Purchases do not trigger a
day change, so crossing midnight during an open visit does not silently reroll
that visit. A context whose day was changed by another visit is rejected until
reloaded.

This is the chosen local server policy. The official server's day epoch and
boundary have not been established. Static analysis found reads of the day and
a purchase-bit writer, but its bounded search did not rule out all indirect
writers or bulk resets. The day value is also read by catalogue selection, which
uses a remainder by the catalogue-layout row count; changing the day may therefore
change that selection too. No additional catalogue behavior is implemented here.
