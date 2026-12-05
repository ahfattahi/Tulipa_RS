using TulipaEnergyModel, TulipaIO, DuckDB, Test

length(ARGS) == 1 || error("Usage: partitions.jl <Tiny fixture directory>")
connection = DuckDB.DB()
TulipaIO.read_csv_folder(connection, ARGS[1]; schemas = TulipaEnergyModel.schema_per_table_name)
TulipaEnergyModel.populate_with_defaults!(connection)
for table in ("assets_rep_periods_partitions", "flows_rep_periods_partitions", "assets_timeframe_partitions")
    TulipaEnergyModel._create_empty_unless_exists(connection, table)
end
DuckDB.query(connection, """
    UPDATE asset SET use_inter_period_constraints = true WHERE asset = 'ccgt';
    INSERT INTO assets_rep_periods_partitions (asset, milestone_year, rep_period, specification, partition)
        VALUES ('ccgt', 2030, 1, 'explicit', '2;3;19');
    INSERT INTO flows_rep_periods_partitions (from_asset, to_asset, milestone_year, rep_period, specification, partition)
        VALUES ('ccgt', 'demand', 2030, 1, 'math', '2x3+3x6');
    INSERT INTO assets_timeframe_partitions (asset, milestone_year, specification, partition)
        VALUES ('ccgt', 2030, 'uniform', '100');
    INSERT INTO rep_periods_mapping SELECT * REPLACE (2 AS scenario) FROM rep_periods_mapping WHERE scenario = 1;
""")
TulipaEnergyModel.create_unrolled_partition_tables!(connection)
function blocks(query)
    [(Int(row.s), Int(row.e)) for row in DuckDB.query(connection, query)]
end
@test blocks("SELECT time_block_start AS s, time_block_end AS e FROM asset_time_resolution_rep_period WHERE asset = 'ccgt' AND rep_period = 1 ORDER BY s") == [(1, 2), (3, 5), (6, 24)]
@test blocks("SELECT time_block_start AS s, time_block_end AS e FROM flow_time_resolution_rep_period WHERE from_asset = 'ccgt' AND to_asset = 'demand' AND rep_period = 1 ORDER BY s") == [(1, 3), (4, 6), (7, 12), (13, 18), (19, 24)]
for scenario in (1, 2)
    @test blocks("SELECT period_block_start AS s, period_block_end AS e FROM asset_time_resolution_inter_period WHERE asset = 'ccgt' AND scenario = $scenario ORDER BY s") == [(1, 100), (101, 200), (201, 300)]
end
@test only(DuckDB.query(connection, "SELECT count(*) AS n FROM asset_time_resolution_rep_period")).n == 411
@test only(DuckDB.query(connection, "SELECT count(*) AS n FROM flow_time_resolution_rep_period")).n == 341
connection = DuckDB.DB()
DuckDB.query(connection, """
    CREATE TABLE merged_all_flows
        (asset VARCHAR, milestone_year INTEGER, rep_period INTEGER, time_block_start INTEGER, time_block_end INTEGER);
    INSERT INTO merged_all_flows VALUES
        ('example', 2030, 1, 1, 3), ('example', 2030, 1, 1, 2),
        ('example', 2030, 1, 3, 7), ('example', 2030, 1, 4, 6),
        ('example', 2030, 1, 7, 9), ('example', 2030, 1, 8, 8),
        ('example', 2030, 1, 9, 11), ('example', 2030, 1, 10, 12),
        ('example', 2030, 1, 12, 12), ('other', 2030, 1, 1, 12);
    CREATE TABLE rep_periods_data (milestone_year INTEGER, rep_period INTEGER, num_timesteps INTEGER);
    INSERT INTO rep_periods_data VALUES (2030, 1, 12);
    CREATE TABLE merged_flows_relationship AS SELECT * FROM merged_all_flows WHERE false;
    CREATE TABLE merged_flows_conversion_balance AS SELECT * FROM merged_all_flows WHERE false;
    CREATE TABLE merged_storage_balance AS SELECT * FROM merged_all_flows WHERE false;
    CREATE TABLE merged_in_flows AS SELECT * FROM merged_all_flows WHERE false;
    CREATE TABLE merged_out_flows AS SELECT * FROM merged_all_flows WHERE false;
    CREATE TABLE merged_assets_and_out_flows AS SELECT * FROM merged_all_flows WHERE false;
    CREATE TABLE merged_flows_and_connecting_assets AS SELECT * FROM merged_all_flows WHERE false;
""")
TulipaEnergyModel.create_lowest_resolution_table!(connection)
TulipaEnergyModel.create_highest_resolution_table!(connection)
@test blocks("SELECT time_block_start AS s, time_block_end AS e FROM t_lowest_all_flows WHERE asset = 'example' ORDER BY s") == [(1, 3), (4, 7), (8, 9), (10, 12)]
@test blocks("SELECT time_block_start AS s, time_block_end AS e FROM t_highest_all_flows WHERE asset = 'example' ORDER BY s") == [(1, 2), (3, 3), (4, 6), (7, 7), (8, 8), (9, 9), (10, 11), (12, 12)]
@test blocks("SELECT time_block_start AS s, time_block_end AS e FROM t_lowest_all_flows WHERE asset = 'other' ORDER BY s") == [(1, 12)]
println("Tiny partition reference passed")
