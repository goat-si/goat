//! The names GOAT gives its connectors' servers are the ones the contracts recognise.

use super::goat_mcp_provider_name;

/// The names GOAT really gives the servers are the ones the store recognises.
#[test]
fn the_store_recognises_the_names_engines_are_given() {
    for id in goat2_contracts::GOOGLE_WORKSPACE_CONNECTOR_IDS {
        let server = goat_mcp_provider_name(id);
        for name in [
            format!("{server}.list"),
            format!("mcp__{server}__list"),
            format!("{server}_list"),
        ] {
            assert_eq!(
                goat2_contracts::google_connector_of_tool_name(&name),
                Some(id),
                "{name}"
            );
        }
    }
}
