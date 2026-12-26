ALTER TABLE neighborhoods ADD COLUMN tags bigint NOT NULL DEFAULT 0;
ALTER TABLE neighborhood_stream ADD COLUMN author_level bigint NOT NULL DEFAULT 0 CHECK (author_level BETWEEN 0 AND 4294967295);
ALTER TABLE neighborhood_stream ADD COLUMN created_at bigint NOT NULL DEFAULT 0;
