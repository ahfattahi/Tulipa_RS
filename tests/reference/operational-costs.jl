using TulipaEnergyModel, DuckDB, JuMP, Test
const TEM = TulipaEnergyModel
connection = DuckDB.DB()
DuckDB.query(connection, read(joinpath(@__DIR__, "..", "fixtures", "operational-costs.sql"), String))
model = Model()
@variable(model, flows[1:3])
variable = TEM.TulipaVariable(connection, "var_flow")
variable.container = flows
expressions = Dict{Symbol,TEM.TulipaExpression}()
profiles = TEM.ProfileLookup(
    Dict(("price", Int32(2030), Int32(1)) => TEM.ProfileWithRollingHorizon([2.0, 4.0])),
    Dict{Tuple{String,Int32,Int32},Vector{Float64}}(),
)
TEM._add_flows_operational_cost_per_scenario_expressions!(connection, model, Dict(:flow => variable), expressions, profiles)
costs = expressions[:flows_operational_cost_per_scenario].expressions[:cost]
@test [coefficient(costs[s], flows[i]) for s in 1:3, i in 1:3] ≈ [21.0 9.0 0.0; 3.5 1.5 0.0; 0.0 0.0 0.0]
@variable(model, vintage[1:1])
@variable(model, units[1:1])
@variable(model, startup[1:2])
@variable(model, shutdown[1:2])
variables = Dict{Symbol,TEM.TulipaVariable}()
for (name, container) in ((:vintage_flow, vintage), (:units_on, units), (:start_up, startup), (:shut_down, shutdown))
    local family_variable = TEM.TulipaVariable(connection, "var_$name")
    family_variable.container = container
    variables[name] = family_variable
end
TEM._add_vintage_flows_operational_cost_per_scenario_expressions!(connection, model, variables, expressions)
TEM._add_units_on_operational_cost_per_scenario_expressions!(connection, model, variables, expressions)
for transition in (:start_up, :shut_down)
    TEM._add_uc_transition_operational_cost_per_scenario_expressions!(connection, model, variables, expressions, transition)
end
for (name, var, expected) in (
    (:vintage_flows_operational_cost_per_scenario, vintage[1], [24.0, 4.0, 0.0]),
    (:units_on_operational_cost_per_scenario, units[1], [9.6, 1.6, 0.0]),
    (:start_up_operational_cost_per_scenario, startup[2], [16.8, 2.8, 0.0]),
    (:shut_down_operational_cost_per_scenario, shutdown[2], [26.4, 4.4, 0.0]),
)
    @test [coefficient(e, var) for e in expressions[name].expressions[:cost]] ≈ expected
end
@test all(coefficient(e, startup[1]) == 0 for e in expressions[:start_up_operational_cost_per_scenario].expressions[:cost])
DuckDB.query(connection, """
    CREATE TABLE var_tail_excess_slack_xi AS
        SELECT ROW_NUMBER() OVER (ORDER BY scenario) AS id, scenario, probability FROM stochastic_scenario;
    CREATE TABLE var_value_at_risk_threshold_mu (id BIGINT);
    INSERT INTO var_value_at_risk_threshold_mu VALUES (1);
    CREATE TABLE cons_scenario_tail_excess AS SELECT * FROM var_tail_excess_slack_xi;
""")
@variable(model, mu[1:1])
@variable(model, xi[1:3])
for (name, container) in ((:value_at_risk_threshold_mu, mu), (:tail_excess_slack_xi, xi))
    local risk_variable = TEM.TulipaVariable(connection, "var_$name")
    risk_variable.container = container
    variables[name] = risk_variable
end
TEM.add_scenario_tail_excess_expressions!(connection, model, variables, expressions)
tail_costs = expressions[:scenario_tail_excess].expressions[:total_operational_cost_per_scenario]
@test coefficient(tail_costs[1], flows[1]) ≈ 21.0
@test coefficient(tail_costs[2], startup[2]) ≈ 2.8
constraints = Dict(:scenario_tail_excess => TEM.TulipaConstraint(connection, "cons_scenario_tail_excess"))
TEM.add_scenario_tail_excess_constraints!(connection, model, variables, expressions, constraints)
row = constraint_object(model[:scenario_tail_excess][1])
@test coefficient(row.func, xi[1]) ≈ 1.0
@test coefficient(row.func, mu[1]) ≈ 1.0
@test coefficient(row.func, flows[1]) ≈ -21.0
DuckDB.query(connection, "CREATE TABLE obj_breakdown (name VARCHAR, value DOUBLE)")
objective = AffExpr(0.0)
TEM._add_flows_operational_cost!(connection, model, expressions, objective, 0.3)
TEM._add_vintage_flows_operational_cost!(connection, model, expressions, objective, 0.3)
TEM._add_units_on_operational_cost!(connection, model, expressions, objective, 0.3)
for transition in (:start_up, :shut_down)
    TEM._add_uc_transition_operational_cost!(connection, model, expressions, objective, 0.3, transition)
end
@test [coefficient(objective, v) for v in [flows; vintage; units; startup; shutdown]] ≈ [4.9, 2.1, 0.0, 5.6, 2.24, 0.0, 3.92, 0.0, 6.16]
println("Scenario operational costs match the Rust reference")
