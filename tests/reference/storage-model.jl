using TulipaEnergyModel, TulipaIO, DuckDB, JuMP
import MathOptInterface as MOI

2 <= length(ARGS) <= 3 || error("Usage: storage-model.jl <Storage fixture directory> <rows.tsv> [mutations.sql]")
connection = DuckDB.DB()
TulipaIO.read_csv_folder(connection, ARGS[1]; schemas = TulipaEnergyModel.schema_per_table_name)
length(ARGS) == 3 && DuckDB.query(connection, read(ARGS[3], String))
problem = TulipaEnergyModel.EnergyProblem(connection; show_log = :none)
TulipaEnergyModel.create_model!(problem; enable_names = true, show_log = :none)
prefixes = Set([
    "balance_storage_rep_period",
    "min_storage_level_intra_rep_period_limit",
    "max_storage_level_intra_rep_period_limit",
    "accumulated_storage_intra_period",
    "max_storage_level_increase_intra_rep_period_limit",
    "max_storage_level_decrease_intra_rep_period_limit",
    "cycling_condition_intra_rep_period",
    "cycling_condition_inter_period",
    "balance_storage_inter_period",
    "min_storage_level_inter_period_limit",
    "max_storage_level_inter_period_limit",
    "max_input_flows_limit_aggregated_vintage_method",
    "max_output_flows_limit_aggregated_vintage_method",
])
open(ARGS[2], "w") do io
    for (F, S) in list_of_constraint_types(problem.model)
        F == AffExpr || continue
        for constraint in all_constraints(problem.model, F, S)
            first(split(name(constraint), '[')) in prefixes || continue
            object = constraint_object(constraint)
            lower = object.set isa MOI.LessThan ? -Inf : object.set isa MOI.EqualTo ? object.set.value : object.set.lower
            upper = object.set isa MOI.GreaterThan ? Inf : object.set isa MOI.EqualTo ? object.set.value : object.set.upper
            println(io, "R\t", name(constraint), "\t", lower, "\t", upper)
            for (value, variable) in linear_terms(object.func)
                iszero(value) || println(io, "A\t", name(constraint), "\t", name(variable), "\t", value)
            end
        end
    end
end
