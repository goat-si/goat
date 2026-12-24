//! The Fetch-stage egress decision for every paused request and redirect hop (parity with
//! the retired Node helper's contextEgressGuard.ts), and the per-context loopback grants.
//!
//! The SOCKS5 policy proxy ([super::socks]) still checks every connection; this layer adds what
//! only the browser knows: which frame asked, which hop redirected, and whether the agent itself
//! opened a loopback page in this context.

use super::egress::{self, AgentPolicy, EgressOptions};
use super::socks::LoopbackAuthorizer;
use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard};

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

type Endpoint = (String, u16);

/// Loopback endpoints a page used beyond the origins the agent opened, kept per context. Past the cap
/// the proxy refuses a new one.
const MAX_CONNECTIONS: usize = 1024;

#[derive(Default, Debug)]
struct Grants {
    /// Origins of loopback navigations that landed.
    opened: HashSet<Endpoint>,
    /// Origins of loopback navigations in flight, with how many there are.
    pending: HashMap<Endpoint, usize>,
    /// Endpoints of requests the Fetch guard let a loopback page make.
    connections: HashSet<Endpoint>,
}

/// Loopback endpoints (host, port) one browser context may reach.
#[derive(Clone, Default, Debug)]
pub(crate) struct LoopbackGrants(Arc<Mutex<Grants>>);

/// The host as both a URL and a SOCKS request name it: lower case, no brackets or trailing dot, an
/// address in its standard form.
fn endpoint_host(host: &str) -> String {
    let host = egress::normalize(host);
    host.parse::<IpAddr>()
        .map_or(host, |address| address.to_string())
}

fn loopback_key(url: &str) -> Option<Endpoint> {
    let parsed = url::Url::parse(url).ok()?;
    if !matches!(parsed.scheme(), "http" | "https" | "ws" | "wss") {
        return None;
    }
    let host = parsed.host_str()?;
    if !egress::is_explicit_loopback_host(host) {
        return None;
    }
    Some((endpoint_host(host), parsed.port_or_known_default()?))
}

/// One loopback navigation in flight. Its origin stays granted after [PendingGrant::commit]; dropped
/// without it (a failure, a refusal, a cancelled call) the grant ends, unless another navigation to the
/// same origin holds or landed it.
#[derive(Debug)]
pub(crate) struct PendingGrant {
    grants: LoopbackGrants,
    key: Endpoint,
}

impl PendingGrant {
    /// Keeps the origin granted: the navigation landed.
    pub(crate) fn commit(self) {
        self.grants.lock().opened.insert(self.key.clone());
    }
}

impl Drop for PendingGrant {
    fn drop(&mut self) {
        let mut grants = self.grants.lock();
        if let Some(count) = grants.pending.get_mut(&self.key) {
            *count -= 1;
            if *count == 0 {
                grants.pending.remove(&self.key);
            }
        }
    }
}

impl LoopbackGrants {
    fn lock(&self) -> MutexGuard<'_, Grants> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Grants url's origin while the agent's navigation to it runs; None for any other address.
    pub(crate) fn begin(&self, url: &str) -> Option<PendingGrant> {
        let key = loopback_key(url)?;
        *self.lock().pending.entry(key.clone()).or_default() += 1;
        Some(PendingGrant {
            grants: self.clone(),
            key,
        })
    }

    /// Whether the agent opened url's loopback origin in this context, or is opening it now.
    pub(crate) fn allows(&self, url: &str) -> bool {
        loopback_key(url).is_some_and(|key| {
            let grants = self.lock();
            grants.opened.contains(&key) || grants.pending.contains_key(&key)
        })
    }

    /// Records the endpoint of a loopback request the Fetch guard let through, so the proxy lets that
    /// one connection pass (a local app on one port calling its API on another).
    fn allow_connection(&self, url: &str) {
        if let Some(key) = loopback_key(url) {
            let mut grants = self.lock();
            if grants.connections.len() < MAX_CONNECTIONS {
                grants.connections.insert(key);
            }
        }
    }

    /// Whether the proxy may connect to this loopback host and port.
    pub(crate) fn allows_endpoint(&self, host: &str, port: u16) -> bool {
        let key = (endpoint_host(host), port);
        let grants = self.lock();
        grants.opened.contains(&key)
            || grants.pending.contains_key(&key)
            || grants.connections.contains(&key)
    }

    /// The loopback check of this context's SOCKS5 proxy.
    pub(crate) fn proxy_authorizer(&self) -> Arc<LoopbackAuthorizer> {
        let grants = self.clone();
        Arc::new(move |host: &str, port: u16| grants.allows_endpoint(host, port))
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
            || allowed_from(request.frame_url, request.url, opts, grants);
    }
    let initiator = if request.is_document {
        request.parent_frame_url
    } else {
        request.frame_url
    };
    allowed_from(initiator, request.url, opts, grants)
}

/// Judges a WebSocket that the document at page_url opens. The Fetch domain never pauses a handshake, so
/// the proxy alone stops it: an allowed loopback one is announced there, anything else stays refused.
pub(crate) fn note_socket(
    page_url: &str,
    url: &str,
    policy: &AgentPolicy,
    opts: EgressOptions,
    grants: &LoopbackGrants,
) {
    if policy.refusal(url).is_none() {
        allowed_from(Some(page_url), url, opts, grants);
    }
}

/// Whether initiator may make the request; a loopback one it may make is announced to the proxy.
fn allowed_from(
    initiator: Option<&str>,
    url: &str,
    opts: EgressOptions,
    grants: &LoopbackGrants,
) -> bool {
    let allowed = egress::is_allowed_subrequest(initiator, url, opts);
    if allowed {
        grants.allow_connection(url);
    }
    allowed
}

#[cfg(test)]
#[path = "guard_tests.rs"]
mod tests;
