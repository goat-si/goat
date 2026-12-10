//! Runtime credentials for host output redaction.
//!
//! Port of `apps/engine-helper/src/engines/opencode/redact.ts` (`safeHost`). The core sink already
//! scrubs what the start parameters carry (GOAT's MCP bearer token, launch env secrets, external
//! MCP credentials, the way `createSafeHost` read `params`); what the session adds at run time is
//! the server's password and its Basic token (the helper's `passwordRedactionSecrets` extra
//! secrets), registered here right after the server opens.

use crate::{runtime::server::Server, seam::Sink};

/// Register `server`'s password and Basic token with `sink` so no later event or log carries them.
pub(super) fn register_server_secrets(sink: &dyn Sink, server: &dyn Server) {
    let secrets = server.redaction_secrets();
    if !secrets.is_empty() {
        sink.add_secrets(&secrets);
    }
}
