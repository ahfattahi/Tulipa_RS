using TulipaEnergyModel, DuckDB, JuMP, Test
const TEM = TulipaEnergyModel
connection = DuckDB.DB()
DuckDB.query(connection, read(joinpath(@__DIR__, "..", "fixtures", "vintage-flow-constraint.sql"), String))
model = Model()
@variable(model, flows[1:1])
@variable(model, vintages[1:2])
variables = Dict{Symbol,TEM.TulipaVariable}()
for (name, container) in ((:flow, flows), (:vintage_flow, vintages))
    local variable = TEM.TulipaVariable(connection, "var_$name")
    variable.container = container
    variables[name] = variable
end
name = :vintage_flow_sum_compact_efficiencies_vintage_method
constraints = Dict(name => TEM.TulipaConstraint(connection, "cons_$name"))
TEM.add_vintage_flow_sum_constraints!(connection, model, variables, constraints)
row = constraint_object(model[name][1])
@test [coefficient(row.func, v) for v in [flows; vintages]] == [-1, 1, 1]
println("Vintage flow constraint matches the Rust reference")
