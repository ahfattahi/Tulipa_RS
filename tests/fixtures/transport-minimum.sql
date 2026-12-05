CREATE TABLE asset (asset VARCHAR, type VARCHAR);
INSERT INTO asset VALUES ('a','producer'), ('b','conversion'), ('c','producer');
CREATE TABLE rep_periods_data (milestone_year INTEGER, rep_period INTEGER, resolution DOUBLE);
INSERT INTO rep_periods_data VALUES (2030,1,1.0);
CREATE TABLE cons_min_outgoing_flow_for_transport_flows_without_unit_commitment (id BIGINT, asset VARCHAR, milestone_year INTEGER, rep_period INTEGER, time_block_start INTEGER, time_block_end INTEGER);
INSERT INTO cons_min_outgoing_flow_for_transport_flows_without_unit_commitment VALUES (1,'a',2030,1,1,2);
CREATE TABLE cons_min_incoming_flow_for_transport_flows AS SELECT 1::BIGINT AS id, 'b'::VARCHAR AS asset, 2030::INTEGER AS milestone_year, 1::INTEGER AS rep_period, 1::INTEGER AS time_block_start, 2::INTEGER AS time_block_end;
CREATE TABLE cons_min_outgoing_flow_for_transport_vintage_flows AS SELECT 1::BIGINT AS id, 'c'::VARCHAR AS asset, 2030::INTEGER AS milestone_year, 2030::INTEGER AS commission_year, 1::INTEGER AS rep_period, 1::INTEGER AS time_block_start, 2::INTEGER AS time_block_end;
CREATE TABLE var_flow (id BIGINT, from_asset VARCHAR, to_asset VARCHAR, milestone_year INTEGER, rep_period INTEGER, time_block_start INTEGER, time_block_end INTEGER, capacity_coefficient DOUBLE, conversion_coefficient DOUBLE, storage_coefficient DOUBLE);
INSERT INTO var_flow VALUES
  (1,'a','b',2030,1,1,2,1.0,1.0,1.0),
  (2,'a','x',2030,1,2,3,0.5,1.0,1.0),
  (3,'x','b',2030,1,1,1,2.0,1.0,1.0);
CREATE TABLE var_vintage_flow AS
  SELECT 1::BIGINT AS id, 'c'::VARCHAR AS from_asset, 'x'::VARCHAR AS to_asset, 2030::INTEGER AS milestone_year, 2030::INTEGER AS commission_year, 1::INTEGER AS rep_period, 1::INTEGER AS time_block_start, 2::INTEGER AS time_block_end, 1.0::DOUBLE AS capacity_coefficient, 1.0::DOUBLE AS conversion_coefficient, 1.0::DOUBLE AS storage_coefficient
  UNION ALL
  SELECT 2, 'c', 'x', 2030, 2020, 1, 1, 2, 1.0, 1.0, 1.0;
