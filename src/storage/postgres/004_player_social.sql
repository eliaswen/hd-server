CREATE TABLE player_social (
    singleton integer PRIMARY KEY CHECK (singleton = 1),
    state jsonb NOT NULL
);
