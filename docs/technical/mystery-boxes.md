# Mystery box replay

Home-farm and own-town commands 46, 44, 45 and 48 replay the client-derived lifecycle.
The spawn RNG schedule is based on client analysis and compared with recorded
client RNG states and turn checksums at levels 7, 8 and 10. Reward selection,
lock handling and threshold redraws on removal retain unverified client behavior.

The session-local world RNG predicts when a box appears and consumes the draws
for its placement. A class-54 spawner loads the third of its four existing
initialization draws as the home threshold; when no spawner is saved, the first
home-box draw at tick 0 sets the threshold to 1467 ticks. The threshold is the
minimum spawn time plus a draw over the configured range, using 30 ticks per
second. The counter starts at the saved numeric `Timer` or zero and stops while
a box is active. Below the spawner's unlock level (5) the counter resets at its
threshold without placement draws.

After the ambient spawner's tick, an eligible spawn tries up to 5000 pairs of
world RNG draws with bounds 73 and 59, adding 6 to each coordinate. Every tile of
the 2×2 box must allow building, belong to unlocked land, be free of other
objects, and lie outside the farmhouse exclusion area. Object footprints use
their table dimensions (swapped when mirrored), including fixed map positions,
obstacles and the fallback roadside shop. Placement uses the current level,
object layout and expansion bitset 80. The fixed client fallback after 5000
failed attempts consumes no additional draws.

Command 46 supplies the actual class-53 instance number. The server accepts
that instance number, selects an eligible `home` row in CSV order from
`mystery_boxes`, and copies its reward, amount and diamond cost. The predicted
box stays in the world simulation until command 46 supplies its instance. An
unexpected check activates the prediction and records a warning. At most one
box or opening is active.

The weighted draw uses the spawner's private signed xorshift generator, seeded
at home load from avatar stat `MysteryBoxRandomSeed` (1900094). A spawn makes the
weighted draw and one range-10 draw; command 48 makes another range-10 draw.
Only the wrapping absolute state is saved to the avatar stat. The signed state
is retained across turns in the loaded replay and is intentionally reset from
the saved stat on reload. New accounts receive a nonzero seed before home
delivery. For a zero seed the client
uses the farm clock instead, and so does the server.

Command 46 checks the lock once. With no running `OpenedBoxTimer`, or at least
17 whole hours since the last free opening, a box is free. Under one hour it is
locked. Between 1 and 16 hours the client draws from its shared world RNG.
The server advances its world RNG prediction for that draw. Command-driven
RNG parity is incomplete, so the existing free-lock policy and warning still
apply for that band. This policy can refund a client diamond charge on
reconnect and shift the cooldown.

Command 44 checks affordability, prepares the reward and removes the box from
the saved objects. It sets spawner `LastOpened=true`, clears its count-up
`Timer`, and starts a 24-hour `OpenedBoxTimer` only for a free opening. Command
48 spends the prepared diamond cost, credits the prepared reward once, and
advances the seed. Command 45 removes the checked box without rewarding it,
sets `LastOpened=false`, clears `Timer`, and leaves the cooldown alone. Both
removal commands reset the prediction counter, deactivate the box and redraw
the home threshold once from the shared world RNG between ticks, using the new
`LastOpened` value. Command 48 has no known shared RNG draw. These redraws and
placement on unlocked expansions still need live-client verification. Both
home and friend cooldown timer keys advance with ordinary replay and offline
elapsed time; they are removed on expiry. Friend opening commands remain
unresolved.

Ordinary item and voucher rewards use avatar inventory. Coin rewards use
`max(1, DiamondsToCoinsRate(level) * GoodAmount / 100)` and the server's existing
merged coin balance. `CashInGems` is treated as the coin alias; its precise
client data reference is still unresolved. A generic `Voucher` is selected
with the private RNG using voucher weights, or becomes an Axe when the voucher
feature is unavailable.

Eligibility checks box level, home mode, reward level, the table's booster and
voucher feature switches, and remaining ordinary storage space. Home rows have
no reputation requirement. Storage uses the [avatar-based barn/silo capacity model](farm-objects.md#barn-and-silo-capacity)
and asks whether any space remains, irrespective of the entire reward amount.
The client's exact per-good feature gates and special storage capacity checks
remain unverified, so eligibility is explicitly reported as partial. These
filters can change a deterministic draw's result if they differ from the client.

Booster and puzzle rewards require dedicated client storage formats that are
unknown. Their entitlements are retained in server-only
`replay_state.PendingMysteryRewards` with a warning; they are not added as
ordinary item stats. An opening interrupted by a disconnect between 44 and 48
is retained in `PendingMysteryOpenings` for recovery. Pending command execution
is session-local because instance numbers are reallocated on load; these
interrupted entries are not automatically paid after reconnect. The ordinary
46/44/48 sequence in one turn completes and clears the recovery record.

Regression checks cover all eight external world RNG fixtures, timer gating,
placement, search exhaustion, shared threshold redraws, signed RNG reference
vectors, client-created instance IDs, a known seed's reward sequence, seed
behavior after reload, duplicate
turns, deferred delivery, lock extremes and the free policy, insufficient
funds, discard, storage filtering and special reward retention. No proprietary
resource rows or client captures are embedded in tests.

Own-town crates use the same class-53 lifecycle and weighted picker, selecting
`train` rows in CSV order with `ReputationUnlockLevel` at or below the player's
reputation. The client filter at `0x234878` compares both level gates and checks
that the current mode contains the row's mode. The town uses
`MysteryCrateRandomSeed` (1900124), selected by `0x1c42ec` for modes 6–8;
`0x17ba92` advances and saves that seed. Farm rewards continue to use 1900094.
Storage eligibility uses the player's farm inventory and capacity even while
playing in town. The existing per-good feature-gate limitations still apply.

The town's class-54 spawner and `OpenedBoxTimer` live in the saved town map,
independently of the farm's spawner. The shared lock path `0x1ddaaa` reads the
current world's spawner via `0x6d394a`; `0x3f3baa` returns elapsed seconds from
its 24-hour cooldown. Town turns and offline catch-up advance that cooldown.
The server accepts the instance supplied in command 46, then supports opening,
taking or discarding it. Timing and placement of town crates and the town world
RNG are not reproduced. Every town lock check records this partial coverage;
the ambiguous 1–16-hour band uses the existing free policy and never charges
diamonds. At the confirmed extremes, only a locked crate costs diamonds.

Town preparations are saved separately as `PendingTownMysteryOpenings`,
including the prepared reward, price and signed private RNG state. A fresh town
replay can resume command 48 from that record, credit and charge once, advance
the town seed, and remove the record. It does not automatically pay interrupted
preparations on reconnect. Farm pending records retain their existing recovery
behavior. Town regression tests exercise one-turn 46/44/48, save/reload between
44 and 48, duplicate takes, insufficient funds, discard, reputation filtering,
seed isolation and cooldown expiry. The first-visitor fix also replays the
recorded town entry through the Grocery upgrade without rejection. Neither fix
has been live-tested on a real client.
