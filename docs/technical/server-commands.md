# Server-injected commands (28430)

Message 28430 lets the server make a connected client execute one gameplay
command, exactly as if the player had performed the action. The client runs the
command locally, then reports it back in an immediate
[EndClientTurn (11292)](messages.md#endclientturn-11292), so the server's normal
replay applies it and both sides stay in sync.

Status: the path below comes from static analysis of the client and was
live-tested once with command 10 (start production). The server now sends
commands 134 and 135 for [neighborhood membership](neighborhoods.md).
Those flows have local encrypted-session coverage. For other experimental
commands, use `--reply` (see [Testing](#testing)).

## Wire format

The body is a single command, encoded exactly like one entry of an
EndClientTurn command list:

| Field | Type | Notes |
| --- | --- | --- |
| command type | VInt | 1 to 304, see [EndClientTurn commands](end-client-turn-commands.md) |
| command fields | per type | Same layout as in 11292 |
| tick | VInt | Ignored. The client overwrites it with its current tick; send 0 |

There is no count, header or wrapper. The class has encoder `0x4df4f6` and
decoder `0x11a37e`. The decoder calls the same command decoder
(`LogicCommandManager::decodeCommand`, `0x53ba38`) as 11292, so every command
type the client knows is accepted.

## What the client does

1. The game message switch handles 28430 (case at `0x5500ae`). Unlike
   14102, it is in the server-message range and is not dropped.
2. A readiness check (`0x1b5750`) requires the game mode to exist and be
   started and the level to be loaded. If the client is not ready, the
   command is parked in a pending list and executed later, when the check
   passes (`0x1874f6`).
3. The command goes through `0xd0400`, the same function the UI calls for
   every player action (333 call sites). It marks the command exactly as a
   tap would; nothing records that it came from the server.
4. `LogicCommandManager::executeCommand` (`0xe2a9e`) runs the command's
   execute method immediately, including all of its usual checks (resources,
   costs, object state, level and feature gates).
5. On success, the client stores its current tick in the command, appends it
   to its outgoing list, and sends an EndClientTurn at once (`0x22f2cc` with
   force set), without waiting for the usual 10 s interval.
6. On failure, the client logs "Command execute failed. Type %d, fail
   position %d", deletes the command and sends nothing.

Consequences:

- **Success acknowledges itself.** The command comes back within
  milliseconds in an 11292 carrying the client's real tick. The server needs
  no special handling: ordinary replay applies it.
- **Validation is not bypassed.** The server can trigger only actions that
  are legal for the player at that moment. A rejected command fails silently,
  with no echo and no on-screen effect.
- **State changes appear; tap-only UI probably does not.** Changes made
  inside the command (stats, objects, timers) show up on screen. Animations or
  popups that the UI handler adds around the call are probably skipped
  (inferred, not tested).
- Commands that draw from the client's shared world RNG roll exactly as they
  would for a real tap. The server can replay them only as well as it replays
  player actions.

## Testing

Send the body as an extra reply. Trigger on 11292, which the client first
sends about 10 s after the farm loads:

```text
--reply 11292=28430:<hex body>
```

`--reply` fires once per connection; `--reply-every` repeats on every 11292.

Pick a command the account has already sent itself: copy its decoded fields
from `data/<id>/turns.jsonl`, and check its preconditions (ingredients, free
slots, balances) through the account store. The field order in the command
table can be wrong; the capture is authoritative.

VInt encoding (Supercell format): the first byte holds 6 value bits, the sign
in bit 6 and a continuation flag in bit 7; each following byte holds 7 value
bits and a continuation flag in bit 7. Values under 64 are one byte.

### Live result: start production

`28430:0a80a8c301819f4900` encodes command 10, product 1600000 (Chicken Food),
building 600001 (Feed Mill), tick 0. On an account with enough Wheat and Corn
and an empty Feed Mill queue:

```text
23:31:49.555345  C→S 11292  (trigger)
23:31:49.555435  S→C 28430  0a80a8c301819f4900
23:31:49.581921  C→S 11292  n=1: 0a 80a8c301 819f49 b104   (cmd 10, tick 305)
23:31:59.683913  C→S 11292  regular interval resumes
```

The production appeared in the Feed Mill queue, the echo arrived 26 ms later
with the client's own tick, and the server replayed it like any other turn.

### Live result: command 52 rejected

`28430:3400` (command 52, buy an ad token with diamonds; tick-only payload)
had no effect in two runs, once triggered on 16368 and once on 11292, and
produced no echo. The account had diamonds, a roadside shop and no ad token.
The command's own validator (`0x133578`) must therefore have rejected it. Its
failure codes are:

| Code | Condition |
| --- | --- |
| 1 | Game mode not in {1, 4, 6} |
| 2 | No roadside shop |
| 3 | Shop state check at shop `+0x68` |
| 4 | Player already holds an ad token (`AdvertisementDiamondPurchases`, 1900030 > 0) |
| 5 | Feature gate `[globals+0x118]` closed |

A diamond check follows. Which condition fired is unknown.

## Open questions

- Which check rejected command 52.
- The readiness check also requires a global object (`0xEEA448`) whose
  field `+8` is zero. What that object is, and when the pending list is
  drained, is not traced. Whether a command sent during farm load (on
  16368) runs later was not separated from the command 52 failure.
- A general server-side API for arbitrary 28430 commands remains absent; the neighborhood sender handles membership commands.
