//! Bitbucket pull request writes (`apps/forge-helper/src/drivers/bitbucket-direct.ts`, adapted from v1
//! `BitbucketPullRequestApi.ts`): every request stays below the pull request's own API path, is never
//! redirected and never retried. Any failure after one is sent is an unknown outcome for the host.

use serde_json::{Value, json};

use super::super::super::{ForgeAuth, ForgeMethod, ForgeRequest};
use super::super::v1_wire::HttpPool;
use super::api::Bound;
use super::reads::encode_component;
use crate::forge::ForgeError;
use crate::forge::credentials::SecretKind;

pub(super) struct Direct<'a> {
    pub http: &'a HttpPool,
    pub bound: &'a Bound<'a>,
    pub repository: &'a str,
    pub number: i64,
}

impl Direct<'_> {
    fn pull_request_path(&self) -> Result<String, ForgeError> {
        let parts: Vec<&str> = self.repository.split('/').collect();
        if parts.len() != 2
            || parts
                .iter()
                .any(|part| part.is_empty() || *part == "." || *part == "..")
        {
            return Err(ForgeError::BadRequest);
        }
        Ok(format!(
            "/2.0/repositories/{}/{}/pullrequests/{}",
            encode_component(parts[0]),
            encode_component(parts[1]),
            self.number
        ))
    }

    fn auth(&self) -> Result<ForgeAuth, ForgeError> {
        let value = self.bound.credential.value();
        let account = self.bound.credential.account().unwrap_or("");
        if value.expose().is_empty()
            || (self.bound.field == SecretKind::ApiToken
                && super::super::v1_wire::js_trim(account).is_empty())
        {
            return Err(ForgeError::Unavailable);
        }
        Ok(match self.bound.field {
            SecretKind::ApiToken => ForgeAuth::basic(account, value),
            SecretKind::AccessToken => ForgeAuth::bearer(value),
        })
    }

    async fn send(
        &self,
        method: ForgeMethod,
        path: &str,
        body: Option<Value>,
    ) -> Result<Vec<u8>, ForgeError> {
        let origin = &self.bound.api_origin;
        let prefix = self.pull_request_path()?;
        let url = url::Url::parse(origin)
            .and_then(|base| base.join(path))
            .map_err(|_| ForgeError::BadRequest)?;
        if url.origin().ascii_serialization() != *origin || !url.path().starts_with(&prefix) {
            return Err(ForgeError::BadRequest);
        }
        let client = self.http.client(origin)?;
        let mut request = ForgeRequest::new(method, url)
            .auth(self.auth()?)
            .credential(self.bound.credential.identity())
            .header("accept", "*/*");
        if let Some(body) = body {
            request = request.body(
                serde_json::to_vec(&body).map_err(|_| ForgeError::Transport)?,
                "application/json",
            );
        }
        self.bound.credential.before_send(method)?;
        let response = match client.send(request).await {
            Ok(response) => response,
            Err(crate::forge::native::ForgeHttpError::Fenced(error)) => {
                self.bound.credential.not_sent(method);
                return Err(error);
            }
            Err(_) => return Err(ForgeError::Transport),
        };
        if !(200..300).contains(&response.status()) {
            return Err(ForgeError::Transport);
        }
        Ok(response.into_body())
    }

    /// One write; `{}` when it was accepted.
    pub(super) async fn write(&self, method: &str, input: &Value) -> Result<Value, ForgeError> {
        let base = url::Url::parse(&self.bound.api_origin).map_err(|_| ForgeError::Unavailable)?;
        if base.origin().ascii_serialization() != self.bound.api_origin
            || !matches!(base.scheme(), "http" | "https")
            || !base.username().is_empty()
            || base.password().is_some()
        {
            return Err(ForgeError::Unavailable);
        }
        let pr = self.pull_request_path()?;
        self.auth()?;
        let comment = |body: &Value| json!({"content": {"raw": body}});
        let field = |key: &str| input.get(key).cloned().unwrap_or(Value::Null);
        match method {
            "pr.run_action" => match input.get("action").and_then(Value::as_str) {
                Some("merge") => {
                    let strategy = match input.get("mergeMethod").and_then(Value::as_str) {
                        Some("squash") => "squash",
                        Some("rebase") => "rebase_fast_forward",
                        _ => "merge_commit",
                    };
                    self.send(
                        ForgeMethod::Post,
                        &format!("{pr}/merge"),
                        Some(json!({"merge_strategy": strategy})),
                    )
                    .await?;
                }
                Some("close") => {
                    self.send(ForgeMethod::Post, &format!("{pr}/decline"), None)
                        .await?;
                }
                _ => return Err(ForgeError::Unavailable),
            },
            "pr.update" => {
                let mut body = serde_json::Map::new();
                if let Some(title) = input.get("title") {
                    body.insert("title".into(), title.clone());
                }
                if let Some(description) = input.get("body") {
                    body.insert("description".into(), description.clone());
                }
                self.send(ForgeMethod::Put, &pr, Some(Value::Object(body)))
                    .await?;
            }
            "pr.comment" => {
                self.send(
                    ForgeMethod::Post,
                    &format!("{pr}/comments"),
                    Some(comment(&field("body"))),
                )
                .await?;
            }
            "pr.update_comment" => {
                let id = js_string(&field("commentId"));
                self.send(
                    ForgeMethod::Put,
                    &format!("{pr}/comments/{}", encode_component(&id)),
                    Some(comment(&field("body"))),
                )
                .await?;
            }
            "pr.reply_thread" => {
                let id = js_number(&field("threadId"))
                    .filter(|id| *id > 0)
                    .ok_or(ForgeError::BadRequest)?;
                let mut body = comment(&field("body"));
                body["parent"] = json!({"id": id});
                self.send(ForgeMethod::Post, &format!("{pr}/comments"), Some(body))
                    .await?;
            }
            "pr.set_thread_resolution" => {
                let id = js_string(&field("threadId"));
                let verb = if js_truthy(&field("resolved")) {
                    ForgeMethod::Post
                } else {
                    ForgeMethod::Delete
                };
                self.send(
                    verb,
                    &format!("{pr}/comments/{}/resolve", encode_component(&id)),
                    None,
                )
                .await?;
            }
            "pr.request_reviewers" => {
                let raw: Value =
                    serde_json::from_slice(&self.send(ForgeMethod::Get, &pr, None).await?)
                        .map_err(|_| ForgeError::Transport)?;
                let current = raw
                    .get("reviewers")
                    .and_then(Value::as_array)
                    .ok_or(ForgeError::Transport)?;
                let mut ids: Vec<String> = Vec::new();
                for uuid in current
                    .iter()
                    .filter_map(|reviewer| reviewer.get("uuid").and_then(Value::as_str))
                {
                    if !uuid.is_empty() && !ids.iter().any(|held| held == uuid) {
                        ids.push(uuid.to_owned());
                    }
                }
                let requested = js_truthy(&field("requested"));
                for reviewer in input
                    .get("reviewers")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    let id = js_string(&reviewer["id"]);
                    if requested {
                        if !ids.contains(&id) {
                            ids.push(id);
                        }
                    } else {
                        ids.retain(|held| *held != id);
                    }
                }
                let reviewers: Vec<Value> = ids.iter().map(|uuid| json!({"uuid": uuid})).collect();
                self.send(ForgeMethod::Put, &pr, Some(json!({"reviewers": reviewers})))
                    .await?;
            }
            "pr.submit_review" => {
                for item in input
                    .get("comments")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    let position = &item["position"];
                    let kind = position["kind"].as_str();
                    let line = if kind == Some("deleted")
                        || (kind == Some("context") && position["side"].as_str() == Some("left"))
                    {
                        json!({"from": position.get("oldLine").cloned().unwrap_or(Value::Null)})
                    } else {
                        json!({"to": position.get("newLine").cloned().unwrap_or(Value::Null)})
                    };
                    let mut inline =
                        json!({"path": item.get("path").cloned().unwrap_or(Value::Null)});
                    if let (Some(inline), Some(line)) = (inline.as_object_mut(), line.as_object()) {
                        for (key, value) in line {
                            if !value.is_null() {
                                inline.insert(key.clone(), value.clone());
                            }
                        }
                    }
                    let mut body = comment(&item.get("body").cloned().unwrap_or(Value::Null));
                    body["inline"] = inline;
                    self.send(ForgeMethod::Post, &format!("{pr}/comments"), Some(body))
                        .await?;
                }
                if let Some(text) = input.get("body").and_then(Value::as_str)
                    && !super::super::v1_wire::js_trim(text).is_empty()
                {
                    self.send(
                        ForgeMethod::Post,
                        &format!("{pr}/comments"),
                        Some(comment(&json!(text))),
                    )
                    .await?;
                }
                match input.get("verdict").and_then(Value::as_str) {
                    Some("approve") => {
                        self.send(ForgeMethod::Post, &format!("{pr}/approve"), None)
                            .await?;
                    }
                    Some("request-changes") => {
                        self.send(ForgeMethod::Post, &format!("{pr}/request-changes"), None)
                            .await?;
                    }
                    _ => {}
                }
            }
            _ => return Err(ForgeError::Unavailable),
        }
        Ok(json!({}))
    }
}

/// JavaScript's `String(value)` for the JSON values a write input carries.
fn js_string(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => "null".to_owned(),
        other => other.to_string(),
    }
}

/// JavaScript's `Number(value)` when it is a safe integer.
fn js_number(value: &Value) -> Option<i64> {
    let number = match value {
        Value::Number(number) => number.as_f64()?,
        Value::String(text) => {
            let text = super::super::v1_wire::js_trim(text);
            if text.is_empty() {
                0.0
            } else {
                text.parse::<f64>().ok()?
            }
        }
        Value::Bool(flag) => f64::from(u8::from(*flag)),
        Value::Null => 0.0,
        _ => return None,
    };
    (number.fract() == 0.0 && number.abs() <= 9_007_199_254_740_991.0).then_some(number as i64)
}

fn js_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|n| n != 0.0 && !n.is_nan()),
        Value::String(text) => !text.is_empty(),
        _ => true,
    }
}
