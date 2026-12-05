using TulipaEnergyModel, TulipaIO, DuckDB, Test
const TEM = TulipaEnergyModel
length(ARGS) == 1 || error("Usage: objective-discounts.jl <Tiny fixture directory>")
connection = DuckDB.DB()
TulipaIO.read_csv_folder(connection, ARGS[1]; schemas = TEM.schema_per_table_name)
TEM.populate_with_defaults!(connection)
DuckDB.query(connection, """
    INSERT INTO asset_milestone SELECT * REPLACE (2035 AS milestone_year) FROM asset_milestone WHERE asset = 'ccgt';
    INSERT INTO asset_commission SELECT * REPLACE (2035 AS commission_year) FROM asset_commission WHERE asset = 'ccgt';
    CREATE TABLE var_vintage_flow (from_asset VARCHAR, to_asset VARCHAR, milestone_year INTEGER, commission_year INTEGER);
""")
TEM.prepare_objective_tables!(connection, (social_rate = 0.05, discount_year = 2030, end_of_horizon = 2035))
rows = collect(DuckDB.query(connection, """
    SELECT milestone_year, weight_for_asset_investment_discount, weight_for_operation_discounts
    FROM t_objective_assets WHERE asset = 'ccgt' ORDER BY milestone_year
"""))
@test [r.milestone_year for r in rows] == [2030, 2035]
@test isapprox(rows[1].weight_for_asset_investment_discount, 1.05; atol = 1e-12)
@test isapprox(rows[1].weight_for_operation_discounts, 4.54595050416236; atol = 1e-12)
@test isapprox(rows[2].weight_for_asset_investment_discount, 0.822702474791882; atol = 1e-12)
@test isapprox(rows[2].weight_for_operation_discounts, 0.783526166468459; atol = 1e-12)
@test isapprox(only(DuckDB.query(connection, "SELECT total_variable_cost FROM t_objective_flows WHERE from_asset = 'ccgt'")).total_variable_cost, 0.05; atol = 1e-12)
println("Objective discount coefficients match the Rust reference")
