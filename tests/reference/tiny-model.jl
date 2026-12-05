using TulipaEnergyModel, TulipaIO, DuckDB, JuMP, HiGHS
const MOI = JuMP.MOI
infer_schema = "--infer-schema" in ARGS
no_solve = "--no-solve" in ARGS
args = filter(arg -> arg ∉ ("--infer-schema", "--no-solve"), ARGS)
1 <= length(args) <= 3 || error("Usage: tiny-model.jl <fixture directory> [structure.tsv] [mutations.sql] [--infer-schema]")
connection = DuckDB.DB()
if infer_schema
    TulipaIO.read_csv_folder(connection, args[1])
    TulipaEnergyModel.populate_with_defaults!(connection)
else
    TulipaIO.read_csv_folder(connection, args[1]; schemas = TulipaEnergyModel.schema_per_table_name)
end
length(args) == 3 && DuckDB.query(connection, read(args[3], String))
problem = TulipaEnergyModel.EnergyProblem(connection; show_log = :none)
TulipaEnergyModel.create_model!(problem; enable_names = true, show_log = :none)
model = problem.model
for (F, S) in list_of_constraint_types(model)
    if F == AffExpr
        names = Dict{String,Int}()
        for constraint in all_constraints(model, F, S)
            prefix = first(split(name(constraint), '['))
            names[prefix] = get(names, prefix, 0) + 1
        end
        println(S, ": ", names)
    end
end
println("variables=", num_variables(model), " objective_constant=", objective_function(model).constant)
if length(args) >= 2
    open(args[2], "w") do io
        objective = objective_function(model)
        println(io, "C\t", objective.constant)
        for variable in all_variables(model)
            lower = has_lower_bound(variable) ? lower_bound(variable) : -Inf
            upper = has_upper_bound(variable) ? upper_bound(variable) : Inf
            println(io, "V\t", name(variable), "\t", lower, "\t", upper, "\t", is_integer(variable) || is_binary(variable), "\t", coefficient(objective, variable))
        end
        for (F, S) in list_of_constraint_types(model)
            F == AffExpr || continue
            for constraint in all_constraints(model, F, S)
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
end
if !no_solve
    set_optimizer(model, HiGHS.Optimizer)
    set_silent(model)
    optimize!(model)
    println("status=", termination_status(model), " objective=", objective_value(model))
end
