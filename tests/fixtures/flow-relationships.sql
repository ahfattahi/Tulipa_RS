CREATE TABLE cons_flows_relationships (id BIGINT, asset VARCHAR, milestone_year INTEGER, rep_period INTEGER, time_block_start INTEGER, time_block_end INTEGER, sense VARCHAR, constant DOUBLE, ratio DOUBLE, flow_1_from_asset VARCHAR, flow_1_to_asset VARCHAR, flow_2_from_asset VARCHAR, flow_2_to_asset VARCHAR);
INSERT INTO cons_flows_relationships VALUES (1, 'a', 2030, 1, 2, 4, '>=', 7, 0.5, 'a', 'b', 'a', 'c');
CREATE TABLE var_flow (id BIGINT, from_asset VARCHAR, to_asset VARCHAR, milestone_year INTEGER, rep_period INTEGER, time_block_start INTEGER, time_block_end INTEGER);
INSERT INTO var_flow VALUES (1, 'a', 'b', 2030, 1, 1, 2), (2, 'a', 'b', 2030, 1, 3, 5), (3, 'a', 'c', 2030, 1, 1, 5);
