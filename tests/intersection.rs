use duckdb::Connection;
use tulipa_energy_model::expressions::intersection::{
    grouped_variable_intersections, AggregationStrategy,
};
use tulipa_energy_model::matrix::VariableId;

#[test]
fn intersections_preserve_overlap_weight_and_group_boundaries() {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch(
        "CREATE TABLE c(id BIGINT,asset VARCHAR,milestone_year INTEGER,rep_period INTEGER,time_block_start INTEGER,time_block_end INTEGER);
         CREATE TABLE v AS SELECT * FROM c;
         INSERT INTO c VALUES (1,'a',2030,1,2,5),(2,'a',2030,1,8,9);
         INSERT INTO v VALUES (1,'a',2030,1,1,3),(2,'a',2030,1,4,6),(3,'b',2030,1,2,5)",
    ).unwrap();
    let variables = [VariableId(0), VariableId(1), VariableId(2)];
    let sum =
        grouped_variable_intersections(&connection, "c", "v", &variables, AggregationStrategy::Sum)
            .unwrap();
    assert_eq!(
        sum,
        [vec![(VariableId(0), 2.0), (VariableId(1), 2.0)], vec![]]
    );
    for strategy in [AggregationStrategy::Mean, AggregationStrategy::UniqueSum] {
        let terms =
            grouped_variable_intersections(&connection, "c", "v", &variables, strategy).unwrap();
        assert_eq!(
            terms,
            [vec![(VariableId(0), 1.0), (VariableId(1), 1.0)], vec![]]
        );
    }
}
