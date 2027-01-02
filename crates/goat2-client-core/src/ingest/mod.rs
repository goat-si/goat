//! Authoritative inbound host-frame ingestion, exhaustive 87-`HostFrame` router (Wave 19-R R-19C),
//! and canonical card metadata parsing + `read_page` log-line hydration (Wave 19-R R-19B).
//!
//! Pure Rust, deterministic, zero I/O or wall clocks.

pub mod parser;
pub mod parser_cards;
pub mod shell_sync;
mod shell_sync_lines;
pub mod types;

#[cfg(test)]
mod tests;

pub use parser::{parse_and_route_host_frame, route_host_frame};
pub use parser_cards::{
    CardModelOption, MAX_CARD_PAYLOAD_BYTES, MAX_MODEL_OPTIONS, NormalizedThreadLookupKey,
    ParsedCardMetadata, clean_display_name, infer_provider_driver_from_instance_id,
    infer_provider_driver_from_model, normalize_thread_lookup_key, parse_card_metadata_bytes,
    parse_card_metadata_json, parse_card_metadata_value, parse_model_options_value,
    resolve_display_provider_driver,
};
pub use shell_sync::{
    HydratedThreadMetadata, MAX_READ_PAGE_JSON_BYTES, MAX_READ_PAGE_LINES, ReadPageHydrationError,
    hydrate_read_page_into_index, hydrate_thread_metadata_from_read_page,
    merge_hydrated_thread_metadata, merge_hydrated_thread_metadata_owned,
    reconcile_hydrated_into_index, synthesize_shell_card_record,
};
pub use types::{
    ALL_HOST_FRAME_ROUTE_KINDS, HostFrameDomain, HostFrameParseError, HostFrameRouteKind,
    NormalizedHostFrame,
};
