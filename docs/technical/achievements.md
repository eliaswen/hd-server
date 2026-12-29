# Achievement state, score and house rank

Achievement tiers use the first sparse avatar stat map in OwnHomeData (26017),
alongside XP and currency. IDs are `5900000 + k`, where k counts only named
`achievements.csv` rows (144 tiers); blank continuation rows consume no ID.
Values are 0/absent for incomplete, 1 for completed and claimable, and 2 for
claimed. The client counts cells above zero for its completed total.

The server evaluates known progress sources when delivering a home and after
successful replayed commands. Reaching `ActionCount` sets an incomplete cell to
1 without changing completed or claimed cells. Each tier is evaluated separately.
Command 51 requires state 1, grants the row's XP and diamonds, and sets state 2.
Failed commands roll back their effects; repeated claims cannot pay twice,
including after a saved-home reload. Old `replay_state.Achievements` claim flags
are projected into state-2 cells without paying again.

The action-to-counter mapping is in `src/replay/achievements.rs`; counter IDs are
money-table IDs in the same map. Existing replay actions maintain visitor,
roadside sale/ad, fruit and pet-feeding counters. Truck completion increments
CarOrderCompleteCount (1900022), decoration purchases add their coin cost to
MoneySpentOnDecorations (1900023), with a diamond price counted as
`diamonds × DiamondsToCoinsRate / 100` coins at the player's level, and class-6 construction claims increment
BuildingsConstructedCount (1900029). The client also raises that counter to the
number of class-6 objects when it loads a farm (0x12d4ac), so buildings that were
never claimed count too, and the server does the same. Class-134 construction claims increment
ServiceBuildingCount (1900110). Other mapped counters can complete objectives
when present, but their gameplay systems may still be unimplemented.
BigGameFisher divides its counter by 1000. BuyPet and Bees count class-78 and
class-149 farm objects; Expansion and ExpandTrain count the set unlock bits of
types 80 and 133, which command 90 sets.

CollectAnimalProduct counts collections per product (`ActionData`) in the farm
JSON list `CreatedAnimalProducts`, which has one number per `animal_goods.csv`
row. A recorded client could claim the first egg tier after exactly 12
collections. Ores and smelter bars are counted in the same way in `MineProducts`
and `SmelterProducts` when a finished one is collected. CollectMineGood reads one
ore; CollectFromSmelter adds up all bars.

| Action | Progress |
|---|---|
| SpinTheWheel | `ConsecutiveSpinDays` of the wheel of fortune object |
| BoatScore | BoatScore (1900073) plus BoatHelpScore (1900074) |
| SanctuaryAnimals, SanctuaryAnimalsCalfs | Adult or calf class-187 farm objects |

Nothing raises these three yet, because their features are not simulated.
Mining produces ore rewards through the [ore mine](farm-objects.md#ore-mine)
queue and increments MineProducts when the player collects each ore.

## Timed objectives

TurboHarvest, TurboCollectAnimalGoods and TurboCarOrders need a number of events
within `MinutesLimit`. A harvested field (command 2), a collected animal product
(14) and a dispatched truck order (28) each count once, whatever the amount.
Command 156 also counts as an animal product in the client, but the server does
not support it.

The farm JSON keeps one list per kind in `TimeLists`, as
`{"Action": kind, "List": [ages]}` with kinds 5, 6 and 7 in the order above. Ages
are in 66 ms updates, oldest first, and grow on odd client ticks after that tick's
commands. A tier is complete when enough ages are below
`MinutesLimit * 60 * 1000 / 66`. That empties the list, so the next tier of the
kind starts over. A list holds as many events as its highest tier needs and drops
those older than its longest limit. Time away counts.

In a recorded session the server completed the first harvest tier shortly before
the client claimed it. The other tiers have not been seen live.

## Claims the server did not expect

The client offers a claim only after completion. For the timed objectives and the
features above, whose counts can be too low, the server accepts one claim of an
incomplete tier and notes it. Refusing it would lose the XP and could leave the
server a level behind the client. Other claims require state 1. Decoration/custom reward storage is unresolved; claims retain
the known rewards and emit a replay warning when such a reward is present.

The score display combines FBScore (1900004) with the client's 64-bit FarmScore
lifetime-XP accumulator. The FarmScore JSON parent is unconfirmed. The server
uses FBScore as its persistent score channel, increasing it by every replayed
base XP grant while preserving any existing score. XP rollover does not reset
it. This uses the existing nonnegative int32 stat range; it does not implement a
64-bit FarmScore JSON field. Old saves' historical earned XP is not reconstructed.

The client derives house rank from the count of claimed cells (values above 1),
using houses.csv thresholds 0, 1, 4, 7, 10, 12, 14, 16, 18 and 20 for ranks 1–10.
It preserves a higher saved Rank on house object 1000000. The server sends the
cells and preserves farm JSON, including Rank and customization data. No guessed
CustomizationManager layout or skin selection fields are generated.

Local tests cover state gating, duplicate claims across reload, completion,
legacy claims, score rollover and fixture-equivalent map encoding. Visual house
selection is derived by the client; the server does not simulate its renderer.
