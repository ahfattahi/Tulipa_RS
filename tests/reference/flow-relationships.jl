using TulipaEnergyModel, DuckDB, JuMP, Test
import MathOptInterface as MOI
const TEM = TulipaEnergyModel
connection = DuckDB.DB()
DuckDB.query(connection, read(joinpath(@__DIR__, "..", "fixtures", "flow-relationships.sql"), String))
model = Model()
@variable(model, flows[1:3])
variable = TEM.TulipaVariable(connection, "var_flow")
variable.container = flows
cons = TEM.TulipaConstraint(connection, "cons_flows_relationships")
TEM.add_flows_relationships_constraints!(connection, model, Dict(:flow => variable), Dict(:flows_relationships => cons))
row = constraint_object(model[:flows_relationships][1])
@test [coefficient(row.func, v) for v in flows] == [1, 2, -1.5]
@test row.set == MOI.GreaterThan(7.0)
println("Flow relationship constraint matches the Rust reference")
