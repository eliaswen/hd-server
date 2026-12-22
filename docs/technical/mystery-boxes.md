# Mystery box replay

Home-farm commands 46, 44, 45 and 48 replay the client-derived lifecycle.
The implementation is based on static client analysis and local regression
checks; live client parity has not been established.

An unknown class-53 instance in command 46 represents a client spawn. The server
accepts that instance number, selects an eligible `home` row in CSV order from
`mystery_boxes`, and copies its reward, amount and diamond cost. It does not
simulate spawn timing or placement. At most one box or opening is active.

The weighted draw uses the spawner's private signed xorshift generator, seeded
at home load from avatar stat `MysteryBoxRandomSeed` (1900094). A spawn makes the
weighted draw and one range-10 draw; command 48 makes another range-10 draw.
Only the wrapping absolute state is saved to the avatar stat. The signed state
is retained across turns in the loaded replay and is intentionally reset from
the saved stat on reload. New accounts receive a nonzero seed before home
delivery. Legacy zero seeds use the RNG's zero fallback with a warning; the
client's fallback source is unverified.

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
home and friend cooldown timer keys advance with ordinary replay and offline
elapsed time; they are removed on expiry. Friend opening commands and town
crate selection are still unresolved.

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

Regression checks cover signed RNG reference vectors, client-created instance
IDs, a known seed's reward sequence, seed behavior after reload, duplicate
turns, deferred delivery, lock extremes and the free policy, insufficient
funds, discard, storage filtering and special reward retention. No proprietary
resource rows or client captures are embedded in tests.
