using TulipaEnergyModel, DuckDB, JuMP, Test
import MathOptInterface as MOI
const TEM = TulipaEnergyModel
connection = DuckDB.DB()
DuckDB.query(connection, read(joinpath(@__DIR__, "..", "fixtures", "transport-minimum.sql"), String))
model = Model()
@variable(model, flows[1:3])
@variable(model, vintage[1:2])
flow_variable = TEM.TulipaVariable(connection, "var_flow")
flow_variable.container = flows
vintage_variable = TEM.TulipaVariable(connection, "var_vintage_flow")
vintage_variable.container = vintage
names = (:min_outgoing_flow_for_transport_flows_without_unit_commitment,
    :min_outgoing_flow_for_transport_vintage_flows, :min_incoming_flow_for_transport_flows)
constraints = Dict(name => TEM.TulipaConstraint(connection, "cons_$name") for name in names)
for name in names
    is_vintage = name == :min_outgoing_flow_for_transport_vintage_flows
    TEM.add_expression_terms_rep_period_constraints!(
        connection, constraints[name], is_vintage ? vintage_variable : flow_variable,
        [Dict{Int,Float64}() for _ in 1:3]; use_highest_resolution = true,
        multiply_by_duration = false, multiply_by_capacity_coefficient = true,
        include_commission_year = is_vintage,
    )
end
TEM.add_min_outgoing_flow_for_transport_flows_without_unit_commitment(model, constraints)
TEM.add_min_outgoing_flow_for_transport_vintage_flows(model, constraints)
TEM.add_min_incoming_flow_for_transport_flows(model, constraints)
out = constraint_object(only(model[:min_output_flows_limit_for_transport_flows_without_unit_commitment]))
vin = constraint_object(only(model[:min_output_flows_limit_for_transport_vintage_flows]))
inc = constraint_object(only(model[:min_input_flows_limit_for_transport_flows]))
@test all(row.set == MOI.GreaterThan(0.0) for row in [out, vin, inc])
@test [coefficient(out.func, v) for v in [flows; vintage]] == [1,0.5,0,0,0]
@test [coefficient(vin.func, v) for v in [flows; vintage]] == [0,0,0,1,0]
@test [coefficient(inc.func, v) for v in [flows; vintage]] == [1,0,2,0,0]
println("Minimum transport flow constraints match the Rust reference")
