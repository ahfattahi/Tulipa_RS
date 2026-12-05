using TulipaEnergyModel, TulipaIO, DuckDB, JuMP
const TEM = TulipaEnergyModel
connection = DBInterface.connect(DuckDB.DB)
TulipaIO.read_csv_folder(connection, ARGS[1])
TEM.populate_with_defaults!(connection)
TEM.create_internal_tables!(connection)
variables = TEM.compute_variables_indices(connection)
constraints = TEM.compute_constraints_indices(connection)
profiles = TEM.prepare_profiles_structure(connection)
model, _ = TEM.create_model(connection, variables, constraints, profiles; show_log = :none)
open(ARGS[2], "w") do io
    for row in DuckDB.query(connection, "SELECT name FROM obj_breakdown ORDER BY name")
        expr = model[Symbol(row.name)]
        println(io, join(["B", row.name, expr.constant], '\t'))
        for (coefficient, variable) in linear_terms(expr)
            iszero(coefficient) && continue
            println(io, join(["O", row.name, name(variable), coefficient], '\t'))
        end
    end
    for key in sort!(collect(keys(constraints)); by = string)
        cons = constraints[key]
        for attached in cons.constraint_names
            for (id, constraint) in enumerate(model[attached])
                println(io, join(["D", cons.table_name, attached, id, name(constraint)], '\t'))
            end
        end
    end
end
