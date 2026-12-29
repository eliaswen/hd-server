# Farm layouts

From level 23 (`EditMode`) a player can keep five arrangements of the farm and
switch between them. Everything here was read from client 1.43.150 and checked
by running the same commands in the client code and in the server.

## Slots

| Data | Meaning |
|---|---|
| `LayoutSlotUnlockLevels` | Level each slot needs |
| `LayoutSlotDiamondPrices` | 0, 0, 20, 40, 80: the first two are free |
| Stat 1900154 | Slots bought |
| Stat 1900155 | Active slot |

One slot is active. It always describes the farm as it stands: command 186
stores the farm in it, and the client sends 186 before it opens the editor.

The farm document holds the slots:

```json
"Layouts": [{"Objects": [{"D": 300042, "X": 22, "Y": 30, "M": 1}]}]
```

`D` is the data ID, `M` marks a mirrored object and `T` is what a construction
site will become. Coordinates of 0 are left out. Entries name kinds of objects,
not instances.

## Editing

187 opens a slot. Buildings, fields, trees, habitats and decorations get a
second position that only the editor uses; the farm itself does not change.
Decorations on land the player does not own cannot be moved.

1. Each entry of the slot takes the first object with its data ID. An entry for
   a field or fruit tree without one takes any of the same size, as the crop may
   have changed.
2. Every stored decoration becomes an object that can be placed. Each uses up
   an instance number, even if it stays in storage. The server must count them,
   or later instance numbers differ from the client's.
3. Objects without an entry are picked up.

190 picks up an object and 192 places one. If an object does not fit, the client
shows it in red and it stays picked up.

189 saves. The active layout must have a place for everything that cannot be
stored. If two objects overlap, the client picks one up and stays in the editor
without reporting an error. 188 closes without saving.

If the session ends first, `RecoveredLayout` in the farm document keeps the
unfinished work. At the next login 196 resumes or discards it.

## Activating

193 moves the farm to a slot. So do 189 and 191 when they change the active one.
The matching above runs again, and stored decorations use up instance numbers
again. Decorations taken from storage become part of the farm, and those the
layout leaves out go to storage.

## What happens to the farm meanwhile

- Wild animals stand still and no new ones appear.
- The mystery box is taken away. It returns at a new random place when the
  editor closes or a layout is activated. A box that becomes due while editing
  appears afterwards.
- Pets, farm animals, Tom, Ernest, the wheel of fortune and all timers go on.
- Every change to the edited layout rebuilds the grid that pets walk on.

The world random numbers depend on all of this, so a mistake here shows up as a
desync.

## Names

The client sends all names with 10987 and asks for them with 11923; the server
answers with 23631. They are server metadata (`LayoutNames`), not part of the
farm document.

## Not covered

- Town layouts (stats 1900156 and 1900157).
- The red copies of objects that do not fit. They are not saved either.
- Read from the code but not run: matching construction sites and fields whose
  crop changed, and saving a layout with overlapping objects.
