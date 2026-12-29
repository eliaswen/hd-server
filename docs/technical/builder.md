# The builder

The builder girl walks around the renovator stand. She is client animation
state, but her walk draws from the shared world random numbers, so the server
simulates her in `src/replay/world_rng/builder.rs` to predict turn checksums.
Addresses are for the 1.43.150 x86 client.

## When she comes

A spawner exists on the player's own farm from level 31. Every 60 ticks
(ticks 59, 119, … after loading) it lets her in if all of this holds
(`0x680ff8`, `0x346858`):

- she is not already there;
- `FarmCustomization` is unlocked: level 31 and 20 claimed achievements
  (`0x579f40`). `AchievementUnlockPoints` counts claimed achievements
  (`0x4ba180`), not the achievement score;
- the weekly stock is open, from Monday 08:00 to Thursday 08:00 UTC
  (`0x3b72e6`, `0xde3de`).

## Draws

| When | Bounds |
|---|---|
| First stock without a saved seed (`0x4c5ff2`), on an odd tick | `0x7fffffff` |
| She appears | 1 |
| She picks a tile by the stand (`0x22ce9e`) | free tiles, 7, 7, 41600 |
| She reaches the first tile | 41600 |
| The stock closes while she idles | 41600 |

The tiles are the row below the stand, the column to its right and the corner.
A tile with any object on it, even a path, does not count. If none is free she
steps diagonally without the first draw. 41600 is the range of her idle time in
milliseconds; the timer runs on odd ticks.

For a farm that loads with the feature unlocked, the seed draw is part of the
startup draws that `BOARD_DRAWS` tries.

## Not covered

Visits started by the customization tutorial and the renovation after a
purchase are not simulated.
