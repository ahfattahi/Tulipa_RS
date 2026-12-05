CREATE TABLE cons_vintage_flow_sum_compact_efficiencies_vintage_method (id BIGINT, from_asset VARCHAR, to_asset VARCHAR, milestone_year INTEGER, rep_period INTEGER, time_block_start INTEGER, time_block_end INTEGER);
INSERT INTO cons_vintage_flow_sum_compact_efficiencies_vintage_method VALUES (1, 'a', 'b', 2030, 1, 1, 2);
CREATE TABLE var_flow AS SELECT * FROM cons_vintage_flow_sum_compact_efficiencies_vintage_method;
CREATE TABLE var_vintage_flow AS SELECT * FROM cons_vintage_flow_sum_compact_efficiencies_vintage_method;
INSERT INTO var_vintage_flow VALUES (2, 'a', 'b', 2030, 1, 1, 2);
