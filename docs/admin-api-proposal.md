# Admin HTTP API proposal

The admin API gives the web UI and scripts the same controls for server
configuration, players, farms, social systems, and operations. This proposal is
for review. The [current API](usage.md#admin-api) uses the existing unversioned
account routes and one token from the server configuration.

## HTTP contract

Proposed base path is `/api/v1` on the separate admin listener. The tables below
show paths relative to that base. Use HTTPS for remote access and deploy the
web UI on the same origin. Publish an OpenAPI document at
`GET /openapi.json` when implementation begins.

- Use JSON for control requests and responses. Backups and captures have
  authenticated download endpoints with their own media types.
- Encode account IDs and other 64-bit identifiers as decimal strings for
  JavaScript clients. Use UTC RFC 3339 timestamps.
- Lists use `?limit=50&cursor=...` with a maximum of 200 items. Return
  `{"items": [...], "next_cursor": null}` on the final page. Account lists filter
  by name, ID, login status and moderation status. Turn logs support an
  account-local sequence cursor and an optional message or command filter.
- Use `201` for newly created resources, `204` for successful deletes, and
  `202` with a `Location` pointing to an operation for accepted background work.
- Errors use a stable machine code, a display message, and a request ID. Use
  `401` for invalid credentials, `403` for missing permissions, `404` for
  missing resources, `409` for conflicts with active state, `412` for stale
  revisions, `422` for invalid field values and `428` for missing preconditions.

```json
{
  "error": {
    "code": "account_online",
    "message": "Disconnect this account before replacing its farm.",
    "request_id": "req_01"
  }
}
```

Keep the current authenticated routes available during migration. The versioned
routes can then adopt the common response formats without changing existing
scripts' response shapes.

## Tokens and permissions

| Method and path | Behavior |
| --- | --- |
| `POST /tokens` | Generate a token for a named operator or automation. Accept a label, scopes and an expiry. Return the secret once with its ID. |
| `GET /tokens` | List token IDs, labels, scopes, creator IDs, creation and expiry times, and last-used time. |
| `GET /tokens/{id}` | Read token metadata. `GET /identity` returns the caller's own metadata and permissions. |
| `POST /tokens/{id}/rotate` | Issue a successor with the same permissions, with an optional bounded overlap for replacing client credentials. |
| `DELETE /tokens/{id}` | Revoke the token immediately for subsequent requests. |

Use the local config token to bootstrap the first operator. Give issued tokens
32 random bytes of secret material, store credential digests, and show the
secret only in the creation or rotation response. Require `tokens:manage` for
issuance and revocation. A caller can issue only scopes it holds and can
delegate. Start with `server:read`, `server:write`, `accounts:read`,
`accounts:write`, `moderation:write`, `social:write`, `content:write`,
`diagnostics:read`, `backups:manage`, `audit:read` and `tokens:manage`.
Keep backup downloads and raw captures separately permissioned from normal
account reads. Record the token ID on administrative actions.

## Server and operations

| Method and path | Behavior |
| --- | --- |
| `GET /server`, `GET /server/health` | Show version, uptime, listener addresses, game connection count, last game-client activity, storage readiness and component health. |
| `GET /server/capabilities` | List supported operations, including backend and supervisor capabilities, so the UI can present controls available on this instance. |
| `GET /config`, `GET /config/schema` | Return desired and effective settings, their source (default, file or CLI), and field metadata including whether changes are live or restart-bound. Redact secrets. |
| `POST /config/validate`, `PATCH /config` | Validate a draft. Save validated managed settings with an expected revision, apply live settings and list changes pending restart. |
| `PUT /server/maintenance` | Set whether fresh game logins are accepted, a player-facing message, and whether active game sessions should drain or disconnect. Keep the admin listener available. |
| `POST /server/notices` | Send a supported notice to a session, an account's active sessions, or all active sessions. Report accepted delivery counts. |
| `GET /sessions`, `GET /sessions/{id}`, `DELETE /sessions/{id}` | Inspect game connections and disconnect an individual session. |
| `POST /server/restart`, `POST /server/shutdown` | Request a graceful lifecycle operation. Restart requires the embedding host or service supervisor to advertise support. |
| `GET /operations/{id}`, `GET /operations` | Poll background jobs for queued, running, succeeded or failed status, progress and result. |
| `GET /audit` | Filter administrative history by actor, action, target, time or outcome. |

Apply the config model to bootstrap, game and admin listeners, resource
locations, storage, replay and recovery, starter settings, client timing,
logging and captures. Settings supplied by the process launch configuration
remain authoritative for that process. Report those overrides in effective
settings. For storage backend changes and migrations, expose validation and
job status, and coordinate exclusive access with the host. Keep host service
credentials and arbitrary filesystem paths under host control.

## Accounts and farms

| Method and path | Behavior |
| --- | --- |
| `GET /accounts`, `POST /accounts`, `GET /accounts/{id}` | Search, provision and inspect accounts. Keep player login credentials out of ordinary account responses. |
| `PUT /accounts/{id}/ban`, `DELETE /accounts/{id}/ban` | Set or lift a ban with an optional expiry and an operator reason. Enforce bans at login and disconnect affected active sessions. |
| `DELETE /accounts/{id}`, `POST /accounts/{id}/restore`, `POST /accounts/{id}/purge` | Archive an account and revoke login access. Require separate authorization to restore or permanently purge an archived account. |
| `POST /accounts/{id}/credential-reset` | Replace login credentials through a dedicated operation and invalidate existing sessions. |
| `GET /accounts/{id}/farm`, `PUT /accounts/{id}/farm` | Export or replace the versioned editable farm document, including progression, unlocks, inventory, objects and persisted subsystem state. |
| `GET /accounts/{id}/progress`, `PATCH /accounts/{id}/progress` | Read or edit supported progression fields such as XP and tutorial state. |
| `GET /accounts/{id}/inventory`, `POST /accounts/{id}/inventory/adjustments` | List items and apply an atomic set of validated quantity changes. |
| `GET /accounts/{id}/balances`, `POST /accounts/{id}/balances/adjustments` | Read supported counters and apply audited grants or deductions. |
| `GET /accounts/{id}/farm/objects`, `PATCH /accounts/{id}/farm/objects/{id}` | Inspect and edit supported object properties. Bind object handles to the farm revision because current serials are positional. |
| `GET /accounts/{id}/turns`, `GET /accounts/{id}/turns/{sequence}` | Inspect recorded turns and replay outcomes. |
| `POST /accounts/{id}/farm/reset`, `POST /accounts/{id}/farm/finish-timers` | Run explicit administrative actions with an audit reason. Reset uses the configured starter farm. |

Use the same storage and validation rules across the file, SQLite and
PostgreSQL backends. Farm reads return an `ETag`. Require `If-Match` on edits
and recheck the revision at commit. A farm revision advances for both player
turns and API writes. Reject online edits with `409 account_online` until the
operation can coordinate a reload of the farm and invalidate the live session's
replay state. Retryable mutations such as grants, provisions and jobs accept an
`Idempotency-Key`. A repeat with the same principal, route, key and payload
returns the recorded outcome. Reusing the key with a different payload yields
`409`.

The farm document is the broad management surface. Add targeted subresources
as needed for supported production queues, timers, storage buildings, tasks,
orders and shops. Validate those edits through the domain logic and return
capabilities for each subsystem as it becomes available.

## Social, content and storage

| Method and path | Behavior |
| --- | --- |
| `GET /accounts/{id}/friends`, `PUT /accounts/{id}/friends/{friend_id}`, `DELETE /accounts/{id}/friends/{friend_id}` | Inspect and manage supported friend relationships. |
| `GET /neighborhoods`, `GET /neighborhoods/{id}`, `PATCH /neighborhoods/{id}` | Search neighborhoods and edit supported settings. Member resources under `/neighborhoods/{id}/members` manage roles and membership. |
| `GET /neighborhoods/{id}/chat`, `DELETE /neighborhoods/{id}/chat/{message_id}` | Inspect and moderate stored chat. Invitation and request-board resources sit under the same neighborhood. |
| `GET /content/releases`, `POST /content/releases`, `PUT /content/active-release` | Inspect the active client manifest and asset mappings, validate or stage release assets, then activate a release or roll back to one already staged. |
| `GET /diagnostics/logs`, `GET /diagnostics/captures`, `GET /diagnostics/captures/{id}/download` | Query logs and inspect or download authorized connection captures. Configure capture retention via `/config`. |
| `GET /backups`, `POST /backups`, `GET /backups/{id}/download`, `DELETE /backups/{id}` | List, create, download and expire backups through the selected backend. |
| `POST /backups/{id}/restore`, `POST /storage/migrations` | Validate and stage a restore or migration, then apply it under maintenance with exclusive access. Report work through operations. |

Apply the same revision and conflict handling to neighborhood edits, content
activation and config changes. Audit all mutations with actor ID, target,
reason, timestamp, outcome and request ID. Redact tokens and player credentials
from responses and audit events. Require an operator reason for destructive
operations and enforce bounded request sizes and pagination.

## Delivery order

1. Establish the versioned HTTP contract and token issuance. Port the existing
   account, progress, turn and farm routes and add server health and identity.
2. Add account and session management, safe farm edits, maintenance, and the
   audit endpoints. Build the first UI against these routes.
3. Add config changes, content releases, social administration, diagnostics,
   backups and supervised lifecycle operations. Advertise capabilities as
   each action becomes available.
