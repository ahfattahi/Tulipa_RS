using TulipaEnergyModel, TulipaIO, DuckDB, JSON3
root = joinpath(@__DIR__, "..", "fixtures")
cases = JSON3.read(read(joinpath(root, "validation-cases.json"), String))
results = Dict{String,Vector{String}}()
for case in cases
    connection = DuckDB.DB()
    TulipaIO.read_csv_folder(connection, joinpath(root, case.fixture))
    TulipaEnergyModel.populate_with_defaults!(connection)
    TulipaEnergyModel.EnergyProblem(connection; show_log = :none)
    DuckDB.query(connection, String(case.sql))
    try
        TulipaEnergyModel.validate_data!(connection)
        error("Expected validation to reject $(case.id)")
    catch exception
        exception isa TulipaEnergyModel.DataValidationException || rethrow()
        results[case.id] = sort(exception.error_messages)
    end
end
write(joinpath(root, "validation-reference.json"), JSON3.write(results) * "\n")
