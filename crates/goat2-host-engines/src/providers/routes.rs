//! Provider route health (P1 backlog 2026-12-03): whether each provider instance reaches the model endpoint it
//! routes through when that is not the provider's own service (a local model proxy, a gateway). A worker's proxy
//! did not come back after a reboot while its provider still looked ready, because the provider probe checks the
//! CLI and the sign-in, never the route. The driver names the route
//! ([goat2_engine_api::EngineFactory::model_route]); the host checks that its host and port take a TCP connection.
//! Only `host:port` is ever shown: a URL can carry credentials.

use std::collections::BTreeMap;
use std::time::Duration;

use goat2_contracts::{ProviderInstanceId, ProviderRouteHealth, ProviderRouteState};

/// How long one route check waits for the connection.
pub const ROUTE_CHECK_TIMEOUT: Duration = Duration::from_secs(2);

/// The host and port a route URL connects to, or why it cannot be checked.
pub fn endpoint(route: &str) -> Result<(String, u16), String> {
    let url = url::Url::parse(route.trim())
        .map_err(|_| "the route is not a URL this host can check".to_owned())?;
    if !matches!(url.scheme(), "http" | "https" | "ws" | "wss") {
        return Err(format!(
            "the route uses {}, which this host cannot check",
            url.scheme()
        ));
    }
    let host = url
        .host_str()
        .filter(|h| !h.is_empty())
        .ok_or_else(|| "the route names no host".to_owned())?
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_owned();
    let port = url
        .port_or_known_default()
        .ok_or_else(|| "the route names no port".to_owned())?;
    Ok((host, port))
}

fn shown(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

/// One TCP connect to `host:port` within `timeout`: Ok when it is taken, else why not (one line).
pub async fn check(host: &str, port: u16, timeout: Duration) -> Result<(), String> {
    let at = shown(host, port);
    match tokio::time::timeout(timeout, tokio::net::TcpStream::connect((host, port))).await {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
            Err(format!("the model endpoint at {at} refused the connection"))
        }
        Ok(Err(e)) => Err(format!(
            "the model endpoint at {at} cannot be reached ({})",
            e.kind()
        )),
        Err(_) => Err(format!(
            "the model endpoint at {at} did not answer within {} s",
            timeout.as_secs()
        )),
    }
}

/// The route of one instance: where it connects and what the last check found.
#[derive(Debug, Clone)]
struct Route {
    endpoint: Result<(String, u16), String>,
    health: ProviderRouteHealth,
}

/// Routes by instance id. `version` moves whenever a state or reason changes (not on a check
/// that finds the same), so host status subscribers wake only for a change.
#[derive(Debug, Default)]
pub struct RouteTable {
    routes: BTreeMap<String, Route>,
    version: u64,
}

impl RouteTable {
    /// What the driver named for `instance` after its probe: None forgets the route. A new or
    /// changed route starts `unknown` until it is checked.
    pub fn set(&mut self, instance: &str, route: Option<&str>, now: &str) {
        let Some(route) = route else {
            if self.routes.remove(instance).is_some() {
                self.version += 1;
            }
            return;
        };
        let endpoint = endpoint(route);
        if self
            .routes
            .get(instance)
            .is_some_and(|r| r.endpoint == endpoint)
        {
            return;
        }
        let reason = match &endpoint {
            Ok((host, port)) => format!("not checked yet: {}", shown(host, *port)),
            Err(why) => why.clone(),
        };
        self.routes.insert(
            instance.to_owned(),
            Route {
                endpoint,
                health: ProviderRouteHealth {
                    provider_instance_id: ProviderInstanceId::from(instance.to_owned()),
                    state: ProviderRouteState::Undetermined,
                    checked_at: now.to_owned(),
                    reason: Some(reason),
                },
            },
        );
        self.version += 1;
    }

    /// The endpoints to check now: (instance, host, port).
    pub fn targets(&self) -> Vec<(String, String, u16)> {
        self.routes
            .iter()
            .filter_map(|(id, r)| {
                r.endpoint
                    .as_ref()
                    .ok()
                    .map(|(h, p)| (id.clone(), h.clone(), *p))
            })
            .collect()
    }

    /// Record one check of `instance`'s route at `checked` (host, port). Ignored when the route
    /// was forgotten or now names another endpoint (a check in flight across a route change).
    pub fn record(
        &mut self,
        instance: &str,
        checked: &(String, u16),
        result: Result<(), String>,
        now: &str,
    ) {
        let Some(route) = self.routes.get_mut(instance) else {
            return;
        };
        if route.endpoint.as_ref() != Ok(checked) {
            return;
        }
        let (state, reason) = match result {
            Ok(()) => (ProviderRouteState::Ok, None),
            Err(why) => (ProviderRouteState::Unreachable, Some(why)),
        };
        if route.health.state != state || route.health.reason != reason {
            self.version += 1;
        }
        route.health.state = state;
        route.health.reason = reason;
        route.health.checked_at = now.to_owned();
    }

    /// Drop routes of instances no longer listed or turned off.
    pub fn retain(&mut self, listed: &dyn Fn(&str) -> bool) {
        let before = self.routes.len();
        self.routes.retain(|id, _| listed(id));
        if self.routes.len() != before {
            self.version += 1;
        }
    }

    /// The health list for host status: by instance id, at most
    /// [goat2_contracts::MAX_PROVIDER_ROUTES].
    pub fn health(&self) -> Vec<ProviderRouteHealth> {
        self.routes
            .values()
            .take(goat2_contracts::MAX_PROVIDER_ROUTES)
            .map(|r| r.health.clone())
            .collect()
    }

    pub fn version(&self) -> u64 {
        self.version
    }
}

#[cfg(test)]
#[path = "routes_tests.rs"]
mod tests;
