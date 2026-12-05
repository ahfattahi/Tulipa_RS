using TulipaEnergyModel, DuckDB, JuMP, Test
const TEM = TulipaEnergyModel
connection = DuckDB.DB()
DuckDB.query(connection, """
    CREATE TABLE var_storage_level_intra_rep_period (id INTEGER, asset VARCHAR, milestone_year INTEGER, rep_period INTEGER, time_block_start INTEGER, time_block_end INTEGER);
    INSERT INTO var_storage_level_intra_rep_period VALUES (1, 'battery', 2030, 2, 1, 3);
    CREATE TABLE var_accumulated_storage_level_intra_rep_period AS SELECT * FROM var_storage_level_intra_rep_period;
    CREATE TABLE var_storage_level_inter_period (id INTEGER, asset VARCHAR, milestone_year INTEGER, scenario INTEGER, period_block_start INTEGER, period_block_end INTEGER);
    INSERT INTO var_storage_level_inter_period VALUES (1, 'battery', 2030, 3, 10, 20);
    CREATE TABLE var_max_storage_level_increase_intra_rep_period (id INTEGER, asset VARCHAR, milestone_year INTEGER, rep_period INTEGER);
    INSERT INTO var_max_storage_level_increase_intra_rep_period VALUES (1, 'battery', 2030, 2);
    CREATE TABLE var_max_storage_level_decrease_intra_rep_period AS SELECT * FROM var_max_storage_level_increase_intra_rep_period;
    CREATE TABLE var_is_charging (id INTEGER, asset VARCHAR, milestone_year INTEGER, rep_period INTEGER, time_block_start INTEGER, time_block_end INTEGER, use_binary_storage_method VARCHAR);
    INSERT INTO var_is_charging VALUES (1, 'battery', 2030, 2, 1, 3, 'binary'), (2, 'other', 2030, 2, 1, 3, 'relaxed_binary');
""")
keys = (:storage_level_intra_rep_period, :storage_level_inter_period,
        :accumulated_storage_level_intra_rep_period, :max_storage_level_increase_intra_rep_period,
        :max_storage_level_decrease_intra_rep_period, :is_charging)
variables = Dict(key => TEM.TulipaVariable(connection, "var_$key") for key in keys)
model = Model()
TEM.add_storage_variables!(connection, model, variables)
cases = [
    (:storage_level_intra_rep_period, "storage_level_intra_rep_period[battery,2030,2,1:3]", true),
    (:storage_level_inter_period, "storage_level_inter_period[battery,2030,3,10:20]", true),
    (:accumulated_storage_level_intra_rep_period, "accumulated_storage_level_intra_rep_period[battery,2030,2,1:3]", false),
    (:max_storage_level_increase_intra_rep_period, "max_storage_level_increase_intra_rep_period[battery,2030,2]", true),
    (:max_storage_level_decrease_intra_rep_period, "max_storage_level_decrease_intra_rep_period[battery,2030,2]", true),
]
for (key, expected_name, lower_bounded) in cases
    variable = only(variables[key].container)
    @test name(variable) == expected_name
    @test has_lower_bound(variable) == lower_bounded && !has_upper_bound(variable)
end
charging = variables[:is_charging].container
@test name.(charging) == ["is_charging[battery,2030,2,1:3]", "is_charging[other,2030,2,1:3]"]
@test is_binary(charging[1]) && !is_binary(charging[2])
@test all(lower_bound(v) == 0.0 && upper_bound(v) == 1.0 for v in charging)
println("Storage variables match the Rust reference")
