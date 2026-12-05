CREATE TABLE asset (asset VARCHAR);
INSERT INTO asset VALUES ('a');
CREATE TABLE cons_unit_commitment_logic (id BIGINT, asset VARCHAR, milestone_year INTEGER, rep_period INTEGER, time_block_start INTEGER, time_block_end INTEGER);
INSERT INTO cons_unit_commitment_logic VALUES (1, 'a', 2030, 1, 1, 1), (2, 'a', 2030, 1, 2, 3);
CREATE TABLE var_units_on AS SELECT * FROM cons_unit_commitment_logic;
CREATE TABLE var_start_up AS SELECT * FROM cons_unit_commitment_logic;
CREATE TABLE var_shut_down AS SELECT * FROM cons_unit_commitment_logic;
