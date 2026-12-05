using TulipaEnergyModel, DuckDB, JuMP, Test
const TEM = TulipaEnergyModel
connection = DuckDB.DB()
DuckDB.query(connection, """
    CREATE TABLE stochastic_scenario (scenario INTEGER, probability DOUBLE);
    INSERT INTO stochastic_scenario VALUES (1, 0.25), (2, 0.5), (3, 0.25);
    CREATE TABLE var_value_at_risk_threshold_mu (id BIGINT);
    INSERT INTO var_value_at_risk_threshold_mu VALUES (1);
    CREATE TABLE var_tail_excess_slack_xi (id BIGINT, scenario INTEGER, probability DOUBLE);
    INSERT INTO var_tail_excess_slack_xi VALUES (1, 1, 0.25), (2, 2, 0.5), (3, 3, 0.25);
    CREATE TABLE obj_breakdown (name VARCHAR, value DOUBLE);
""")
model = Model()
@variable(model, mu[1:1])
@variable(model, xi[1:3])
variables = Dict{Symbol,TEM.TulipaVariable}()
for (name, container) in ((:value_at_risk_threshold_mu, mu), (:tail_excess_slack_xi, xi))
    local variable = TEM.TulipaVariable(connection, "var_$name")
    variable.container = container
    variables[name] = variable
end
objective = AffExpr(0.0)
TEM._add_conditional_value_at_risk_term!(connection, model, variables, objective, 0.3, 0.75)
@test [coefficient(objective, v) for v in [mu; xi]] ≈ [0.3, 0.3, 0.6, 0.3]
println("CVaR objective matches the Rust reference")
