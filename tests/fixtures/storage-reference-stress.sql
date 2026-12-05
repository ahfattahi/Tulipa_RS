UPDATE asset_milestone SET initial_storage_level = NULL WHERE asset = 'battery';
UPDATE asset_milestone SET initial_storage_level = 0.4 WHERE asset = 'flow_battery';
UPDATE asset_milestone SET storage_inflows = 3.0 WHERE asset = 'battery';
UPDATE rep_periods_mapping SET weight = CASE WHEN rep_period = 1 THEN 0.3 WHEN rep_period = 2 THEN 0.7 ELSE 0.0 END;
INSERT INTO assets_profiles VALUES ('battery', 2030, 'inflows', 'storage-inflows');
INSERT INTO profiles_rep_periods
SELECT 'storage-inflows', milestone_year, rep_period, timestep, 0.01 * timestep
FROM profiles_rep_periods WHERE profile_name = 'availability-wind';
INSERT INTO assets_timeframe_profiles VALUES
    ('flow_battery', 2030, 1, 'max_storage_level', 'storage-max'),
    ('flow_battery', 2030, 1, 'min_storage_level', 'storage-min');
INSERT INTO profiles_timeframe
SELECT 'storage-max', milestone_year, period, 0.9 - 0.05 * (period % 3)
FROM timeframe_data WHERE milestone_year = 2030;
INSERT INTO profiles_timeframe
SELECT 'storage-min', milestone_year, period, 0.1 + 0.05 * (period % 3)
FROM timeframe_data WHERE milestone_year = 2030;
