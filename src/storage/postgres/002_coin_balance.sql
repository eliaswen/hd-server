INSERT INTO player_statistics (account_id, statistic, quantity)
SELECT account_id, 1900000, quantity FROM player_statistics WHERE statistic = 1900131
ON CONFLICT (account_id, statistic) DO UPDATE
SET quantity = least(2147483647, player_statistics.quantity::bigint + excluded.quantity);

DELETE FROM player_statistics WHERE statistic = 1900131;
