# Generates reference outputs of TulipaClustering.jl 0.5.3 for the Rust port.
#
# Usage (from this directory), with an environment containing TulipaClustering 0.5.3,
# DuckDB, DataFrames, CSV and Distances:
#
#     julia --project=<env> generate_fixtures.jl
#
# Inputs are in `inputs/` (see make_inputs.py); outputs are written to `fixtures/<case>/`.
# Every case must be mirrored in `tests/julia_reference.rs`.

using TulipaClustering
using DuckDB
using DataFrames
using CSV
using Distances

@assert pkgversion(TulipaClustering) == v"0.5.3" "TulipaClustering 0.5.3 is required"

const HERE = @__DIR__
input(name) = joinpath(HERE, "inputs", name)

function load_profiles(connection, file)
    path = replace(input(file), "\\" => "/")
    DuckDB.query(connection, "CREATE TABLE profiles AS SELECT * FROM read_csv('$path')")
end

function write_outputs(connection, case)
    dir = joinpath(HERE, "fixtures", case)
    mkpath(dir)
    types = DataFrame(table = String[], column = String[], type = String[])
    for table in
        ("profiles_rep_periods", "rep_periods_mapping", "rep_periods_data", "timeframe_data")
        df = DataFrame(DuckDB.query(connection, "SELECT * FROM $table"))
        CSV.write(joinpath(dir, "$table.csv"), df)
        for row in DuckDB.query(connection, "DESCRIBE $table")
            push!(types, (table, row.column_name, row.column_type))
        end
    end
    CSV.write(joinpath(dir, "types.csv"), types)
end

function run_case(case; file, period_duration, num_rps, initial_representatives = nothing, kwargs...)
    connection = DBInterface.connect(DuckDB.DB)
    load_profiles(connection, file)
    init = if initial_representatives === nothing
        DataFrame()
    else
        CSV.read(input(initial_representatives), DataFrame; stringtype = String)
    end
    cluster!(connection, period_duration, num_rps; initial_representatives = init, kwargs...)
    write_outputs(connection, case)
    println("wrote ", case)
end

run_case(
    "kmedoids_euclidean_init";
    file = "eu_subset.csv",
    period_duration = 24,
    num_rps = 4,
    method = :k_medoids,
    distance = Euclidean(),
    weight_type = :dirac,
    clustering_kwargs = Dict(:init => [1, 4, 7]),
)

run_case(
    "kmedoids_cosine_drop_incomplete";
    file = "eu_subset.csv",
    period_duration = 24,
    num_rps = 3,
    drop_incomplete_last_period = true,
    method = :k_medoids,
    distance = CosineDist(),
    weight_type = :dirac,
    clustering_kwargs = Dict(:init => [2, 5, 9]),
)

run_case(
    "kmedoids_initial_representatives";
    file = "eu_subset.csv",
    period_duration = 24,
    num_rps = 5,
    method = :k_medoids,
    distance = Euclidean(),
    weight_type = :dirac,
    initial_representatives = "eu_subset_initial_representatives.csv",
    clustering_kwargs = Dict(:init => [3, 6]),
)

for (case, distance) in
    (("crossby_scenario_euclidean", Euclidean()), ("crossby_scenario_cosine", CosineDist()))
    run_case(
        case;
        file = "eu_scenarios.csv",
        period_duration = 24,
        num_rps = 5,
        method = :k_medoids,
        distance,
        weight_type = :dirac,
        layout = ProfilesTableLayout(; year = :milestone_year, cols_to_crossby = [:scenario]),
        initial_representatives = "eu_scenarios_initial_representatives.csv",
        clustering_kwargs = Dict(:init => [1, 8, 15]),
    )
end

run_case(
    "kmeans_kmcen";
    file = "eu_subset.csv",
    period_duration = 24,
    num_rps = 3,
    drop_incomplete_last_period = true,
    method = :k_means,
    distance = SqEuclidean(),
    weight_type = :dirac,
    clustering_kwargs = Dict(:init => :kmcen),
)

run_case(
    "convex_hull_convex";
    file = "eu_subset.csv",
    period_duration = 24,
    num_rps = 4,
    method = :convex_hull,
    distance = Euclidean(),
    weight_type = :convex,
)

run_case(
    "convex_hull_with_null_conical_init";
    file = "eu_subset.csv",
    period_duration = 24,
    num_rps = 5,
    method = :convex_hull_with_null,
    distance = Euclidean(),
    weight_type = :conical,
    initial_representatives = "eu_subset_initial_representatives.csv",
)

run_case(
    "conical_hull_conical_bounded";
    file = "eu_subset.csv",
    period_duration = 24,
    num_rps = 3,
    drop_incomplete_last_period = true,
    method = :conical_hull,
    distance = CosineDist(),
    weight_type = :conical_bounded,
)
