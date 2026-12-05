CREATE TABLE expr_available_energy_capacity_aggregated_vintage_method (id BIGINT, asset VARCHAR, milestone_year INTEGER);
INSERT INTO expr_available_energy_capacity_aggregated_vintage_method VALUES (1, 's', 2030);
CREATE TABLE cons_max_storage_level_intra_rep_period_limit (id BIGINT, asset VARCHAR, milestone_year INTEGER, rep_period INTEGER, time_block_start INTEGER, time_block_end INTEGER, storage_level_id BIGINT);
INSERT INTO cons_max_storage_level_intra_rep_period_limit VALUES (1, 's', 2030, 1, 1, 2, 1);
CREATE TABLE cons_min_storage_level_intra_rep_period_limit AS SELECT * FROM cons_max_storage_level_intra_rep_period_limit;
CREATE TABLE assets_profiles (asset VARCHAR, commission_year INTEGER, profile_type VARCHAR, profile_name VARCHAR);
INSERT INTO assets_profiles VALUES ('s', 2030, 'max_storage_level', 'max'), ('s', 2030, 'min_storage_level', 'min');
CREATE TABLE profiles_rep_periods (profile_name VARCHAR, milestone_year INTEGER, rep_period INTEGER, timestep INTEGER, value DOUBLE);
INSERT INTO profiles_rep_periods VALUES ('max', 2030, 1, 1, 0.6), ('max', 2030, 1, 2, 1.0), ('min', 2030, 1, 1, 0.2), ('min', 2030, 1, 2, 0.3);
