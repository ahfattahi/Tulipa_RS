using TulipaEnergyModel, DuckDB, JuMP, Test

const TEM = TulipaEnergyModel
connection = DuckDB.DB()
DuckDB.query(connection, """
    CREATE TABLE var_units_on (id INTEGER, asset VARCHAR, milestone_year INTEGER, rep_period INTEGER, time_block_start INTEGER, time_block_end INTEGER, unit_commitment_integer BOOLEAN);
    INSERT INTO var_units_on VALUES (1, 'a', 2030, 1, 1, 2, true), (2, 'b', 2030, 1, 3, 4, false);
    CREATE TABLE var_start_up AS SELECT * FROM var_units_on WHERE id = 1;
    CREATE TABLE var_shut_down AS SELECT * FROM var_units_on WHERE id = 1;
    CREATE TABLE var_electricity_angle AS SELECT id, asset, milestone_year, rep_period, time_block_start, time_block_end FROM var_units_on WHERE id = 1;
""")
variables = Dict(name => TEM.TulipaVariable(connection, "var_$name") for name in
    (:units_on, :start_up, :shut_down, :electricity_angle))
model = Model()
TEM.add_unit_commitment_variables!(model, variables)
TEM.add_start_up_and_shut_down_variables!(model, variables)
TEM.add_power_flow_variables!(model, variables)
on = variables[:units_on].container
@test (name(on[1]), lower_bound(on[1]), is_integer(on[1])) == ("units_on[a,2030,1,1:2]", 0.0, true)
@test (name(on[2]), is_integer(on[2])) == ("units_on[b,2030,1,3:4]", false)
@test name(only(variables[:start_up].container)) == "start_up[a,2030,1,1:2]"
@test name(only(variables[:shut_down].container)) == "shut_down[a,2030,1,1:2]"
angle = only(variables[:electricity_angle].container)
@test name(angle) == "electricity_angle[a,2030,1,1:2]"
@test !has_lower_bound(angle) && !has_upper_bound(angle)
println("Commitment and angle variables match the Rust reference")
