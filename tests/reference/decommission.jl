using TulipaEnergyModel, DuckDB, JuMP, Test
const TEM = TulipaEnergyModel
connection = DuckDB.DB()
DuckDB.query(connection, """
    CREATE TABLE var_assets_decommission (id INTEGER, asset VARCHAR, milestone_year INTEGER, commission_year INTEGER, investment_integer BOOLEAN);
    INSERT INTO var_assets_decommission VALUES (1, 'wind', 2040, 2030, true);
    CREATE TABLE var_flows_decommission (id INTEGER, from_asset VARCHAR, to_asset VARCHAR, milestone_year INTEGER, commission_year INTEGER, investment_integer BOOLEAN);
    INSERT INTO var_flows_decommission VALUES (1, 'source', 'sink', 2040, 2030, false);
    CREATE TABLE var_assets_decommission_energy (id INTEGER, asset VARCHAR, milestone_year INTEGER, commission_year INTEGER, investment_integer_storage_energy BOOLEAN);
    INSERT INTO var_assets_decommission_energy VALUES (1, 'battery', 2040, 2030, true);
""")
variables = Dict(name => TEM.TulipaVariable(connection, "var_$name") for name in
    (:assets_decommission, :flows_decommission, :assets_decommission_energy))
model = Model()
TEM.add_decommission_variables!(model, variables)
for (key, expected_name, integer) in (
    (:assets_decommission, "assets_decommission[wind,2040,2030]", true),
    (:flows_decommission, "flows_decommission[(\"source\", \"sink\"),2040,2030]", false),
    (:assets_decommission_energy, "assets_decommission_energy[battery,2040,2030]", true),
)
    v = only(variables[key].container)
    @test name(v) == expected_name
    @test lower_bound(v) == 0.0 && !has_upper_bound(v) && is_integer(v) == integer
end
println("Decommission variables match the Rust reference")
