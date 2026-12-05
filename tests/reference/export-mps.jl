using TulipaEnergyModel, TulipaIO, DuckDB, JuMP

if length(ARGS) != 2
    error("Usage: export-mps.jl <input-folder> <output.mps>")
end

connection = DuckDB.DB()
TulipaIO.read_csv_folder(
    connection,
    ARGS[1];
    schemas = TulipaEnergyModel.schema_per_table_name,
)
problem = TulipaEnergyModel.EnergyProblem(connection; show_log = :none)
TulipaEnergyModel.create_model!(problem; enable_names = true, show_log = :none)
JuMP.write_to_file(problem.model, ARGS[2])
println("Exported $(JuMP.num_variables(problem.model)) variables to $(ARGS[2])")
