# Visitors

How the Hay Day 1.43.150 (build 1598) client creates and settles visitor ("people") deals, and how the server replays them. Findings come from static analysis of the Android client's native library (x86) and from comparing the server's replayed balances with what the client displayed. Statements are marked **verified** (read directly from the executors), **hypothesis** or **unknown**.

## Summary

The client invents every visitor offer itself, using the random number generator it shares with the animals and other farm animation. The server never receives the offer, only the command that completes it. Because the server [predicts that generator](messages.md#command-driven-animation), it can compute the same visitors and offers, and the turn checksum confirms them.

## Game data

One spawner row controls the system (values in the shipped tables):

| Column | Value | Meaning |
| --- | --- | --- |
| UnlockLevel | 6 | Minimum level for generated visitors |
| MinSpawnTime / MaxSpawnTime | 120 / 900 | Seconds between spawns |
| MinOrderSize / MaxOrderSize | 35 / 65 | Share of stock requested, in percent |
| CanCompleteOrderChance | 80 | Chance that the offer is for something the player has |
| MaxPeople | 2 | Visitors on the farm at once |
| MinTutorialPeopleToSpawnBeforeUnlock | 2 | Tutorial visitors needed before generated ones |
| GoodNumber | 2 | Number of most-stocked items considered |
| GoldMultiplier | 140 | Price percentage applied to generated offers |
| ExpMultiplier / ConstantExp | 0 / 5 | Experience paid per deal |
| ForcedUnlockLevel | 9 | Level from which spawning needs no tutorial visitors |

Tutorial visitors come from a separate three-row table: A (wheat, amount 0), B (1 bread, Joan) and C (bread, Greg).

## Tutorial offers versus generated offers

The two paths price an offer differently. This is the rule the server must follow:

| Path | Price | Verified |
| --- | --- | --- |
| Tutorial (command 35 starts a tutorial row that names a visitor) | `OrderPrice × max(count, 1)`, **no multiplier** | Yes: the build routine stores the item's `OrderPrice` in the visitor's price field |
| Generated (spawn timer, offline catch-up) | `OrderPrice × count × GoldMultiplier / 100` | Yes: the generator applies the multiplier |

For the tutorial bread visitor this is 11 coins, not the 15 a multiplied price would give. Earlier server versions applied the multiplier to tutorial offers as well, which left every new account 4 coins above the client after the second tutorial visitor (server 492, client 488). That is how the rule was found: the discrepancy equalled the difference between the two formulas (11 × 140 / 100 = 15, truncated), and the executor analysis showed the tutorial path never multiplies.

## Spawning (client)

- A timer counts every tick (30 per second) up to a random threshold between MinSpawnTime and MaxSpawnTime. After loading, the first threshold is always 15,689 ticks. Each time it is reached, the client draws the next one.
- A spawn needs fewer than MaxPeople visitors that are arriving or waiting, level ≥ UnlockLevel, and either level ≥ ForcedUnlockLevel or at least two tutorial visitors in the current session.
- The offer comes first. The person is then drawn among those not already on the farm, even if there is no offer.
- The client has a routine for catching up offline time, but no recorded session loaded with a visitor.

## Movement (client)

- Visitors follow a fixed path to the farmhouse, 16 to 18 units per tick (WalkSpeed; a tile is 512 units).
- There they repeatedly pick a random spot nearby (two draws per try, away from the other visitors), walk to it and stay for `IdleTime × (1 to 3)` ticks (one draw).
- A served visitor stays for 85 more ticks; a declined one leaves at once. Both follow a fixed path to the road and disappear there.

## Offer generation (client)

1. Choose a pool: silo goods or barn goods, whichever the other visitors request less; a random pick breaks ties.
2. Collect the items of that pool whose unlock level the player has reached and that are not already requested, and keep the GoodNumber items with the largest stock.
3. Roll 0–99. If a candidate exists and the roll is below CanCompleteOrderChance, pick one of the top-stock items at random, request `max(1, pct × stock / 100)` with pct between MinOrderSize and MaxOrderSize.
4. Otherwise request an item the player has none of (never a bonus item such as dynamite), with a count derived from the level's guest order value divided by the item's order value.
5. Price is `OrderPrice × count × GoldMultiplier / 100`.

## Completion and decline

- **Command 40** (visitor instance ID, tick) removes the requested items, pays the stored price in coins, awards experience (ConstantExp, 5) and increments the completed-visitors counter.
- **Command 43** declines the visitor with no currency change.
- Both only work on a visitor that has reached the farmhouse.
- Visitors are not stored in the farm JSON.

## Server behavior

The optional `updates.disable_visitors` setting raises both generated visitor unlock levels to 9999 in the client content update and suppresses generated spawn and offline catch-up in replay. Tutorial visitors remain available. See [content updates](content-update.md).

Implemented in [world_rng/visitors.rs](../../src/replay/world_rng/visitors.rs) and [visitors.rs](../../src/replay/visitors.rs):

- Spawning, offers, movement, serving and declining are simulated tick by tick with the other animation.
- Command 35 creates the tutorial visitor of its row, replacing a previous one that is a different person.
- Command 40 settles the predicted offer. If that visitor was not predicted or the stock cannot cover the offer, the server takes half of the largest stock at the generated price instead. If there is no stock, nothing is invented. Both cases are recorded as a replay warning.

Offers for silo goods, barn goods and missing goods were compared with the client's own code, and several with live checksums, which cover the item, count and price.

## Open questions

- The offline catch-up after loading.
- Offers from the visitor event (event kind 15).
- The tutorial path matches recorded sessions with the wheat visitor (order A). The bread visitors are read from the code only.
