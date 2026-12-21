//! Stateless & index-backed ingest helpers for canonical card metadata parsing and `read_page`
//! log-line hydration (`Wave 19-R / R-19B`).
//!
//! Pure Rust, deterministic, zero I/O or wall clocks.

pub mod parser_cards;
pub mod shell_sync;

pub use parser_cards::{
    CardModelOption, MAX_CARD_PAYLOAD_BYTES, MAX_MODEL_OPTIONS, NormalizedThreadLookupKey,
    ParsedCardMetadata, clean_display_name, normalize_thread_lookup_key, parse_card_metadata_bytes,
    parse_card_metadata_json, parse_card_metadata_value, parse_model_options_value,
};
pub use shell_sync::{
    HydratedThreadMetadata, MAX_READ_PAGE_JSON_BYTES, MAX_READ_PAGE_LINES, ReadPageHydrationError,
    hydrate_read_page_into_index, hydrate_thread_metadata_from_read_page,
    merge_hydrated_thread_metadata, reconcile_hydrated_into_index, synthesize_shell_card_record,
};
