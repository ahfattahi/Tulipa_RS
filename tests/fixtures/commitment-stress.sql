UPDATE asset SET unit_commitment = 'basic', min_operating_point = 0.3,
                 unit_commitment_integer = true WHERE asset = 'ccgt';
UPDATE asset SET unit_commitment = 'basic', min_operating_point = 0.2,
                 vintage_method = 'compact_profiles' WHERE asset = 'ocgt';
INSERT INTO assets_profiles (asset, commission_year, profile_type, profile_name)
VALUES ('ccgt', 2030, 'availability', 'availability-wind'),
       ('ocgt', 2030, 'availability', 'availability-solar');
CREATE TABLE IF NOT EXISTS assets_rep_periods_partitions
    (asset VARCHAR, milestone_year INTEGER, rep_period INTEGER, specification VARCHAR, partition VARCHAR);
INSERT INTO assets_rep_periods_partitions (asset, milestone_year, rep_period, specification, partition)
VALUES ('ccgt', 2030, 1, 'uniform', '3'),
       ('ocgt', 2030, 1, 'uniform', '2');
