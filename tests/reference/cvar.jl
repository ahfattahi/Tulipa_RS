using TulipaEnergyModel, DuckDB, JuMP, Test
const TEM = TulipaEnergyModel
connection = DuckDB.DB()
DuckDB.query(connection, """
    CREATE TABLE var_value_at_risk_threshold_mu (id INTEGER);
    INSERT INTO var_value_at_risk_threshold_mu VALUES (1);
    CREATE TABLE var_tail_excess_slack_xi (id INTEGER, scenario INTEGER);
    INSERT INTO var_tail_excess_slack_xi VALUES (1, 4), (2, 9);
""")
variables = Dict(name => TEM.TulipaVariable(connection, "var_$name") for name in
    (:value_at_risk_threshold_mu, :tail_excess_slack_xi))
model = Model()
TEM.add_conditional_value_at_risk_variables!(model, variables)
all_variables = [variables[:value_at_risk_threshold_mu].container; variables[:tail_excess_slack_xi].container]
@test name.(all_variables) == ["value_at_risk_threshold_mu", "tail_excess_slack_xi[4]", "tail_excess_slack_xi[9]"]
@test all(lower_bound(v) == 0.0 && !has_upper_bound(v) && !is_integer(v) for v in all_variables)
println("CVaR variables match the Rust reference")
