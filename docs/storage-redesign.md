# Save storage redesign

## Scope

- Replace the current JSON save layout with a versioned, hand-editable format.
  Group frequently edited data (such as player stats, balances and inventory)
  separately from complex farm map data. Use descriptive field names and
  readable game identifiers instead of opaque protocol numbers.
- Implement a PostgreSQL backend through the existing `Store` and `Backend`
  API. Model persistent game state with typed relational tables, foreign keys,
  constraints and transactions, making use of PostgreSQL's native capabilities.
- Preserve account credentials, farm progress, replay state and other persisted
  data when migrating existing saves, with a way to verify migration results.
- Keep the storage changes isolated from ongoing gameplay implementation and
  verify equivalent behavior across both backends before switching saves over.

This document records the initial project scope. The JSON layout, SQL schema,
migration strategy and implementation will be developed in this branch.
