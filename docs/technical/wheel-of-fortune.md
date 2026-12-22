# Wheel of fortune

The wheel (class 74, `SpinWheelCar`) is a truck that visits the farm from level 8.
The server simulates it in `src/replay/world_rng/wheel.rs` and handles its
commands in `src/replay/extended/wheel.rs`. The rules were read from the client,
and eight scenarios run with the client's own code gave the same RNG word and
the same wheel after every turn. No recording of a live client using the wheel
exists yet.

## Visits

| State | Meaning |
|---|---|
| 1 | Parked, window open or not opened yet |
| 2 | Leaving, 270 ticks; saved as 4 |
| 3 | Arriving, 760 ticks |
| 4 | Away until the next reset |
| 5 | Unlocked during play; command 33 sends it in |
| 6 | Window closed; leaves after 300 seconds |

A reset gives one free spin and new prizes, clears bought spins, the price and
the jackpot count, and brings the truck back. It happens only in states 4 and 6;
a wheel in state 1 waits for the player. Missed days do not add up.

The reset is due at 8:00 UTC (`DailyResetHour`). After one at 17:00 UTC or later
it is due 24 hours later instead. A new wheel starts in state 4, so its first
visit follows the next reset. Its creation counts as the previous one, so a wheel
created in the evening first comes 24 hours later.

## Prizes

One slot is always the jackpot. The other eleven are drawn with the wheel's
private RNG (`RandomSeed`) from the `DefaultChronosConfig` categories in
`wheel_cars.csv`, limited to unlocked goods. Expansion keys need land that still
costs one. The prizes are then placed on the wheel with 11 draws of the shared
world RNG.

A spin makes one private draw, so every slot has the same chance. The won prize
stays on the wheel.

- Goods are added even if the barn or silo is full.
- A jackpot pays coins: 45% of the level's `DiamondsToCoinsRate`, rounded to
  hundreds, then doubled and tripled by further jackpots of the day. It also
  gives another free spin.
- Boosters are kept in `PendingWheelRewards` of the server's metadata. Their
  client storage format is unknown, so the player does not see them after a
  reload.

A won prize is saved until it is paid by command 80, or by command 81 when the
window is closed first.

`ConsecutiveSpinDays` counts the days between spins. A gap of up to two days
adds to it, a longer one starts over at 1.

## Not modeled

- Event wheels, free-spin slots and puzzle pieces.
- The short wait when the order truck blocks the road, which only delays arrival.
- An open prize the client pays by itself without command 81.
