CREATE OR REPLACE TEMP SEQUENCE id START 1;
CREATE OR REPLACE TABLE expr_available_asset_units_compact_vintage_method AS
WITH grouped_data AS (
    SELECT asset_both.asset AS asset, asset_both.milestone_year AS milestone_year,
        asset_both.commission_year AS commission_year,
        ANY_VALUE(asset_both.initial_units) AS initial_units,
        ARRAY_AGG(var_dec.id) FILTER (var_dec.id IS NOT NULL) AS var_decommission_indices,
        IF (asset_both.commission_year + ANY_VALUE(asset.technical_lifetime) - 1 >= asset_both.milestone_year,
            ANY_VALUE(var_inv.id), NULL) AS var_investment_id
    FROM asset_both
    LEFT JOIN asset ON asset_both.asset = asset.asset
    LEFT JOIN var_assets_decommission AS var_dec
        ON asset_both.asset = var_dec.asset
        AND asset_both.commission_year = var_dec.commission_year
        AND asset_both.milestone_year >= var_dec.milestone_year
    LEFT JOIN var_assets_investment AS var_inv
        ON asset_both.asset = var_inv.asset
        AND asset_both.commission_year = var_inv.milestone_year
    WHERE asset.vintage_method IN ('compact_profiles', 'compact_efficiencies')
        AND asset.type IN ('producer', 'conversion', 'storage')
    GROUP BY asset_both.asset, asset_both.milestone_year, asset_both.commission_year
    ORDER BY asset_both.asset, asset_both.milestone_year, asset_both.commission_year
)
SELECT nextval('id') AS id, * FROM grouped_data;

CREATE OR REPLACE TEMP SEQUENCE id START 1;
CREATE OR REPLACE TABLE expr_available_asset_units_aggregated_vintage_method AS
SELECT nextval('id') AS id, asset_both.asset AS asset,
    asset_both.milestone_year AS milestone_year, asset_both.commission_year AS commission_year,
    ANY_VALUE(asset_both.initial_units) AS initial_units,
    ARRAY_AGG(DISTINCT var_inv.id) FILTER (var_inv.id IS NOT NULL) AS var_investment_indices,
    ARRAY_AGG(DISTINCT var_dec.id) FILTER (var_dec.id IS NOT NULL) AS var_decommission_indices
FROM asset_both
LEFT JOIN asset ON asset_both.asset = asset.asset
LEFT JOIN var_assets_decommission AS var_dec
    ON asset_both.asset = var_dec.asset AND asset_both.milestone_year >= var_dec.milestone_year
LEFT JOIN var_assets_investment AS var_inv
    ON asset_both.asset = var_inv.asset AND asset_both.milestone_year >= var_inv.milestone_year
    AND var_inv.milestone_year + asset.technical_lifetime - 1 >= asset_both.milestone_year
WHERE asset.vintage_method = 'aggregated'
    AND asset.type IN ('producer', 'conversion', 'storage', 'consumer')
GROUP BY asset_both.asset, asset_both.milestone_year, asset_both.commission_year;

CREATE OR REPLACE TEMP SEQUENCE id START 1;
CREATE OR REPLACE TABLE expr_available_energy_units_aggregated_vintage_method AS
SELECT nextval('id') AS id, asset_both.asset AS asset,
    asset_both.milestone_year AS milestone_year, asset_both.commission_year AS commission_year,
    ANY_VALUE(asset_both.initial_storage_units) AS initial_storage_units,
    ARRAY_AGG(DISTINCT var_energy_dec.id) FILTER (var_energy_dec.id IS NOT NULL) AS var_energy_decommission_indices,
    ARRAY_AGG(DISTINCT var_energy_inv.id) FILTER (var_energy_inv.id IS NOT NULL) AS var_energy_investment_indices
FROM asset_both
LEFT JOIN asset ON asset.asset = asset_both.asset
LEFT JOIN var_assets_decommission_energy AS var_energy_dec
    ON asset_both.asset = var_energy_dec.asset
    AND asset_both.milestone_year >= var_energy_dec.milestone_year
LEFT JOIN var_assets_investment_energy AS var_energy_inv
    ON asset_both.asset = var_energy_inv.asset AND asset_both.milestone_year >= var_energy_inv.milestone_year
    AND var_energy_inv.milestone_year + asset.technical_lifetime - 1 >= asset_both.milestone_year
WHERE asset.type = 'storage'
GROUP BY asset_both.asset, asset_both.milestone_year, asset_both.commission_year;

CREATE OR REPLACE TEMP SEQUENCE id START 1;
CREATE OR REPLACE TABLE expr_available_flow_units_aggregated_vintage_method AS
SELECT nextval('id') AS id, flow_both.from_asset AS from_asset, flow_both.to_asset AS to_asset,
    flow_both.milestone_year AS milestone_year, flow_both.commission_year AS commission_year,
    ANY_VALUE(flow_both.initial_export_units) AS initial_export_units,
    ANY_VALUE(flow_both.initial_import_units) AS initial_import_units,
    ARRAY_AGG(DISTINCT var_dec.id) FILTER (var_dec.id IS NOT NULL) AS var_decommission_indices,
    ARRAY_AGG(DISTINCT var_inv.id) FILTER (var_inv.id IS NOT NULL) AS var_investment_indices
FROM flow_both
LEFT JOIN flow ON flow.to_asset = flow_both.to_asset AND flow.from_asset = flow_both.from_asset
LEFT JOIN var_flows_decommission AS var_dec
    ON flow_both.to_asset = var_dec.to_asset AND flow_both.from_asset = var_dec.from_asset
    AND var_dec.milestone_year <= flow_both.milestone_year
LEFT JOIN var_flows_investment AS var_inv
    ON flow_both.to_asset = var_inv.to_asset AND flow_both.from_asset = var_inv.from_asset
    AND flow_both.milestone_year >= var_inv.milestone_year
    AND var_inv.milestone_year + flow.technical_lifetime - 1 >= flow_both.milestone_year
GROUP BY flow_both.from_asset, flow_both.to_asset, flow_both.milestone_year, flow_both.commission_year;
