//! Requests to Grok's Cloud Agents API (version 1), with the account's API key.

use std::time::Duration;

use async_trait::async_trait;
use reqwest::Method;
use reqwest::header::ACCEPT;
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

fn unsent(error: DriverError) -> Failure {
    Failure {
        status: None,
        error,
    }
}

impl Https {
    async fn request(
        call: &DriverCall<'_>,
        method: Method,
        path: &str,
    ) -> Result<reqwest::RequestBuilder, Failure> {
        let key = variable(&call.target, KEY).ok_or_else(|| {
            let text = format!("This Grok account has no {KEY} variable.");
            unsent(DriverError::Refused(text))
        })?;
        call.keep_secret(&key);
        let request = call.http.request(method, &format!("{ROOT}{path}")).await;
        Ok(request.map_err(unsent)?.bearer_auth(key))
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
        let method = if body.is_some() {
            Method::POST
        } else {
            Method::GET
        };
        let mut request = Self::request(call, method, path).await?;
        request = request.timeout(within.min(call.left()));
        if let Some(body) = body {
            request = request.json(&body);
        }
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
        let mut request = Self::request(call, Method::GET, path).await?;
        request = request.header(ACCEPT, "text/event-stream");
        if let Some(from) = from {
            request = request.header("Last-Event-ID", from);
        }
        Ok(Box::new(call.http.try_send(request).await?))
    }
}
