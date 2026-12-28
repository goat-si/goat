//! Sign-in with Microsoft Entra for GOAT's own Microsoft 365 connectors.
//!
//! Microsoft Graph names no authorization server, and Entra's metadata states its issuer as a template and does not
//! list PKCE, so discovery ([super::discovery]) rightly refuses both. The endpoints are fixed here for the one
//! authority, chosen by the verified definition of the connector and by nothing a server says. The rules for every other
//! server stay as they are.

use goat2_contracts::McpOAuthErrorCode;
use goat2_host_ports::connectors::declarative::manifest::AuthSpec;
use goat2_host_ports::connectors::declarative::validate::is_entra_tenant;

use super::McpOAuthBroker;
use super::discovery::{self, Discovered};
use super::net_guard::EndpointPolicy;

const AUTHORITY: &str = "https://login.microsoftonline.com/";

/// The sign-in of `tenant`. The scopes name Microsoft Graph, so no resource is asked for on its own.
fn sign_in(tenant: &str, scopes: &[String]) -> Option<Discovered> {
    is_entra_tenant(tenant).then(|| Discovered {
        resource: "https://graph.microsoft.com".to_owned(),
        issuer: format!("{AUTHORITY}{tenant}/v2.0"),
        authorization_endpoint: format!("{AUTHORITY}{tenant}/oauth2/v2.0/authorize"),
        token_endpoint: format!("{AUTHORITY}{tenant}/oauth2/v2.0/token"),
        registration_endpoint: None,
        revocation_endpoint: None,
        scopes: scopes.to_vec(),
        token_auth_methods: vec!["none".to_owned(), "client_secret_post".to_owned()],
        iss_parameter_supported: false,
        client_id_metadata_document_supported: false,
        policy: EndpointPolicy::PUBLIC,
    })
}

/// Entra refuses the RFC 8707 `resource` parameter beside scopes (AADSTS901002).
fn takes_no_resource(issuer: &str) -> bool {
    issuer.starts_with(AUTHORITY)
}

/// Removes `resource` from a token request to Entra.
pub(super) fn drop_resource(form: &mut Vec<(&str, &str)>, issuer: &str) {
    if takes_no_resource(issuer) {
        form.retain(|(name, _)| *name != "resource");
    }
}

/// Removes `resource` from an authorization URL of Entra.
pub(super) fn drop_resource_from_url(url: &mut url::Url, issuer: &str) {
    if !takes_no_resource(issuer) {
        return;
    }
    let kept: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(name, _)| name != "resource")
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect();
    url.query_pairs_mut().clear().extend_pairs(kept);
}

impl McpOAuthBroker {
    /// The fixed sign-in of a Microsoft 365 connector, or what the server at `server_url` advertises
    /// (guarded by the bounded unreachable-endpoint cooldown cache).
    pub(super) async fn discover_sign_in(
        &self,
        server: &str,
        server_url: &str,
        resource_metadata_hint: Option<&str>,
    ) -> Result<Discovered, McpOAuthErrorCode> {
        self.discover_sign_in_inner(server, server_url, resource_metadata_hint, false)
            .await
    }

    /// Like [`Self::discover_sign_in`], clearing any cached unreachable-endpoint cooldown first
    /// (for explicit retry or reconnect).
    pub(super) async fn discover_sign_in_fresh(
        &self,
        server: &str,
        server_url: &str,
        resource_metadata_hint: Option<&str>,
    ) -> Result<Discovered, McpOAuthErrorCode> {
        self.discover_sign_in_inner(server, server_url, resource_metadata_hint, true)
            .await
    }

    async fn discover_sign_in_inner(
        &self,
        server: &str,
        server_url: &str,
        resource_metadata_hint: Option<&str>,
        bypass_cooldown: bool,
    ) -> Result<Discovered, McpOAuthErrorCode> {
        let connector = self
            .declarative_connector(server)
            .map_err(|_| McpOAuthErrorCode::UnsafeEndpoint)?;
        match connector.map(|c| c.definition.auth) {
            Some(AuthSpec::Microsoft { tenant, scopes }) => {
                sign_in(&tenant, &scopes).ok_or(McpOAuthErrorCode::Discovery)
            }
            Some(_) => Err(McpOAuthErrorCode::OauthUnsupported),
            None => {
                discovery::discover_with_hint_cached(
                    &self.guard,
                    server_url,
                    resource_metadata_hint,
                    &self.discovery_cooldown,
                    bypass_cooldown,
                    &self.server_headers(server),
                )
                .await
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoints_belong_to_microsoft_for_every_tenant() {
        for tenant in [
            "common",
            "organizations",
            "11111111-2222-3333-4444-555555555555",
        ] {
            let d = sign_in(tenant, &["offline_access".to_owned()]).unwrap();
            for url in [&d.issuer, &d.authorization_endpoint, &d.token_endpoint] {
                let parsed = url::Url::parse(url).unwrap();
                assert_eq!(parsed.host_str(), Some("login.microsoftonline.com"));
                assert!(parsed.path().starts_with(&format!("/{tenant}/")), "{url}");
            }
        }
        for bad in ["", "..", "common/../evil", "contoso.com"] {
            assert!(sign_in(bad, &[]).is_none(), "{bad}");
        }
    }

    #[test]
    fn only_microsoft_requests_lose_the_resource() {
        let entra = "https://login.microsoftonline.com/common/v2.0";
        for (issuer, kept) in [
            (entra, false),
            ("https://login.microsoftonline.com.example.org/", true),
            ("https://auth.example.com", true),
        ] {
            let mut form = vec![("grant_type", "refresh_token"), ("resource", "r")];
            drop_resource(&mut form, issuer);
            assert_eq!(form.iter().any(|(n, _)| *n == "resource"), kept, "{issuer}");
            let mut url =
                url::Url::parse("https://x.example/a?scope=a+b&resource=r&state=s%26").unwrap();
            drop_resource_from_url(&mut url, issuer);
            let pairs: Vec<_> = url.query_pairs().into_owned().collect();
            assert_eq!(pairs.iter().any(|(n, _)| n == "resource"), kept);
            assert!(
                pairs.contains(&("scope".into(), "a b".into()))
                    && pairs.contains(&("state".into(), "s&".into()))
            );
        }
    }
}
