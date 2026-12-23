# Live evidence

What the server has recorded from real clients, as of 2026-12-23. It is taken
from the account turn logs (`data/<account>/turns.jsonl`, 10,587 turns) and
the server transcripts (`dumps/server/`, 2026-11-24 to 2026-12-22). Both stay
on the server and are not part of the repository. The connections came from a
Waydroid client and from a second device on the local network.

## What this shows

- **Sent** shows that the client issues a command. It does not show that the
  server handled it correctly.
- A **clean turn** is one where replay reported no warning and the predicted
  turn checksum equalled the client's. The [checksum](technical/messages.md#endclientturn-11292)
  covers the tick, the avatar capacity values, the shared RNG and visitors. It
  does **not** cover inventory, coins or most farm objects, so a clean turn is
  not proof that a command's saved effect is correct.
- The logs span many server builds. Older warnings and mismatches may no longer
  happen, so this page does not count them against a command.

Of the 10,587 turns, 5,129 have a matching checksum, 471 differ and
4,987 have no prediction (older builds, or visits to other farms).

## Commands seen

| Command | Name | Sent | Turns | Clean turns | Last clean turn |
| ---: | --- | ---: | ---: | ---: | --- |
| 1 | Plant crop | 913 | 152 | 57 | 2026-12-22 |
| 2 | Harvest crop | 895 | 130 | 50 | 2026-12-22 |
| 3 | Move placed object | 13 | 10 | 7 | 2026-12-22 |
| 4 | Buy/place building or decoration | 39 | 28 | 5 | 2026-12-22 |
| 5 | Buy animal into habitat | 22 | 7 | 1 | 2026-12-20 |
| 6 | Tap animal enclosure | 27 | 17 | 1 | 2026-12-22 |
| 8 | Buy extra field or crop seed | 1 | 1 | 1 | 2026-12-20 |
| 9 | Feed animal | 330 | 71 | 29 | 2026-12-22 |
| 10 | Start production | 319 | 154 | 57 | 2026-12-22 |
| 11 | Upgrade a building | 51 | 30 | 4 | 2026-12-22 |
| 12 | Instant-complete production slot and collect | 41 | 22 | 7 | 2026-12-22 |
| 13 | Collect finished product | 273 | 98 | 29 | 2026-12-22 |
| 14 | Collect animal good | 328 | 71 | 30 | 2026-12-22 |
| 15 | Instant-complete animal production | 17 | 9 | 3 | 2026-12-22 |
| 16 | Construction speed-up | 6 | 6 | 1 | 2026-12-22 |
| 17 | Claim finished construction | 11 | 11 | 2 | 2026-12-22 |
| 18 | Start clearing obstacle (tree/stump/rock) | 12 | 9 | 1 | 2026-12-20 |
| 20 | Collect cleared obstacle | 12 | 11 | 1 | 2026-12-20 |
| 21 | Select animal in habitat (UI) | 363 | 156 | 54 | 2026-12-22 |
| 22 | Harvest follow-up | 895 | 132 | 50 | 2026-12-22 |
| 23 | Clear harvested field | 895 | 130 | 51 | 2026-12-22 |
| 24 | Instant-complete crop (diamond speed-up) | 50 | 23 | 5 | 2026-12-22 |
| 25 | Paint building part | 16 | 1 | 0 | — |
| 26 | Mark truck orders as seen | 86 | 84 | 35 | 2026-12-22 |
| 27 | Trash truck order | 43 | 28 | 20 | 2026-12-22 |
| 28 | Complete truck order | 69 | 69 | 25 | 2026-12-22 |
| 29 | Skip order trash wait (diamonds) | 6 | 5 | 0 | — |
| 30 | Expand roadside shop (new stand) | 4 | 4 | 0 | — |
| 31 | Collect roadside sale | 4 | 2 | 1 | 2026-12-22 |
| 32 | Put item in roadside stand | 9 | 9 | 0 | — |
| 33 | Level-up unlock acknowledgement | 8 | 8 | 0 | — |
| 34 | Complete tutorial row | 83 | 35 | 1 | 2026-12-20 |
| 35 | Start tutorial row | 72 | 39 | 1 | 2026-12-20 |
| 36 | Advertise stand in newspaper | 1 | 1 | 0 | — |
| 37 | Discard roadside stand contents | 1 | 1 | 0 | — |
| 39 | Buy goods with diamonds | 66 | 34 | 10 | 2026-12-22 |
| 40 | Complete visitor (people) deal | 3 | 3 | 0 | — |
| 41 | Collect pending truck reward | 67 | 67 | 25 | 2026-12-22 |
| 42 | Tap ambient animal | 9 | 5 | 2 | 2026-12-22 |
| 43 | Decline visitor deal | 9 | 7 | 0 | — |
| 44 | Open mystery box | 4 | 4 | 0 | — |
| 45 | Discard mystery box | 1 | 1 | 0 | — |
| 46 | Check mystery box lock | 5 | 5 | 0 | — |
| 47 | Buy from AI roadside shop | 16 | 8 | 0 | — |
| 48 | Take mystery box reward | 4 | 4 | 0 | — |
| 49 | Set app-rating prompt state | 1 | 1 | 0 | — |
| 50 | Spawn ambient animal (butterfly/bird) | 56 | 35 | 4 | 2026-12-22 |
| 51 | Claim achievement reward | 10 | 10 | 3 | 2026-12-22 |
| 68 | Hire Tom | 1 | 1 | 0 | — |
| 70 | Select Tom offer | 2 | 2 | 1 | 2026-12-22 |
| 71 | Send Tom to search | 2 | 2 | 1 | 2026-12-22 |
| 73 | Claim Tom goods | 2 | 2 | 0 | — |
| 75 | Tom's goods collected | 2 | 2 | 0 | — |
| 88 | Tap pet | 8 | 4 | 0 | — |
| 92 | Ignore Facebook requirement | 1 | 1 | 0 | — |
| 93 | Store decoration | 4 | 2 | 0 | — |
| 97 | Buy tool offer | 1 | 1 | 0 | — |
| 131 | Toggle settings/notification bit | 3 | 3 | 0 | — |
| 180 | Unnamed | 1 | 1 | 0 | — |
| 259 | Ask for help in order board | 3 | 3 | 0 | — |

## Not yet seen

No log contains these, so their replay rests on static analysis and local tests:

| Area | Commands |
| --- | --- |
| Trees and bushes | 59–63, 65, 66 |
| Mining | 64 |
| Wheel of fortune | 79–83 |
| Boats | 55–58 |
| Decorations and land | 90 |
| Tom | 69, 72, 74, 132 |
| Neighborhood membership | 134, 135, 138 |

## Messages

| Exchange | What was recorded |
| --- | --- |
| 12215 → 26837 (Greg buys from the player's stand) | One request on 2026-12-22, answered with 26837; the client kept sending turns. What it drew is not recorded. |
| 11489 → 21608 (farm naming) | Three requests, each answered. |
| 14690 → 21895 (neighborhood recommendations) | Answered on 2026-12-22. |
| 12392, 12793 (neighborhood search and creation) | Sent on 2026-12-19, before the server implemented them. No capture since. |
| 28430 (server command) | Sent four times on 2026-12-18. |

The client also sends these messages, which the server does not handle: 10219,
10987, 11923, 12867, 14497, 16858, 17263, 17887 and 19080.
