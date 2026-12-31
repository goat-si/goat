//! Direct Rust CDP backend for headless agent tabs (`DirectCdpTabPort`, Phase 2A).
//!
//! The headless browser of a real host ([crate::screen::headless_browser::HeadlessBrowser]) drives
//! Chromium itself over the DevTools WebSocket. It replaced the Node helper daemon in Node Exit
//! (docs/design/devlog/2026-12-11-node-exit-ne3-delete-browser-helper.md).
//!
//! Security invariants (fail closed):
//! - Every navigation, subrequest and redirect hop passes [egress] (no private, metadata or
//!   loopback-by-DNS targets) through `Fetch.enable`, and every connection goes through the
//!   loopback SOCKS5 policy proxy in [socks], which resolves DNS once and connects only to the
//!   checked addresses.
//! - Observed text, attributes and values pass [redact]; screenshots are masked in Rust by
//!   [png_mask] before they leave the host, and refused when masking cannot be verified.

pub(crate) mod ax_format;
pub(crate) mod browser;
pub(crate) mod browser_external;
pub(crate) mod browser_state;
#[cfg(test)]
mod capabilities_ax_download_tests;
#[cfg(test)]
mod contract_tests;
pub mod diagnostics;
pub(crate) mod download_filename;
pub(crate) mod download_folder;
pub(crate) mod dynamic_secrets;
pub(crate) mod egress;
pub(crate) mod evaluate_guard;
mod event_caps;
#[cfg(test)]
mod event_caps_tests;
pub(crate) mod events;
#[cfg(test)]
mod external_tab_tests;
pub(crate) mod fetch_fence;
pub(crate) mod guard;
pub mod lifecycle;
pub(crate) mod network_record;
mod new_pages;
pub(crate) mod oopif;
pub(crate) mod ops;
pub(crate) mod ops_download;
pub(crate) mod ops_emulate;
pub(crate) mod ops_evaluate;
pub(crate) mod ops_extra;
pub(crate) mod ops_fetch;
#[cfg(test)]
mod ops_fetch_pdf_tests;
#[cfg(test)]
mod ops_fetch_tests;
pub(crate) mod ops_fill;
#[cfg(test)]
mod ops_fill_card_tests;
#[cfg(test)]
mod ops_fill_tests;
pub(crate) mod ops_input;
pub(crate) mod ops_keys;
pub(crate) mod ops_live;
#[cfg(test)]
mod ops_live_human_tests;
#[cfg(test)]
mod ops_live_tests;
pub(crate) mod ops_logs;
#[cfg(test)]
mod ops_logs_tests;
pub(crate) mod ops_nav;
pub(crate) mod ops_network;
#[cfg(test)]
mod ops_popup_tests;
pub(crate) mod ops_routes;
pub(crate) mod ops_upload;
#[cfg(test)]
mod ops_upload_tests;
pub(crate) mod ops_wait;
#[cfg(test)]
mod ops_wait_contract_tests;
pub mod origin_grants;
pub(crate) mod outcome;
pub mod paint_guard;
#[cfg(test)]
mod pdf_text_tests;
pub(crate) mod pierce;
pub(crate) mod png_mask;
pub(crate) mod popup;
pub(crate) mod port;
pub use port::{DirectCdpConfig, DirectCdpTabPort};
#[cfg(test)]
mod e1_abstraction_tests;
pub mod presence_lease;
#[cfg(test)]
mod presence_paint_tests;
pub(crate) mod process;
pub(crate) mod profile_lock;
pub(crate) mod redact;
#[cfg(test)]
mod review_r1_tests;
#[cfg(test)]
mod review_r2_tests;
#[cfg(test)]
mod review_r3_tests;
#[cfg(test)]
mod review_r5_tests;
#[cfg(test)]
mod review_r7_tests;
#[cfg(test)]
mod review_r9_tests;
pub(crate) mod script_effect;
pub(crate) mod scripts;
#[cfg(test)]
mod security_fetch_webauthn_tests;
#[cfg(test)]
mod security_redaction_tests;
pub(crate) mod sensitive_redaction;
pub(crate) mod socks;
pub(crate) mod stability;
pub(crate) mod stability_recovery;
#[cfg(test)]
mod stability_transport_tests;
pub mod state_handoff;
pub(crate) mod tab;
#[cfg(test)]
pub(crate) mod test_support;
pub mod transport;
pub(crate) mod webauthn;
#[cfg(test)]
mod wiring_tests;
pub(crate) mod witness;

pub use ax_format::{
    AxFormatOptions, EvalTimerRegistry, FormattedAxTree, apply_exact_numeric_values,
    format_ax_tree_bounded,
};
pub use download_filename::{MAX_DOWNLOAD_FILENAME_BYTES, sanitize_download_filename};
pub use lifecycle::{
    ChromeExtensionLifecycle, ExternalTabSummary, HeadlessChromiumLifecycle, LifecycleError,
    TabLifecycleAdapter,
};
pub use origin_grants::{
    ORIGIN_GRANT_REVOKED_CODE, OriginGrantError, OriginGrantTable, OriginRevocationWatcher,
};
pub use paint_guard::{
    PaintReadiness, TabPaintSnapshot, TabPaintState, UNPAINTED_TAB_CODE, UnpaintedReason,
    UnpaintedTabError, evaluate_paint_readiness, parse_layout_viewport_metrics,
    parse_paint_probe_result,
};
pub use presence_lease::{
    BrowserPresenceLease, BrowserPresenceLeaseRegistry, DEFAULT_PRESENCE_LEASE_TTL, LeaseOwnerKind,
    MAX_PRESENCE_LEASE_TTL, MAX_PRESENCE_LEASES, MIN_PRESENCE_LEASE_TTL,
    PRESENCE_LEASE_CONFLICT_CODE, PresenceLeaseConfig, PresenceLeaseError,
};
pub use sensitive_redaction::{SNAPSHOT_REDACTED, redact_snapshot_form_value};
pub use stability::{BrowserOwnership, TabLiveness};
pub use state_handoff::{
    STATE_HANDOFF_CONSENT_REQUIRED_CODE, StateExportReceipt, StateHandoffConsent,
    StateHandoffConsentRegistry, StateHandoffError, StateHandoffOp, StateHandoffReceipt,
    cookie_matches_consented_origins, filter_cookies_for_consented_origins,
    filter_storage_for_consented_origins, open_consented_state, seal_consented_state,
};
pub use transport::{
    CdpError, CdpTarget, CdpTransport, NativeMessagingCdpTransport, TransportDetachReason,
    TransportEvent, WsCdpTransport,
};
