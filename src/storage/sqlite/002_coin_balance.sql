INSERT INTO counters (account_id, holder, kind, quantity)
SELECT account_id, holder, 1900000, quantity FROM counters
WHERE holder = -1 AND kind = 1900131
ON CONFLICT (account_id, holder, kind) DO UPDATE
SET quantity = min(2147483647, counters.quantity + excluded.quantity);

DELETE FROM counters WHERE holder = -1 AND kind = 1900131;
