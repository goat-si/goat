//! Unified Megazord FFI coordinator (`M1-INT`): Rust-internal zero-ping-pong pipeline,
//! dual-SQLite `0xdead10cc` suspension coordination, and lock-free FFI boundary telemetry.
//!
//! All existing M1-0..H2 individual handles remain exported and 100% backward-compatible.
//! `NativeClientHandle` wires them together directly inside Rust so SwiftUI and Compose never
//! bounce inbound frames back across FFI.
//!
//! Strict lock hierarchy (subsystem mutexes never nest, except that `lifecycle` covers the flag flips of 5 and of
//! `ThreadSessionHandle`, and foreign listeners are invoked and dropped with ZERO locks held):
//! 1. `MegazordInner.lifecycle` (short phase/generation transition only; released before I/O)
//! 2. `SupervisorHandle` (socket connectivity & activity)
//! 3. `HostRpcClientHandle` (epoch-fenced RPC & stream subscription routing)
//! 4. `ClientCoreEngine` (raw stream ingress / resync detection)
//! 5. `MegazordInner.runtime` (`NativeClientRuntime`, wake reservation & `64 KiB` queue)
//! 6. `WorkspaceHandle` -> `ThreadSessionHandle` -> `ComposerOutboxHandle`
//! 7. `MegazordInner.active_markdown` (`StreamingMarkdownSession` for visible thread only)
//! 8. `ConversationCache` -> `CacheShellHandle` (ordered SQLite persistence & quiesce)
//! 9. Domain & platform handles (`domains_mvp_ffi`, `domains_parity_ffi`, `core_platform_ffi`, `notifications_ffi`)
//! 10. Foreign `NativeClientWakeListener` callback & drop (unlocked, inside `catch_unwind`)

mod convert;
mod handle;
mod ingest;
mod lifecycle;
mod metrics;
mod pen_bridge;
mod pipeline;
pub mod types;

pub use handle::NativeClientHandle;
pub use types::{
    FfiBoundaryMetrics, FfiManagedPassthroughFrame, FfiManagedPassthroughMode,
    FfiManagedSocketCloseEvent, FfiManagedSocketInfo, FfiManagedSocketOpenEvent,
    FfiManagedSocketOptions, FfiNativeChangeBatch, FfiNativeClientChange, FfiNativeClientConfig,
    FfiNativeClientError, FfiNativeIngestOutcome, FfiNativeLifecycleReport, FfiNativeListenerError,
    FfiNativeQuiesceReport, FfiNativeTrimReport, FfiNativeWakeSignal, FfiRootCardsPageQuery,
    ManagedSocketListener, NativeClientWakeListener, canonical_host_ws_method,
    default_managed_socket_options, default_native_client_config, default_root_cards_page_query,
};
