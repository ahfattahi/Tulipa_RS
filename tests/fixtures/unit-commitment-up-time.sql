CREATE TABLE asset (asset VARCHAR, minimum_up_time DOUBLE, maximum_up_time DOUBLE);
INSERT INTO asset VALUES ('a', 1.0, 1.5), ('b', 2.0, NULL);
CREATE TABLE rep_periods_data (milestone_year INTEGER, rep_period INTEGER, resolution DOUBLE);
INSERT INTO rep_periods_data VALUES (2030, 1, 0.5), (2030, 2, 1.0);
CREATE TABLE var_units_on (id BIGINT, asset VARCHAR, milestone_year INTEGER, rep_period INTEGER, time_block_start INTEGER);
INSERT INTO var_units_on VALUES
  (1,'a',2030,1,1), (2,'a',2030,1,2), (3,'a',2030,1,3), (4,'a',2030,1,4),
  (5,'b',2030,2,1), (6,'b',2030,2,2);
CREATE TABLE var_start_up AS SELECT * FROM var_units_on;
CREATE TABLE cons_minimum_up_time (id BIGINT, asset VARCHAR, milestone_year INTEGER, rep_period INTEGER, time_block_start INTEGER, time_block_end INTEGER);
INSERT INTO cons_minimum_up_time VALUES
  (1,'a',2030,1,1,1), (2,'a',2030,1,2,2), (3,'a',2030,1,3,3), (4,'a',2030,1,4,4),
  (5,'b',2030,2,1,1), (6,'b',2030,2,2,2);
CREATE TABLE cons_maximum_up_time AS SELECT * FROM cons_minimum_up_time WHERE asset = 'a';
ALTER TABLE asset ADD COLUMN minimum_down_time DOUBLE;
ALTER TABLE asset ADD COLUMN vintage_method VARCHAR;
UPDATE asset SET minimum_down_time = 1.0, vintage_method = 'aggregated' WHERE asset = 'a';
UPDATE asset SET minimum_down_time = 2.0, vintage_method = 'compact_profiles' WHERE asset = 'b';
CREATE TABLE var_shut_down AS SELECT * FROM var_units_on;
CREATE TABLE cons_minimum_down_time_aggregated_vintage_method AS SELECT * FROM cons_minimum_up_time WHERE asset = 'a';
CREATE TABLE cons_minimum_down_time_compact_vintage_method AS
  SELECT id - 4 AS id, asset, milestone_year, rep_period, time_block_start, time_block_end FROM cons_minimum_up_time WHERE asset = 'b';
CREATE TABLE expr_available_asset_units_aggregated_vintage_method (id BIGINT, asset VARCHAR, milestone_year INTEGER);
INSERT INTO expr_available_asset_units_aggregated_vintage_method VALUES (1,'a',2030);
CREATE TABLE expr_available_asset_units_compact_vintage_method (id BIGINT, asset VARCHAR, milestone_year INTEGER);
INSERT INTO expr_available_asset_units_compact_vintage_method VALUES (1,'b',2030), (2,'b',2030);
