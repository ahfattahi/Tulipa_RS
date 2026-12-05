using TulipaEnergyModel, DuckDB, JuMP, Test
const TEM = TulipaEnergyModel
connection = DuckDB.DB()
DuckDB.query(connection, """
    CREATE TABLE var_assets_investment (id INTEGER, asset VARCHAR, milestone_year INTEGER);
    INSERT INTO var_assets_investment VALUES (1, 'a', 2030);
    CREATE TABLE var_assets_investment_energy AS SELECT * FROM var_assets_investment;
    CREATE TABLE var_flows_investment (id INTEGER, from_asset VARCHAR, to_asset VARCHAR, milestone_year INTEGER);
    INSERT INTO var_flows_investment VALUES (1, 'a', 'b', 2030);
    CREATE TABLE t_objective_assets (asset VARCHAR, milestone_year INTEGER, weight_for_asset_investment_discount DOUBLE, investment_cost DOUBLE, capacity DOUBLE, weight_for_asset_investment_energy_discount DOUBLE, investment_cost_storage_energy DOUBLE, capacity_storage_energy DOUBLE);
    INSERT INTO t_objective_assets VALUES ('a', 2030, 0.8, 10, 4, 0.9, 20, 2);
    CREATE TABLE t_objective_flows (from_asset VARCHAR, to_asset VARCHAR, milestone_year INTEGER, weight_for_flow_investment_discount DOUBLE, investment_cost DOUBLE, capacity DOUBLE);
    INSERT INTO t_objective_flows VALUES ('a', 'b', 2030, 0.7, 30, 5);
    CREATE TABLE obj_breakdown (name VARCHAR, value DOUBLE);
""")
model = Model()
@variable(model, vars[1:3])
variables = Dict(name => TEM.TulipaVariable(connection, "var_$name") for name in
    (:assets_investment, :flows_investment, :assets_investment_energy))
for (i, key) in enumerate((:assets_investment, :flows_investment, :assets_investment_energy))
    variables[key].container = [vars[i]]
end
objective = AffExpr(0.0)
TEM._add_assets_investment_cost!(connection, model, variables, objective)
TEM._add_flows_investment_cost!(connection, model, variables, objective)
TEM._add_storage_assets_energy_investment_cost!(connection, model, variables, objective)
@test all(isapprox(coefficient(objective, vars[i]), value; atol=1e-12) for (i, value) in enumerate([32.0, 105.0, 36.0]))
println("Investment costs match the Rust reference")
