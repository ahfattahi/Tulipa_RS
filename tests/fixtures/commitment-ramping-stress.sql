UPDATE asset SET unit_commitment = 'basic', min_operating_point = 0.3,
                 unit_commitment_integer = true, ramping = true,
                 max_ramp_up = 0.2, max_ramp_down = 0.4 WHERE asset = 'ccgt';
UPDATE asset SET unit_commitment = 'basic', min_operating_point = 0.2,
                 vintage_method = 'compact_profiles', ramping = true,
                 max_ramp_up = 0.3, max_ramp_down = 0.5 WHERE asset = 'ocgt';
INSERT INTO assets_profiles (asset, commission_year, profile_type, profile_name)
VALUES ('ccgt', 2030, 'availability', 'availability-wind'),
       ('ocgt', 2030, 'availability', 'availability-solar');
CREATE TABLE IF NOT EXISTS assets_rep_periods_partitions
    (asset VARCHAR, milestone_year INTEGER, rep_period INTEGER, specification VARCHAR, partition VARCHAR);
INSERT INTO assets_rep_periods_partitions (asset, milestone_year, rep_period, specification, partition)
VALUES ('ccgt', 2030, 1, 'uniform', '3'),
       ('ocgt', 2030, 1, 'uniform', '2');
CREATE TABLE IF NOT EXISTS flows_rep_periods_partitions
    (from_asset VARCHAR, to_asset VARCHAR, milestone_year INTEGER, rep_period INTEGER, specification VARCHAR, partition VARCHAR);
INSERT INTO flows_rep_periods_partitions (from_asset, to_asset, milestone_year, rep_period, specification, partition)
VALUES ('ccgt', 'demand', 2030, 1, 'explicit', '2;4;18'),
       ('ocgt', 'demand', 2030, 1, 'uniform', '3');
