using TulipaEnergyModel, DuckDB, JuMP, Test

const TEM = TulipaEnergyModel
connection = DuckDB.DB()
DuckDB.query(connection, """
    CREATE TABLE var_flows_investment
        (id INTEGER, from_asset VARCHAR, to_asset VARCHAR, milestone_year INTEGER,
         investment_integer BOOLEAN, capacity DOUBLE, investment_min_limit DOUBLE, investment_max_limit DOUBLE);
    INSERT INTO var_flows_investment VALUES (1, 'source', 'sink', 2030, true, 10, 25, 45);
    CREATE TABLE var_assets_investment
        (id INTEGER, asset VARCHAR, milestone_year INTEGER, investment_integer BOOLEAN, capacity DOUBLE,
         investment_min_limit DOUBLE, investment_max_limit DOUBLE);
    INSERT INTO var_assets_investment VALUES
        (1, 'wind', 2030, false, 8, 3, 10), (2, 'solar', 2030, true, 0, 7, 9);
    CREATE TABLE var_assets_investment_energy
        (id INTEGER, asset VARCHAR, milestone_year INTEGER, investment_integer_storage_energy BOOLEAN,
         capacity_storage_energy DOUBLE, investment_min_limit_storage_energy DOUBLE, investment_max_limit_storage_energy DOUBLE);
    INSERT INTO var_assets_investment_energy VALUES (1, 'battery', 2040, false, 4, NULL, NULL);
""")
model = Model()
variables = Dict(name => TEM.TulipaVariable(connection, "var_$name") for name in
    (:flows_investment, :assets_investment, :assets_investment_energy))
TEM.add_investment_variables!(model, variables)
flow = variables[:flows_investment].container[1]
wind, solar = variables[:assets_investment].container
battery = only(variables[:assets_investment_energy].container)
@test (lower_bound(flow), upper_bound(flow), is_integer(flow)) == (3, 4, true)
@test (lower_bound(wind), upper_bound(wind), is_integer(wind)) == (0.375, 1.25, false)
@test lower_bound(solar) == 0 && !has_upper_bound(solar) && is_integer(solar)
@test lower_bound(battery) == 0 && !has_upper_bound(battery)
println("Investment names: ", join(name.([flow, wind, solar, battery]), " | "))
