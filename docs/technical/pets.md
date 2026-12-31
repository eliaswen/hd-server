# Pets

Pets (class 78, `pets.csv`) live in pet habitats (class 79, `pet_habitats.csv`).
The client never reports what its pets do, and their walks and naps draw from the
shared world RNG. The server therefore runs the same simulation, in
`src/replay/world_rng/pets/`. Purchases, commands and names are in
`src/replay/pets.rs`.

The rules were read from the client and compared with its own code run offline;
see [Verification](#verification). Nothing here has been tried on a live client.

## Saved state

| Pet key | Meaning | When absent |
|---|---|---|
| `X`, `Y` | Tile | |
| `State` | See [States](#states) | 0 |
| `SubState` | Goal of the current walk | 0 |
| `Habitat` | Index into the farm's class-79 objects | **0, the first habitat** |
| `T` | Fed timer: `TicksLeft` in 66 ms units, `StartSeconds` | Hungry |
| `Name` | Name | No name |
| `Mirrored` | Facing | false |

A pet without a habitat must be saved with `Habitat` -1. Habitats save `Bowls`,
one boolean per place, true when full. The exact position, the path, the state
timer and the claimed bowls and beds are not saved; a reload loses them in the
client too.

While the player is away only `T` runs down, and not for a sleeping pet.

## Buying

Both use command 4. The number is the client's error code.

| Habitat | Pet |
|---|---|
| Level (10) | `UnlockLevel` (10) |
| `MaxHabitatsColumnName` limit (12) | A habitat of its type exists and has room (12) |
| Aligned to a tile (13) | `MaxCountColumnName` limit, **for each breed** (12) |
| Tile free (14) | Tile free (14) |
| `Price` in coins (17) | Every voucher line (15) |

Neither gives XP. A pet costs only vouchers. It starts hungry and walks to the
first habitat of its type.

## States

| State | Meaning | Goal | Meaning |
|---|---|---|---|
| 0, 2 | Idle; 2 when hungry | 0 | None |
| 1, 3 | Walk; 3 when hungry | 1 | Running to a bowl |
| 4 | Run | 2 | Running off after eating |
| 5 | Sleep | 3 | Running to a bed |
| 6 | Eat | 4 | Called by the whistle |

A fed pet alternates between idling and walking near its habitat. A hungry one
looks for a full bowl every 66 ms, eats, runs off, then goes to bed. It sleeps
until the player wakes it. Its fed timer is frozen meanwhile.

- Only as many bowls count as the habitat has residents. Residents are assigned
  to the habitats in list order, on load and when a pet is bought.
- A hungry pet claims a bowl in every habitat that offers one, one after the
  other, and keeps the last. Each claim costs a full set of draws.
- A pet that starts eating turns to the side of the bowls.

## Commands

| Command | Effect | Errors |
|---|---|---|
| 86, fill a bowl | Takes `FeedAmount` of `Feed`, fills the first empty bowl, raises `PetFeedCount` | 2 no habitat, 3 no empty bowl |
| 87, wake a pet | The pet runs off and pays its reward | 2 no pet, 3 awake |
| 88, tap a pet | The pet runs off. Also works on visits | 2 no pet, 3 asleep, 4 eating, 5 has a goal |
| 89, whistle | Calls every pet of the habitat's type, last to first. Sleeping ones pay their reward | 2 no habitat, 3 no residents |

The reward is the pet's `Exp`, with the XP booster, and a
[bonus drop](farm-objects.md#bonus-drops) check that raises `CounterAnimalCollect`
by `SpecialDropCounterIncrease`.

Habitats can be moved (command 3) and flipped (53). Pets cannot: errors 7 and 3.

## Paths and the walk grid

Where a pet can go depends on the footprints of all objects, the bought land and
the terrain. When the grid changes, every running pet with a goal picks a new
target, which costs four draws. A pet without a goal keeps its target.

On its first tick the client adds every fixed object the save lacks, and each one
changes the grid. The dock (56) and class 40 come before the animal spawner's first
draw, the others after it (`0x5291d0`). The town request board (157) is only added
when the farm has the repaired railcar 13000001, which sets `IsTrainRepaired` as it
loads (`0x39d226`, `0x320290`).

| Event | Grid changes |
|---|---|
| Plant a crop (1), clear a harvested field (23) | 2 |
| Buy or place an object (4), except a pet | 1 |
| Move an object (3), claim a building (17), collect an obstacle (20), remove a dead tree (61), buy land (90), store a decoration (93) | 1 |
| Flip an object whose width and height differ (53) | 1 |
| Truck parks, mystery box appears | 1 |
| Tick 0, for each fixed object the save lacks | 1 |

Flipping a habitat also sends the pets that hold a bowl or bed there on a new path.
This happens before the grid changes, from the last slot to the first, bowl before
bed. For the 2x3 horse and donkey houses those pets draw twice.

## Names

The client sends 19797 with the name and the pet's instance ID. The server answers
with [command 245](server-commands.md):

| Field | Encoding |
|---|---|
| 245 | VInt |
| Pet instance ID | BE32 |
| Name | String, never empty |
| Success | bool; false shows "naming failed" |
| Server command ID | VInt, not -1 |
| Tick | VInt 0 |

Names follow the farm-name rules: trimmed, 1 to 25 characters, no control
characters. The client echoes a successful command in its next turn, and the server
saves the name then. It accepts only a name it issued in the same session.

## Verification

Compared with the client's own code, run offline:

- 5 walk grids, 150 choices of a target and 40 walks, tick by tick.
- 13 run logs with every tick, command and save. One of them buys a pet on tick 1
  and is compared only up to the purchase, because of the boat limit below.
- 12 sessions, with the RNG word, pets and habitats after every turn.

The kit is not part of the repository. With its path in `PET_REPLAY_FIXTURES`, run
`cargo test --lib verify_pet_ -- --ignored`. For the sessions, set
`COMMAND_RNG_FIXTURES` to its `sessions` directory and run
`verify_recorded_command_sessions`.

## Limits

- Checked live on 2026-12-28: buying, feeding, sleeping, waking, the whistle, names and
  reconnecting. Tapping an awake pet was not.
- Only read from the client, never run: the hunger rules on visits, a pet reaching a
  bowl that is gone, and grid changes caused by the truck or a mystery box while
  pets run.
- When a new boat order is generated on the same tick on which a pet draws, the
  server makes the boat's draws after the tick and the client makes them before the
  pets. The checksum still matches, but the pet's walk can then differ.
- The diamond button for missing vouchers uses an unknown command.
