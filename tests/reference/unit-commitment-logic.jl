using TulipaEnergyModel, DuckDB, JuMP, Test
const TEM = TulipaEnergyModel
connection = DuckDB.DB()
DuckDB.query(connection, read(joinpath(@__DIR__, "..", "fixtures", "unit-commitment-logic.sql"), String))
model = Model()
@variable(model, units[1:2])
@variable(model, startup[1:2])
@variable(model, shutdown[1:2])
variables = Dict{Symbol,TEM.TulipaVariable}()
for (name, container) in ((:units_on, units), (:start_up, startup), (:shut_down, shutdown))
    local variable = TEM.TulipaVariable(connection, "var_$name")
    variable.container = container
    variables[name] = variable
end
constraints = Dict(:unit_commitment_logic => TEM.TulipaConstraint(connection, "cons_unit_commitment_logic"))
TEM.add_uc_logic_constraints!(connection, model, variables, Dict(), constraints)
rows = constraint_object.(model[:unit_commitment_logic])
@test [coefficient(rows[2].func, v) for v in [units; startup; shutdown]] == [-1, 1, 0, -1, 0, 1]
@test all(coefficient(rows[1].func, v) == 0 for v in [units; startup; shutdown])
println("Unit commitment logic matches the Rust reference")
