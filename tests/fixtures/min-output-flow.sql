CREATE TABLE asset (asset VARCHAR, capacity DOUBLE, min_operating_point DOUBLE);
INSERT INTO asset VALUES ('a',100,0.4), ('b',50,0.5);
CREATE TABLE cons_min_output_flow_without_unit_commitment_aggregated_vintage_method
  (id BIGINT, asset VARCHAR, milestone_year INTEGER, rep_period INTEGER, time_block_start INTEGER, time_block_end INTEGER);
INSERT INTO cons_min_output_flow_without_unit_commitment_aggregated_vintage_method VALUES (1,'a',2030,1,1,2);
CREATE TABLE cons_min_output_flow_without_unit_commitment_compact_vintage_method AS
  SELECT 1::BIGINT AS id, 'b'::VARCHAR AS asset, 2030::INTEGER AS milestone_year, 1::INTEGER AS rep_period, 1::INTEGER AS time_block_start, 2::INTEGER AS time_block_end;
CREATE TABLE expr_available_asset_units_aggregated_vintage_method (id BIGINT, asset VARCHAR, milestone_year INTEGER);
INSERT INTO expr_available_asset_units_aggregated_vintage_method VALUES (1,'a',2030);
CREATE TABLE expr_available_asset_units_compact_vintage_method (id BIGINT, asset VARCHAR, milestone_year INTEGER);
INSERT INTO expr_available_asset_units_compact_vintage_method VALUES (1,'b',2030), (2,'b',2030);
CREATE TABLE var_flow (id BIGINT, from_asset VARCHAR, to_asset VARCHAR, milestone_year INTEGER, rep_period INTEGER, time_block_start INTEGER, time_block_end INTEGER, capacity_coefficient DOUBLE);
INSERT INTO var_flow VALUES
  (1,'a','demand',2030,1,1,2,1.0), (2,'a','co2',2030,1,1,2,0.0),
  (3,'a','other',2030,1,2,3,2.0), (4,'b','demand',2030,1,1,2,1.0);
