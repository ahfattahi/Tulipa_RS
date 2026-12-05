use tulipa_energy_model::input_schemas::{schema, schema_per_table_name, Schema};

#[test]
fn schema_types_are_derived_in_source_order() {
    let schema = schema().unwrap();
    let tables = schema_per_table_name(&schema).unwrap();
    let asset = tables["asset"].as_object().unwrap();
    assert_eq!(asset["asset"], "VARCHAR");
    assert_eq!(asset["capacity"], "DOUBLE");
    assert_eq!(
        asset.keys().collect::<Vec<_>>(),
        schema["asset"]
            .as_object()
            .unwrap()
            .keys()
            .collect::<Vec<_>>()
    );
}

#[test]
fn invalid_column_metadata_is_reported() {
    let invalid: Schema = serde_json::from_str(r#"{"asset":{"capacity":{}}}"#).unwrap();
    assert!(schema_per_table_name(&invalid).is_err());
}
