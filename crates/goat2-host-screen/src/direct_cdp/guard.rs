//! The Fetch-stage egress decision for every paused request and redirect hop (parity with
//! the retired Node helper's contextEgressGuard.ts), and the per-context loopback grants.
//!
//! The SOCKS5 policy proxy ([super::socks]) still checks every connection; this layer adds what
//! only the browser knows: which frame asked, which hop redirected, and whether the agent itself
//! opened a loopback page in this context.

use super::egress::{self, AgentPolicy, EgressOptions};
use std::collections::HashSet;
use std::sync::{Arc, Mutex};

/// One paused request as the Fetch domain reports it, with the frame URLs the guard tracks.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PausedRequest<'a> {
    pub(crate) url: &'a str,
    /// `resourceType == "Document"`.
    pub(crate) is_document: bool,
    /// The request's frame is the tab's main frame.
    pub(crate) is_main_frame: bool,
    /// The current URL of the requesting frame (the initiator of subresources).
    pub(crate) frame_url: Option<&'a str>,
    /// The parent frame's URL (the initiator of a child frame's own document).
    pub(crate) parent_frame_url: Option<&'a str>,
    /// The URL this request was redirected from, when it is a redirect hop.
    pub(crate) previous_hop: Option<&'a str>,
}

/// Loopback origins (host, port) the agent itself opened or navigated to in one browser context.
#[derive(Clone, Default, Debug)]
pub(crate) struct LoopbackGrants(Arc<Mutex<HashSet<(String, u16)>>>);

fn loopback_key(url: &str) -> Option<(String, u16)> {
    let parsed = url::Url::parse(url).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    let host = parsed.host_str()?.to_ascii_lowercase();
    if !egress::is_explicit_loopback_host(&host) {
        return None;
    }
    Some((host, parsed.port_or_known_default()?))
}

impl LoopbackGrants {
    /// Records `url` when it names an explicit loopback origin (other URLs are ignored).
    pub(crate) fn grant(&self, url: &str) {
        if let Some(key) = loopback_key(url) {
            self.0.lock().unwrap_or_else(|e| e.into_inner()).insert(key);
        }
    }

    /// Whether the agent opened `url`'s loopback origin in this context.
    pub(crate) fn allows(&self, url: &str) -> bool {
        loopback_key(url).is_some_and(|key| {
            self.0
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains(&key)
        })
    }

    /// Whether this context holds any agent-opened loopback origin (the proxy then lets loopback
    /// connections through; the Fetch layer still checks each one's initiator).
    pub(crate) fn any(&self) -> bool {
        !self.0.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
    }
}

fn is_loopback_url(url: &str) -> bool {
    loopback_key(url).is_some()
}

/// Whether a paused request may continue. Anything the rules do not positively allow fails.
pub(crate) fn allow_paused(
    request: &PausedRequest<'_>,
    policy: &AgentPolicy,
    opts: EgressOptions,
    grants: &LoopbackGrants,
) -> bool {
    if policy.refusal(request.url).is_some() {
        return false;
    }
    // A redirect hop must be a request its previous hop could have made.
    if let Some(previous) = request.previous_hop
        && !egress::is_allowed_subrequest(Some(previous), request.url, opts)
    {
        return false;
    }
    if request.is_document && request.is_main_frame {
        if !egress::is_allowed_navigation_url(request.url, opts) {
            return false;
        }
        if !is_loopback_url(request.url) {
            return true;
        }
        // Loopback top-level documents: the agent opened this origin, or a loopback page moved.
        return grants.allows(request.url)
            || egress::is_allowed_subrequest(request.frame_url, request.url, opts);
    }
    let initiator = if request.is_document {
        request.parent_frame_url
    } else {
        request.frame_url
    };
    egress::is_allowed_subrequest(initiator, request.url, opts)
}

#[cfg(test)]
#[path = "guard_tests.rs"]
mod tests;
