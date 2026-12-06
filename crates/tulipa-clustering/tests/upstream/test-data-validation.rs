//! Port of the upstream `test/test-data-validation.jl` (TulipaClustering.jl 0.5.3).

use super::utils::*;

use tulipa_clustering::data_validation::validate_required_tables_and_columns;
use tulipa_clustering::{
    validate_data, validate_layout, DataTable, Error, ProfilesTableLayout, ValidationOptions,
};

fn validation_options<'a>(
    schema: &'a str,
    layout: &'a ProfilesTableLayout,
    initial_representatives: &'a DataTable,
    fail_fast: bool,
) -> ValidationOptions<'a> {
    ValidationOptions {
        input_database_schema: schema,
        profiles_table_name: "profiles",
        layout,
        initial_representatives,
        fail_fast,
    }
}

#[test]
fn data_validation_exception_print() {
    let e = Error::DataValidation(vec!["example".to_string()]);
    assert_eq!(
        e.to_string(),
        "DataValidationException: The following issues were found in the data:\n- example"
    );
}

#[test]
fn validation_of_tables_and_columns() {
    let layout = ProfilesTableLayout::default();
    let empty = DataTable::new();
    for schema in ["", "input"] {
        let prefix = if schema.is_empty() {
            String::new()
        } else {
            format!("{schema}.")
        };
        let fresh = || new_connection(1982, &["name001", "name002"], 24, schema, &layout);

        let connection = fresh();
        validate_data(
            &connection,
            &validation_options(schema, &layout, &empty, false),
        )
        .unwrap();

        let connection = fresh();
        connection
            .execute_batch(&format!("ALTER TABLE {prefix}profiles RENAME TO bad_name"))
            .unwrap();
        assert!(matches!(
            validate_data(
                &connection,
                &validation_options(schema, &layout, &empty, false)
            ),
            Err(Error::DataValidation(_))
        ));
        assert_eq!(
            validate_required_tables_and_columns(&connection, schema, "profiles", &layout, &empty)
                .unwrap(),
            vec![format!(
                "Table 'profiles' expected but not found in schema '{schema}'"
            )]
        );

        for column in ["profile_name", "timestep", "value"] {
            let connection = fresh();
            connection
                .execute_batch(&format!(
                    "ALTER TABLE {prefix}profiles RENAME {column} TO badname"
                ))
                .unwrap();
            assert!(validate_data(
                &connection,
                &validation_options(schema, &layout, &empty, false)
            )
            .is_err());
            assert_eq!(
                validate_required_tables_and_columns(
                    &connection,
                    schema,
                    "profiles",
                    &layout,
                    &empty
                )
                .unwrap(),
                vec![format!(
                    "Column '{column}' is missing from table 'profiles' in schema '{schema}'"
                )]
            );
        }

        let connection = fresh();
        for column in ["year", "profile_name", "timestep", "value", "period"] {
            let mut reps = table(vec![
                ("profile_name", strs(&["a", "b"])),
                ("timestep", ints(&[1, 2])),
                ("value", floats(&[0.5, 0.6])),
                ("period", ints(&[1, 1])),
                ("year", ints(&[2020, 2020])),
            ]);
            reps.remove_column(column);
            assert!(validate_data(
                &connection,
                &validation_options(schema, &layout, &reps, false)
            )
            .is_err());
            assert_eq!(
                validate_required_tables_and_columns(
                    &connection,
                    schema,
                    "profiles",
                    &layout,
                    &reps
                )
                .unwrap(),
                vec![format!(
                    "Column '{column}' is missing from the initial representatives DataFrame. Hint! It must have the same columns as the 'profiles' table plus the 'period' column."
                )]
            );
        }

        let connection = fresh();
        connection
            .execute_batch(&format!(
                "ALTER TABLE {prefix}profiles RENAME profile_name TO badname"
            ))
            .unwrap();
        let err = validate_data(
            &connection,
            &validation_options(schema, &layout, &empty, true),
        )
        .unwrap_err();
        assert_eq!(err.error_messages().len(), 1);
    }
}

#[test]
fn layout_validation() {
    assert!(validate_layout(&ProfilesTableLayout::default()).is_empty());
    let custom = ProfilesTableLayout::builder()
        .profile_name("prof_name")
        .timestep("time_step")
        .value("val")
        .period("per")
        .year("yr")
        .scenario("scen")
        .cols_to_groupby(["yr", "scen"])
        .cols_to_crossby(Vec::<String>::new())
        .build();
    assert!(validate_layout(&custom).is_empty());

    let connection = default_connection();
    let empty = DataTable::new();
    let cases: Vec<(ProfilesTableLayout, Vec<&str>)> = vec![
        (
            ProfilesTableLayout::builder()
                .cols_to_groupby(["year", "invalid_col"])
                .build(),
            vec!["Column 'invalid_col' in 'cols_to_groupby' is not defined in the layout"],
        ),
        (
            ProfilesTableLayout::builder()
                .cols_to_crossby(["invalid_col"])
                .build(),
            vec!["Column 'invalid_col' in 'cols_to_crossby' is not defined in the layout"],
        ),
        (
            ProfilesTableLayout::builder()
                .cols_to_groupby(["year"])
                .cols_to_crossby(["year", "scenario"])
                .build(),
            vec!["Columns [:year] are present in both 'cols_to_groupby' and 'cols_to_crossby'. These should be disjoint."],
        ),
        (
            ProfilesTableLayout::builder()
                .cols_to_groupby(["year", "scenario"])
                .cols_to_crossby(["year", "scenario"])
                .build(),
            vec!["Columns [:year, :scenario] are present in both 'cols_to_groupby' and 'cols_to_crossby'. These should be disjoint."],
        ),
    ];
    for (layout, expected) in cases {
        assert!(matches!(
            validate_data(&connection, &validation_options("", &layout, &empty, false)),
            Err(Error::DataValidation(_))
        ));
        assert_eq!(validate_layout(&layout), expected);
    }

    let layout = ProfilesTableLayout::builder()
        .cols_to_groupby(["year", "invalid_col1"])
        .cols_to_crossby(["invalid_col2"])
        .build();
    let err =
        validate_data(&connection, &validation_options("", &layout, &empty, true)).unwrap_err();
    assert_eq!(err.error_messages().len(), 2);
}
