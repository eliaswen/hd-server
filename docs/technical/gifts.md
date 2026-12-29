# Gift catalogue

From level 15 the farm has a gift mailbox. Its catalogue sells gifts for gift
cards (stat 1900076). Everything here was read from client 1.43.150 and checked
by running the same commands in the client code and in the server.

## Mailbox

The mailbox is object 9100000. The client creates a missing one on its first
tick and seeds its private random numbers with the state of the world stream.
The server does the same and saves it:

```json
{"ID": 9100000, "X": 21, "Y": 32, "RandomSeed": -1974445373,
 "slot4": {"GiftState": 1, "GiftIndex": 6,
           "GiftTimer": {"TicksLeft": 347246, "StartSeconds": 28800}}}
```

## Offers

`catalogue_gifts.csv` has three slots that always sell the same gift, and
`slot4`, which changes. `GiftIndex` is the row on offer.

| `GiftState` | Meaning | When the timer ends |
|---|---|---|
| 0 | On offer for `IntervalHours` | Wait `CooldownExpiredHours` |
| 1 | Waiting | Offer another gift |

Buying the gift starts a wait of `CooldownPurchasedHours`. Command 107 ends a
wait for `SpeedUpDiamondPrice` diamonds.

The next gift is one of the others whose `UnlockLevel` and `RepUnlockLevel` the
player meets, listed from the last row to the first. This is one draw from the
**world** stream. The timer counts on odd ticks. The client makes the change
itself after a login, so the server never delivers a timer below 1.

## Buying and opening

104 names the gift, the slot and a cap. The client refuses it when the slot sells
another gift (6), the slot is waiting (7), a parcel has not been opened (4) or
there are too few cards (5).

The reward is decided at once, with the mailbox's **private** stream:

1. Add up `Probabilities` of the rewards the player has unlocked. Only the level
   counts; the reputation an item needs is ignored.
2. Draw a number below the sum, and take away the weights in order until it is
   negative.
3. If the cap is above 0, roll again without the rewards whose `DiamondCap` is
   at most the cap. The second roll counts.

The parcel is object 92xxxxx with `GoodGlobalId` and `GoodAmount`. 105 credits
them and removes it.

The client also rolls once when it loads a saved parcel, and then takes the saved
reward. This moves the private stream if the mailbox comes before the parcel in
the farm document.

## Not covered

- What the client does when storage is full.
- A mailbox that appears through a level-up during play: the seed is taken then,
  but the exact moment was not checked. The saved seed applies from the next
  login.
