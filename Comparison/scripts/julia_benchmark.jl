# Use run_benchmarks.py to include process startup before this script executes.
script_started_unix = time()
process_start = time_ns()
# Track JIT compilation time so each phase can be split into compilation and execution.
Base.cumulative_compile_timing(true)
compile_ns() = Base.cumulative_compile_time_ns()[1]
using_compile_start = compile_ns()
solve_gurobi_requested = "--solve-gurobi" in ARGS
using TulipaEnergyModel, TulipaIO, DuckDB, JuMP, HiGHS, JSON3
if solve_gurobi_requested
    using Gurobi
end
const TEM = TulipaEnergyModel
const using_seconds = (time_ns() - process_start) / 1e9
const using_compile_seconds = (compile_ns() - using_compile_start) / 1e9

function option(name, default)
    index = findfirst(==(name), ARGS)
    index === nothing && return default
    index < length(ARGS) || error("$name needs a value")
    return ARGS[index + 1]
end

isempty(ARGS) && error(
    "usage: julia_benchmark.jl <input folder> [--repeat N] [--warmup folder] [--solve-highs] " *
    "[--solve-gurobi <output folder>] [--gurobi-threads N] [--gurobi-log <log file>]",
)
folder = ARGS[1]
repeat = parse(Int, option("--repeat", "1"))
repeat > 0 || error("--repeat must be positive")
warmup = option("--warmup", nothing)
solve_highs = "--solve-highs" in ARGS
solve_gurobi = option("--solve-gurobi", nothing)
gurobi_threads = parse(Int, option("--gurobi-threads", "8"))
gurobi_log = option("--gurobi-log", nothing)
solve_gurobi === nothing || solve_gurobi_requested || error("--solve-gurobi needs a value")

function timed!(work, phases, name)
    compile_start = compile_ns()
    start = time_ns()
    result = work()
    phases[name] = (time_ns() - start) / 1e9
    phases["jit/" * name] = (compile_ns() - compile_start) / 1e9
    return result
end

function gurobi_optimizer(phases)
    solve_gurobi === nothing && return HiGHS.Optimizer, TEM.default_parameters(HiGHS.Optimizer)
    environment = timed!(() -> Gurobi.Env(; output_flag = 0), phases, "gurobi_environment")
    parameters = Dict{String, Any}(
        "Method" => 2,
        "Crossover" => 0,
        "Threads" => gurobi_threads,
        "LogToConsole" => 0,
    )
    if gurobi_log !== nothing
        mkpath(dirname(gurobi_log))
        parameters["LogFile"] = gurobi_log
    end
    return () -> Gurobi.Optimizer(environment), parameters
end

function run_once(folder)
    phases = Dict{String, Float64}()
    connection = DBInterface.connect(DuckDB.DB)
    DBInterface.execute(connection, "SET threads=1")
    compile_start = compile_ns()
    load_seconds = @elapsed TulipaIO.read_csv_folder(connection, folder)
    phases["jit/load"] = (compile_ns() - compile_start) / 1e9
    timed!(phases, "defaults") do
        TEM.populate_with_defaults!(connection)
    end
    timed!(phases, "optional_tables_and_scenarios") do
        for table in TEM.tables_allowed_to_be_missing
            TEM._create_empty_unless_exists(connection, table)
        end
        TEM._calculate_stochastic_scenario_probabilities(connection)
    end
    timed!(() -> TEM.validate_data!(connection), phases, "validation")
    timed!(() -> TEM.create_unrolled_partition_tables!(connection), phases, "partitions")
    timed!(() -> TEM.create_merged_tables!(connection), phases, "merged_tables")
    timed!(() -> TEM.create_lowest_resolution_table!(connection), phases, "lowest_resolution")
    timed!(() -> TEM.create_highest_resolution_table!(connection), phases, "highest_resolution")
    variables = timed!(() -> TEM.compute_variables_indices(connection), phases, "variable_indices")
    constraints = timed!(() -> TEM.compute_constraints_indices(connection), phases, "constraint_indices")
    profiles = timed!(() -> TEM.prepare_profiles_structure(connection), phases, "profiles")
    optimizer, optimizer_parameters = gurobi_optimizer(phases)
    model, _ = timed!(phases, "model_assembly") do
        TEM.create_model(
            connection,
            variables,
            constraints,
            profiles;
            optimizer,
            optimizer_parameters,
            show_log = :none,
        )
    end
    return connection, model, load_seconds, phases, variables, constraints
end

