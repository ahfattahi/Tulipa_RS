UPDATE asset SET use_binary_storage_method = 'binary' WHERE asset = 'battery';
UPDATE asset SET use_binary_storage_method = 'relaxed_binary' WHERE asset = 'phs';
UPDATE asset_milestone SET investable = true WHERE asset = 'phs';
UPDATE asset_commission SET investment_max_limit = 200.0 WHERE asset = 'phs';
INSERT INTO assets_profiles (asset, commission_year, profile_type, profile_name)
VALUES ('battery', 2030, 'availability', 'availability-wind'),
       ('phs', 2030, 'availability', 'availability-solar');
INSERT INTO assets_rep_periods_partitions (asset, milestone_year, rep_period, specification, partition)
VALUES ('battery', 2030, 1, 'uniform', '3'),
       ('phs', 2030, 1, 'uniform', '2');
