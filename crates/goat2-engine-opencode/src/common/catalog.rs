//! apps/engine-helper/src/catalog.ts catalog mapping.
use goat2_engine_sdk::catalog::{ProbeCatalog, ProbeCatalogUpdate, ProviderSlashCommand};
/// apps/engine-helper/src/catalog.ts:42: preserve successful lists or report the catalog error.
pub(crate) fn probe_catalog_fields(catalog: Result<ProbeCatalog, String>) -> ProbeCatalogUpdate {
    match catalog {
        Ok(catalog) => ProbeCatalogUpdate::Listed(catalog),
        Err(error) => ProbeCatalogUpdate::Failed(error),
    }
}
/// apps/engine-helper/src/catalog.ts:49: built-in compact command.
pub(crate) fn compact_slash_command() -> ProviderSlashCommand {
    serde_json::from_value(serde_json::json!({"name":"compact","description":"Summarize the conversation and reduce context usage"})).unwrap_or_else(|_| unreachable!("fixed command"))
}
/// apps/engine-helper/src/catalog.ts:55: trim optional values.
pub(crate) fn trim_optional(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|s| !s.is_empty())
}
