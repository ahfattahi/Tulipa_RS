using TulipaEnergyModel, TulipaIO, DuckDB, HiGHS
length(ARGS) == 2 || error("Usage: rolling.jl <input folder> <reference.tsv>")
connection = DuckDB.DB()
TulipaIO.read_csv_folder(connection, ARGS[1])
TulipaEnergyModel.populate_with_defaults!(connection)
DuckDB.query(connection, read(joinpath(@__DIR__, "..", "fixtures", "rolling-stress.sql"), String))
problem = TulipaEnergyModel.run_rolling_horizon(
    connection, 24, 48; show_log = :none, save_rolling_solution = true,
    compute_duals = true, optimizer_parameters = Dict("threads" => 1),
)
problem.solved || error("Julia rolling horizon did not solve")
open(ARGS[2], "w") do io
    for row in DuckDB.query(connection, "SELECT id,window_start,objective_value FROM rolling_horizon_window ORDER BY id")
        println(io, "W\t", row.id, "\t", row.window_start, "\t", row.objective_value)
    end
    for row in DuckDB.query(connection, "SELECT id,solution FROM var_storage_level_intra_rep_period WHERE time_block_end%24=0 ORDER BY id")
        println(io, "V\tvar_storage_level_intra_rep_period\t", row.id, "\t", row.solution)
    end
    # Free renewable curtailment and storage cycling make hourly flows nonunique.
    for row in DuckDB.query(connection, "SELECT from_asset,to_asset,floor((time_block_start-1)/24)::INTEGER AS block,sum(solution) AS total FROM var_flow WHERE from_asset='thermal' GROUP BY from_asset,to_asset,block ORDER BY from_asset,to_asset,block")
        println(io, "F\t", row.from_asset, "\t", row.to_asset, "\t", row.block, "\t", row.total)
    end
end
