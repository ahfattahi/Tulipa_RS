using TulipaEnergyModel, TulipaIO, DuckDB, JuMP, Test

const TEM = TulipaEnergyModel
length(ARGS) == 1 || error("Usage: tiny-indices.jl <Tiny fixture directory>")
connection = DuckDB.DB()
TulipaIO.read_csv_folder(connection, ARGS[1]; schemas = TEM.schema_per_table_name)
TEM.populate_with_defaults!(connection)
TEM.create_internal_tables!(connection)
variables = TEM.compute_variables_indices(connection)
constraints = TEM.compute_constraints_indices(connection)
@test constraints[:balance_consumer].num_rows == 72
model = Model()
TEM.add_flow_variables!(connection, model, variables)
TEM.add_investment_variables!(model, variables)
@test length(variables[:flow].container) == 360
@test length(variables[:flows_investment].container) == 0
@test length(variables[:assets_investment].container) == 4
@test length(variables[:assets_investment_energy].container) == 0
actual = sort([(name(v), lower_bound(v), has_upper_bound(v) ? upper_bound(v) : Inf, is_integer(v))
               for v in variables[:assets_investment].container])
@test actual == [
    ("assets_investment[2030,ccgt]", 0.0, 25.0, true),
    ("assets_investment[2030,ocgt]", 0.0, Inf, true),
    ("assets_investment[2030,solar]", 0.0, Inf, true),
    ("assets_investment[2030,wind]", 0.0, Inf, true),
]
println("Tiny variable indices match the Rust reference fixture")

problem = TEM.EnergyProblem(connection; show_log = :none)
TEM.create_model!(problem; enable_names = true, show_log = :none)
@test num_variables(problem.model) == 364
balance = constraint_by_name(problem.model, "consumer_balance[demand,2030,1,1:1]")
balance_object = constraint_object(balance)
@test abs(balance_object.set.value - 949.999999755) < 1e-8
@test length(balance_object.func.terms) == 5
@test all(value == 1.0 for value in values(balance_object.func.terms))
println("Tiny consumer balance matches the Rust reference fixture")
