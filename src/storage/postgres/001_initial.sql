CREATE TABLE accounts (
    id bigint PRIMARY KEY CHECK (id <> 0),
    pass_token bytea NOT NULL CHECK (octet_length(pass_token) > 0),
    created_at text NOT NULL
);

CREATE TABLE farms (
    account_id bigint PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    name bytea,
    farm_settings json NOT NULL,
    seasonal_state json NOT NULL,
    map_properties json NOT NULL,
    has_object_list boolean NOT NULL,
    map_width bigint CHECK (map_width BETWEEN 0 AND 4294967295),
    map_height bigint CHECK (map_height BETWEEN 0 AND 4294967295),
    object_version bigint CHECK (object_version BETWEEN 0 AND 4294967295)
);

CREATE TABLE player_statistics (
    account_id bigint REFERENCES farms(account_id) ON DELETE CASCADE,
    statistic integer CHECK (statistic >= 0),
    quantity integer NOT NULL CHECK (quantity >= 0),
    PRIMARY KEY (account_id, statistic)
);

CREATE TABLE inventory (
    account_id bigint REFERENCES farms(account_id) ON DELETE CASCADE,
    holder smallint CHECK (holder BETWEEN 0 AND 2),
    item integer CHECK (item >= 0),
    quantity integer NOT NULL CHECK (quantity >= 0),
    PRIMARY KEY (account_id, holder, item)
);

CREATE TABLE farm_objects (
    account_id bigint REFERENCES farms(account_id) ON DELETE CASCADE,
    position integer CHECK (position >= 0),
    kind bigint CHECK (kind BETWEEN 0 AND 4294967295),
    x integer,
    y integer,
    properties json NOT NULL,
    PRIMARY KEY (account_id, position)
);

CREATE TABLE roadside_stands (
    account_id bigint REFERENCES farms(account_id) ON DELETE CASCADE,
    position integer CHECK (position >= 0),
    item bigint NOT NULL CHECK (item BETWEEN 0 AND 4294967295),
    quantity bigint NOT NULL CHECK (quantity BETWEEN 0 AND 4294967295),
    price bigint NOT NULL CHECK (price BETWEEN 0 AND 4294967295),
    buyer bigint CHECK (buyer <> 0),
    advertised boolean NOT NULL,
    PRIMARY KEY (account_id, position)
);

CREATE TABLE replay_state (
    account_id bigint PRIMARY KEY REFERENCES farms(account_id) ON DELETE CASCADE,
    command_replay boolean NOT NULL,
    table_unlocks boolean NOT NULL,
    order_board_unlocked boolean NOT NULL,
    completed_predefined_orders smallint[] NOT NULL,
    active_special_order_slots bigint[] NOT NULL,
    completed_tutorial_rows smallint[] NOT NULL,
    farm_clock_ms bigint,
    roadside_clock_ms bigint,
    legacy_construction_costs json NOT NULL,
    extensions json NOT NULL
);

CREATE TABLE turns (
    sequence bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    account_id bigint NOT NULL REFERENCES farms(account_id) ON DELETE CASCADE,
    record json NOT NULL
);
CREATE INDEX turns_by_account ON turns (account_id, sequence DESC);

-- Cooldowns are kept separately because they can survive account deletion.
CREATE TABLE development_resets (
    account_id bigint PRIMARY KEY CHECK (account_id <> 0),
    time_ms bigint NOT NULL
);

CREATE TABLE neighborhood_sequence (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    last_id bigint NOT NULL CHECK (last_id <> 0)
);

CREATE TABLE neighborhoods (
    id bigint PRIMARY KEY CHECK (id <> 0),
    name bytea NOT NULL,
    motto bytea NOT NULL,
    description bytea NOT NULL,
    badge bigint[] NOT NULL CHECK (cardinality(badge) = 3),
    kind integer NOT NULL CHECK (kind BETWEEN 0 AND 2),
    min_level integer NOT NULL CHECK (min_level BETWEEN 0 AND 700),
    flag boolean NOT NULL,
    language bytea NOT NULL
);

CREATE TABLE neighborhood_members (
    neighborhood_id bigint REFERENCES neighborhoods(id) ON DELETE CASCADE,
    player_id bigint UNIQUE CHECK (player_id <> 0),
    name bytea NOT NULL,
    role integer NOT NULL CHECK (role BETWEEN 1 AND 4),
    level bigint NOT NULL CHECK (level BETWEEN 0 AND 4294967295),
    joined_at bigint NOT NULL,
    PRIMARY KEY (neighborhood_id, player_id)
);
CREATE UNIQUE INDEX neighborhood_one_leader ON neighborhood_members (neighborhood_id) WHERE role = 2;

CREATE TABLE neighborhood_stream (
    neighborhood_id bigint REFERENCES neighborhoods(id) ON DELETE CASCADE,
    position integer CHECK (position >= 0),
    entry_id bigint NOT NULL,
    author bigint NOT NULL,
    name bytea NOT NULL,
    role bigint NOT NULL CHECK (role BETWEEN 0 AND 4294967295),
    kind text NOT NULL CHECK (kind IN ('chat', 'request', 'event', 'notice')),
    message bytea,
    event_kind bigint CHECK (event_kind BETWEEN 0 AND 4294967295),
    other_player bigint,
    other_name bytea,
    CHECK (
        (kind = 'event' AND message IS NULL AND event_kind IS NOT NULL AND other_player IS NOT NULL AND other_name IS NOT NULL)
        OR (kind <> 'event' AND message IS NOT NULL AND event_kind IS NULL AND other_player IS NULL AND other_name IS NULL)
    ),
    PRIMARY KEY (neighborhood_id, position)
);

CREATE TABLE neighborhood_stream_seen (
    neighborhood_id bigint,
    position integer,
    player_id bigint,
    PRIMARY KEY (neighborhood_id, position, player_id),
    FOREIGN KEY (neighborhood_id, position) REFERENCES neighborhood_stream(neighborhood_id, position) ON DELETE CASCADE
);

CREATE TABLE neighborhood_requests (
    neighborhood_id bigint REFERENCES neighborhoods(id) ON DELETE CASCADE,
    player_id bigint,
    stream_entry bigint NOT NULL,
    PRIMARY KEY (neighborhood_id, player_id)
);

-- Inbox and report rows describe historical events, so their actors and
-- neighborhood IDs can outlive the corresponding accounts or groups.
CREATE TABLE neighborhood_inbox_owners (
    player_id bigint PRIMARY KEY
);

CREATE TABLE neighborhood_inbox (
    player_id bigint REFERENCES neighborhood_inbox_owners(player_id) ON DELETE CASCADE,
    position integer CHECK (position >= 0),
    entry_id bigint NOT NULL,
    neighborhood_id bigint NOT NULL,
    name bytea NOT NULL,
    badge bigint[] NOT NULL CHECK (cardinality(badge) = 3),
    actor bigint NOT NULL,
    actor_name bytea NOT NULL,
    kind text NOT NULL CHECK (kind IN ('invitation', 'kick', 'settings', 'accepted')),
    PRIMARY KEY (player_id, position)
);

CREATE TABLE neighborhood_join_delay (
    player_id bigint PRIMARY KEY,
    join_at bigint,
    level bigint CHECK (level BETWEEN 0 AND 4294967295)
);

CREATE TABLE neighborhood_reports (
    position integer PRIMARY KEY CHECK (position >= 0),
    reporter bigint NOT NULL,
    target bigint NOT NULL,
    entry bigint NOT NULL,
    reason bigint NOT NULL CHECK (reason BETWEEN 0 AND 4294967295)
);
