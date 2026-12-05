using TulipaEnergyModel, TulipaIO, DuckDB, JuMP, Test
length(ARGS) == 1 || error("Usage: tiny-capacity.jl <Tiny fixture directory>")
connection = DuckDB.DB()
TulipaIO.read_csv_folder(connection, ARGS[1]; schemas = TulipaEnergyModel.schema_per_table_name)
problem = TulipaEnergyModel.EnergyProblem(connection; show_log = :none)
TulipaEnergyModel.create_model!(problem; enable_names = true, show_log = :none)
model = problem.model
rows = model[:max_output_flows_limit_aggregated_vintage_method]
@test length(rows) == 360
for (asset, expected_upper, expected_terms) in (
    ("ccgt", 0.0, Dict("flow[(ccgt,demand),2030,1,1:1]" => 1.0, "assets_investment[2030,ccgt]" => -400.0)),
    ("solar", 0.0, Dict("flow[(solar,demand),2030,1,1:1]" => 1.0)),
    ("ens", 1115.0, Dict("flow[(ens,demand),2030,1,1:1]" => 1.0)),
)
    row = only(filter(r -> name(r) == "max_output_flows_limit_aggregated_vintage_method[$asset,2030,1,1:1]", rows))
    object = constraint_object(row)
    @test object.set.upper ≈ expected_upper
    @test Dict(name(v) => c for (c,v) in linear_terms(object.func)) == expected_terms
end
println("Tiny capacity constraints match the Rust reference")
