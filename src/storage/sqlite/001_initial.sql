CREATE TABLE accounts (
    id INTEGER PRIMARY KEY CHECK (id <> 0),
    pass_token TEXT NOT NULL CHECK (length(CAST(pass_token AS BLOB)) > 0),
    created_at TEXT NOT NULL
) STRICT;

CREATE TABLE farms (
    account_id INTEGER PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    name TEXT,
    farm_settings TEXT NOT NULL,
    seasonal_state TEXT NOT NULL,
    map_properties TEXT NOT NULL,
    has_object_list INTEGER NOT NULL CHECK (has_object_list IN (0, 1)),
    map_width INTEGER,
    map_height INTEGER,
    object_version INTEGER,
    replay TEXT NOT NULL
) STRICT;

-- Holder -1 is the player statistics map, 0 is farm inventory, and
-- holders 1 and 2 are the individually saved helper inventories.
CREATE TABLE counters (
    account_id INTEGER NOT NULL REFERENCES farms(account_id) ON DELETE CASCADE,
    holder INTEGER NOT NULL CHECK (holder BETWEEN -1 AND 2),
    kind INTEGER NOT NULL CHECK (kind BETWEEN 0 AND 2147483647),
    quantity INTEGER NOT NULL CHECK (quantity BETWEEN 0 AND 2147483647),
    PRIMARY KEY (account_id, holder, kind)
) STRICT;

CREATE TABLE farm_objects (
    account_id INTEGER NOT NULL REFERENCES farms(account_id) ON DELETE CASCADE,
    position INTEGER NOT NULL CHECK (position >= 0),
    kind INTEGER,
    x INTEGER,
    y INTEGER,
    properties TEXT NOT NULL,
    PRIMARY KEY (account_id, position)
) STRICT;

CREATE TABLE roadside_stands (
    account_id INTEGER NOT NULL REFERENCES farms(account_id) ON DELETE CASCADE,
    position INTEGER NOT NULL CHECK (position >= 0),
    item INTEGER NOT NULL,
    quantity INTEGER NOT NULL,
    price INTEGER NOT NULL,
    buyer INTEGER CHECK (buyer <> 0),
    advertised INTEGER NOT NULL CHECK (advertised IN (0, 1)),
    PRIMARY KEY (account_id, position)
) STRICT;

CREATE TABLE turns (
    sequence INTEGER PRIMARY KEY,
    account_id INTEGER NOT NULL REFERENCES farms(account_id) ON DELETE CASCADE,
    record TEXT NOT NULL
) STRICT;
CREATE INDEX turns_by_account ON turns (account_id, sequence DESC);

CREATE TABLE development_resets (
    account_id INTEGER PRIMARY KEY CHECK (account_id <> 0),
    time_ms INTEGER NOT NULL
) STRICT;

CREATE TABLE neighborhood_sequence (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    last_id INTEGER NOT NULL
) STRICT;

CREATE TABLE neighborhoods (
    id INTEGER PRIMARY KEY CHECK (id <> 0),
    settings TEXT NOT NULL
) STRICT;

CREATE TABLE neighborhood_members (
    neighborhood_id INTEGER NOT NULL REFERENCES neighborhoods(id) ON DELETE CASCADE,
    player_id INTEGER NOT NULL UNIQUE CHECK (player_id <> 0),
    name TEXT NOT NULL,
    role INTEGER NOT NULL CHECK (role BETWEEN 1 AND 4),
    level INTEGER NOT NULL,
    joined_at INTEGER NOT NULL,
    PRIMARY KEY (neighborhood_id, player_id)
) STRICT;
CREATE UNIQUE INDEX neighborhood_one_leader ON neighborhood_members (neighborhood_id) WHERE role = 2;

CREATE TABLE neighborhood_stream (
    neighborhood_id INTEGER NOT NULL REFERENCES neighborhoods(id) ON DELETE CASCADE,
    position INTEGER NOT NULL CHECK (position >= 0),
    entry TEXT NOT NULL,
    PRIMARY KEY (neighborhood_id, position)
) STRICT;

CREATE TABLE neighborhood_requests (
    neighborhood_id INTEGER NOT NULL REFERENCES neighborhoods(id) ON DELETE CASCADE,
    player_id INTEGER NOT NULL,
    stream_entry INTEGER NOT NULL,
    PRIMARY KEY (neighborhood_id, player_id)
) STRICT;

CREATE TABLE neighborhood_inbox (
    player_id INTEGER PRIMARY KEY,
    entries TEXT NOT NULL
) STRICT;

CREATE TABLE neighborhood_join_delay (
    player_id INTEGER PRIMARY KEY,
    join_at INTEGER,
    level INTEGER
) STRICT;

CREATE TABLE neighborhood_reports (
    position INTEGER PRIMARY KEY CHECK (position >= 0),
    reporter INTEGER NOT NULL,
    target INTEGER NOT NULL,
    entry INTEGER NOT NULL,
    reason INTEGER NOT NULL
) STRICT;
