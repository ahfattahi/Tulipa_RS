using TulipaEnergyModel, DuckDB, JuMP, Test
const TEM = TulipaEnergyModel
connection = DuckDB.DB()
DuckDB.query(connection, read(joinpath(@__DIR__, "..", "fixtures", "power-flow.sql"), String))
model = Model()
@variable(model, flows[1:1])
@variable(model, angles[1:3])
variables = Dict{Symbol,TEM.TulipaVariable}()
for (name, container) in ((:flow, flows), (:electricity_angle, angles))
    local variable = TEM.TulipaVariable(connection, "var_$name")
    variable.container = container
    variables[name] = variable
end
constraints = Dict(:dc_power_flow => TEM.TulipaConstraint(connection, "cons_dc_power_flow"))
TEM.add_dc_power_flow_constraints!(connection, model, variables, constraints)
rows = constraint_object.(model[:dc_power_flow])
@test [coefficient(rows[s].func, v) for s in 1:2, v in [flows; angles]] ≈ [0.2 -100 100 0; 0.2 -100 0 100]
println("DC power-flow constraints match the Rust reference")
