//! Requests to Grok's Cloud Agents API (version 1), with the account's API key.

use std::time::Duration;

use async_trait::async_trait;
use reqwest::header::ACCEPT;
use reqwest::{Method, RequestBuilder};
use serde_json::Value;

use crate::cloud::net::{CloudResponse, Failure};
use crate::drivers::{DriverCall, DriverError, variable};

/// The account's variable that holds an API key of the dashboard. The browser sign-in of the Grok program is not accepted there.
pub(super) const KEY: &str = "CURSOR_API_KEY";
const ROOT: &str = "https://api.cursor.com/v1";

/// The parts of a stream.
#[async_trait]
pub(super) trait Chunks: Send {
    async fn next(&mut self) -> Result<Option<Vec<u8>>, DriverError>;
}

/// How the driver reaches the API. Tests put a scripted Grok here.
#[async_trait]
pub(super) trait Api: Send + Sync {
    /// Sends one request and reads its JSON answer. A body makes it a POST.
    async fn ask(
        &self,
        call: &DriverCall<'_>,
        path: &str,
        body: Option<Value>,
        within: Duration,
    ) -> Result<Value, Failure>;

    /// Opens an event stream after the event from.
    async fn stream(
        &self,
        call: &DriverCall<'_>,
        path: &str,
        from: Option<&str>,
    ) -> Result<Box<dyn Chunks>, Failure>;
}

pub(super) struct Https;

/// The key, the time limit and the body of a request.
fn finished(
    request: RequestBuilder,
    key: &str,
    body: Option<&Value>,
    within: Duration,
) -> RequestBuilder {
    let request = request.bearer_auth(key).timeout(within);
    match body {
        Some(body) => request.json(body),
        None => request,
    }
}

fn unsent(error: DriverError) -> Failure {
    Failure {
        status: None,
        error,
    }
}

impl Https {
    async fn request(
        call: &DriverCall<'_>,
        path: &str,
        body: Option<&Value>,
        within: Duration,
    ) -> Result<RequestBuilder, Failure> {
        let key = variable(&call.target, KEY).ok_or_else(|| {
            let text = format!("This Grok account has no {KEY} variable.");
            unsent(DriverError::Refused(text))
        })?;
        call.keep_secret(&key);
        let method = if body.is_some() {
            Method::POST
        } else {
            Method::GET
        };
        let request = call.http.request(method, &format!("{ROOT}{path}")).await;
        let request = request.map_err(unsent)?;
        Ok(finished(request, &key, body, within.min(call.left())))
    }
}

#[async_trait]
impl Chunks for CloudResponse {
    async fn next(&mut self) -> Result<Option<Vec<u8>>, DriverError> {
        self.chunk().await
    }
}

#[async_trait]
impl Api for Https {
    async fn ask(
        &self,
        call: &DriverCall<'_>,
        path: &str,
        body: Option<Value>,
        within: Duration,
    ) -> Result<Value, Failure> {
        let request = Self::request(call, path, body.as_ref(), within).await?;
        let answer = call.http.try_send(request).await?;
        // The request was accepted, so an answer that cannot be read proves nothing.
        answer.json().await.map_err(unsent)
    }

    async fn stream(
        &self,
        call: &DriverCall<'_>,
        path: &str,
        from: Option<&str>,
    ) -> Result<Box<dyn Chunks>, Failure> {
        let mut request = Self::request(call, path, None, call.left()).await?;
        request = request.header(ACCEPT, "text/event-stream");
        if let Some(from) = from {
            request = request.header("Last-Event-ID", from);
        }
        Ok(Box::new(call.http.try_send(request).await?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_carries_the_key_in_its_header_only() {
        let start = |method| reqwest::Client::new().request(method, format!("{ROOT}/agents"));
        let body = serde_json::json!({ "agentId": "bc-1" });
        let within = Duration::from_secs(3);
        let post = finished(start(Method::POST), "key-1", Some(&body), within);
        let post = post.build().unwrap();
        assert_eq!(post.headers()["authorization"], "Bearer key-1");
        assert!(post.headers()["authorization"].is_sensitive());
        assert_eq!(post.url().as_str(), "https://api.cursor.com/v1/agents");
        let sent = post.body().and_then(reqwest::Body::as_bytes).unwrap();
        assert_eq!(serde_json::from_slice::<Value>(sent).unwrap(), body);
        assert_eq!(post.timeout(), Some(&within));
        let get = finished(start(Method::GET), "key-1", None, within);
        assert!(get.build().unwrap().body().is_none());
    }
}
