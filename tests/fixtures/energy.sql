CREATE TABLE cons_max_energy_inter_period (id BIGINT, asset VARCHAR, milestone_year INTEGER, scenario INTEGER, period_block_start INTEGER, period_block_end INTEGER);
INSERT INTO cons_max_energy_inter_period VALUES (1,'a',2030,1,1,2), (2,'b',2030,2,1,1);
CREATE TABLE cons_min_energy_inter_period AS SELECT * FROM cons_max_energy_inter_period;
CREATE TABLE asset_milestone (asset VARCHAR, milestone_year INTEGER, max_energy_timeframe_partition DOUBLE, min_energy_timeframe_partition DOUBLE);
INSERT INTO asset_milestone VALUES ('a',2030,100,20), ('b',2030,30,10);
CREATE TABLE assets_timeframe_profiles (asset VARCHAR, milestone_year INTEGER, scenario INTEGER, profile_type VARCHAR, profile_name VARCHAR);
INSERT INTO assets_timeframe_profiles VALUES ('a',2030,1,'max_energy','max-a');
CREATE TABLE profiles_timeframe (profile_name VARCHAR, milestone_year INTEGER, period INTEGER, value DOUBLE);
INSERT INTO profiles_timeframe VALUES ('max-a',2030,1,0.5), ('max-a',2030,2,1.5);
CREATE TABLE rep_periods_mapping (milestone_year INTEGER, scenario INTEGER, period INTEGER, rep_period INTEGER, weight DOUBLE);
INSERT INTO rep_periods_mapping VALUES
  (2030,1,1,1,0.25), (2030,1,1,2,0.75), (2030,1,2,1,0.5), (2030,1,2,2,0.5),
  (2030,2,1,1,1.0);
CREATE TABLE rep_periods_data (milestone_year INTEGER, rep_period INTEGER, num_timesteps INTEGER);
INSERT INTO rep_periods_data VALUES (2030,1,2), (2030,2,1);
CREATE TABLE var_flow (id BIGINT, from_asset VARCHAR, to_asset VARCHAR, milestone_year INTEGER, rep_period INTEGER, time_block_start INTEGER, time_block_end INTEGER);
INSERT INTO var_flow VALUES
  (1,'a','load',2030,1,1,2), (2,'a','load',2030,2,1,1), (3,'b','load',2030,1,1,2);