warmup_seconds = 0.0
if warmup !== nothing
    global warmup_seconds = @elapsed run_once(warmup)
end
load_seconds = Float64[]
phase_seconds = Dict{String, Float64}[]
connection, model, variables, constraints = nothing, nothing, nothing, nothing
for _ in 1:repeat
    global connection, model = nothing, nothing
    GC.gc()
    c, m, l, phases, v, cs = run_once(folder)
    global connection, model, variables, constraints = c, m, v, cs
    push!(load_seconds, l)
    push!(phase_seconds, phases)
end
peak_after_build = Sys.maxrss()
audit_compile_start = compile_ns()
audit_start = time_ns()
n_variables = num_variables(model)
n_integer = count(v -> is_integer(v) || is_binary(v), all_variables(model))
n_constraints, n_nonzeros = 0, 0
for (F, S) in list_of_constraint_types(model)
    F == AffExpr || continue
    for constraint in all_constraints(model, F, S)
        global n_constraints += 1
        global n_nonzeros += count(!iszero, (c for (c, _) in linear_terms(constraint_object(constraint).func)))
    end
end
result = Dict(
    "implementation" => "julia",
    "input" => folder,
    "repeat" => repeat,
    "script_started_unix" => script_started_unix,
    "using_seconds" => using_seconds,
    "warmup_seconds" => warmup_seconds,
    "load_seconds" => load_seconds,
    "phase_seconds" => phase_seconds,
    "using_compile_seconds" => using_compile_seconds,
    "build_seconds" => [
        sum(v for (k, v) in p if !startswith(k, "jit/") && k != "gurobi_environment") for
        p in phase_seconds
    ],
    "variables" => n_variables,
    "integer_variables" => n_integer,
    "constraints" => n_constraints,
    "nonzeros" => n_nonzeros,
    "objective_constant" => objective_function(model).constant,
    "duckdb_version" => only(only(DBInterface.execute(connection, "SELECT version()"))),
    "peak_memory_bytes_after_build" => peak_after_build,
    "audit_seconds" => (time_ns() - audit_start) / 1e9,
    "audit_compile_seconds" => (compile_ns() - audit_compile_start) / 1e9,
    "julia_version" => string(VERSION),
    "threads" => Threads.nthreads(),
    "duckdb_threads" => only(only(DBInterface.execute(connection, "SELECT current_setting('threads')"))),
)
if solve_highs
    set_optimizer(model, HiGHS.Optimizer)
    set_silent(model)
    seconds = @elapsed optimize!(model)
    result["highs_solve"] = Dict(
        "seconds" => seconds,
        "status" => string(termination_status(model)),
        "objective" => is_solved_and_feasible(model) ? objective_value(model) : nothing,
    )
end
if solve_gurobi !== nothing
    stages = Dict{String, Float64}()
    timed!(() -> MOI.Utilities.attach_optimizer(model), stages, "load")
    timed!(() -> optimize!(model), stages, "optimize")
    status = termination_status(model)
    status == MOI.OPTIMAL || error("Gurobi did not solve the model optimally: $status")
    peak_after_solve = Sys.maxrss()
    timed!(stages, "save_solution") do
        TEM.save_solution!(connection, model, variables, constraints; compute_duals = true)
    end
    timed!(stages, "export") do
        mkpath(solve_gurobi)
        TEM.export_solution_to_csv_files(solve_gurobi, connection; show_log = :none)
    end
    gurobi = Dict{String, Any}(
        "threads" => gurobi_threads,
        "method" => "barrier",
        "crossover" => 0,
        "status" => string(status),
        "objective" => objective_value(model),
        "barrier_iterations" => MOI.get(model, MOI.BarrierIterations()),
        "environment_seconds" => only(phase_seconds)["gurobi_environment"],
        "environment_compile_seconds" => only(phase_seconds)["jit/gurobi_environment"],
        "peak_memory_bytes_after_solve" => peak_after_solve,
    )
    for (name, seconds) in stages
        gurobi[startswith(name, "jit/") ? name[5:end] * "_compile_seconds" : name * "_seconds"] =
            seconds
    end
    result["gurobi_solve"] = gurobi
end
# Includes compilation outside the timed phases, e.g. of run_once itself and of top-level code.
result["total_compile_seconds"] = (compile_ns() - using_compile_start) / 1e9
result["peak_memory_bytes"] = Sys.maxrss()
result["process_seconds"] = (time_ns() - process_start) / 1e9
println(JSON3.write(result))
