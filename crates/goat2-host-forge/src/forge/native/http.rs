//! Transport rules for native forge providers.
//! 1. Never follow redirects or forward credentials to `Location`. Except for conditional 304s,
//!    reads reject 3xx unless [ForgeRequest::manual_redirects] returns them to the caller.
//! 2. Send mutations at most once, with reqwest retries disabled. Only a failed connection
//!    proves a transport error sent nothing. Timeouts, later failures, unreadable responses
//!    and statuses outside 2xx/4xx yield [ForgeHttpError::UnknownOutcome].
//! 3. Retry `GET`/`HEAD` up to [MAX_READ_RETRIES] on transport failures or 500/502/503/504.
//!    Conditional GETs reuse ETags on 304 by full credential identity, URL and headers.
//!    Mutations invalidate that scope. Overlapping reads cannot serve or cache stale bodies.
//! 4. With a [QuotaGuard] every attempt is admitted against the provider's quota: a 10% reserve
//!    for interactive requests and a canary that fails closed when the quota cannot be read.
//! 5. Secrets never reach `Debug`, `Display` or tracing: tokens live in [zeroize::Zeroizing]
//!    buffers, header values are marked sensitive, errors carry no strings, and request `Debug`
//!    shows no query, header value or body. Every request URL must stay on the client's origin.
//! 6. Check the explicit [ForgeRequest::fence] or ambient [fenced] before each attempt and
//!    after DNS, connect, proxy and TLS, before writing (remaining window in `http/fence.rs`).
//!    Fenced mutations always open fresh connections. Pooled reads can bypass the connector,
//!    so recheck before returning or caching any answer. A pre-write refusal yields
//!    [ForgeHttpError::Fenced] with nothing sent and no uncertain mutation outcome.

mod client;
mod conditional;
mod fence;
mod quota;
mod response;
mod types;

pub use client::ForgeHttpClient;
pub use fence::fenced;
pub use quota::{
    DEFAULT_UNVERIFIED_COOLDOWN_MS, QuotaGuard, QuotaHeaders, QuotaPermit, QuotaPriority,
    QuotaSnapshot, ResetKind, reserve_floor,
};
pub use response::ForgeResponse;
pub(crate) use response::{now_ms, retry_after_value};
pub use types::{
    ForgeAuth, ForgeHttpConfig, ForgeHttpError, ForgeMethod, ForgeRequest, MAX_READ_RETRIES,
};
