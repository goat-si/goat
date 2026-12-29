//! [Ctx]'s sibling admission, the REST and GraphQL requests and the helper's direct log fetches.

use super::*;

impl Ctx {
    /// Admit siblings before sending any request, matching `Promise.all` so one rate limit
    /// cannot block peers. Use [Ctx::with_ticket] in recorded order. A held ticket refuses its
    /// first request without sending.
    pub fn admit_together(&self, admissions: &[Admission]) -> Vec<Ticket> {
        admissions
            .iter()
            .map(|admission| {
                let key = RequestKey {
                    host: self.host.clone(),
                    scope: self.scope().to_owned(),
                    operation: operation_label(admission.operation),
                    resource: admission.resource,
                    allow_reserve: admission.allow_reserve || self.interactive,
                    route: None,
                };
                Ticket(self.admit(&key))
            })
            .collect()
    }

    /// The same call context whose first request uses `ticket` (later requests admit normally).
    pub fn with_ticket(&self, ticket: Ticket) -> Ctx {
        Ctx {
            host: self.host.clone(),
            urls: self.urls.clone(),
            identity: self.identity.clone(),
            pinned: Pinned {
                host: self.pinned.host.clone(),
                token: self.pinned.token.clone(),
                fingerprint: self.pinned.fingerprint.clone(),
            },
            shared: self.shared.clone(),
            fence: self.fence.clone(),
            ticket: std::sync::Mutex::new(Some(ticket)),
            interactive: self.interactive,
            receipts: self.receipts.clone(),
        }
    }

    /// As in v1 `Interactive`, every page may spend the 10% reserve.
    pub fn interactive(&self) -> Ctx {
        Ctx {
            host: self.host.clone(),
            urls: self.urls.clone(),
            identity: self.identity.clone(),
            pinned: Pinned {
                host: self.pinned.host.clone(),
                token: self.pinned.token.clone(),
                fingerprint: self.pinned.fingerprint.clone(),
            },
            shared: self.shared.clone(),
            fence: self.fence.clone(),
            ticket: std::sync::Mutex::new(None),
            interactive: true,
            receipts: self.receipts.clone(),
        }
    }

    /// `fetchLogLocation` uses the pinned token to read a 302 Location without following it.
    /// This direct GET bypasses admission and spend and has a 15s deadline.
    pub async fn log_location(&self, route: &str) -> Result<(u16, Option<String>), GhError> {
        if self.shared.socket_configured().await {
            return Err(GhError::SocketUnsupported);
        }
        let path = self.urls.rest_path(route);
        let request = self
            .request(Api::Rest, ForgeMethod::Get, &path)?
            .header("accept", REST_ACCEPT)
            .manual_redirects();
        self.check_fence()?;
        let client = self.shared.client(Api::Rest, &self.urls.origin)?;
        let response = tokio::time::timeout(Duration::from_secs(15), client.send(request))
            .await
            .map_err(|_| GhError::Request)?
            .map_err(|_| GhError::Request)?;
        let location = (response.status() == 302)
            .then(|| response.header("location").map(str::to_owned))
            .flatten();
        Ok((response.status(), location))
    }

    /// Fetch a signed HTTP(S) URL once in 15s without auth, embedded credentials or redirects.
    /// The caller restricts hosts. Report truncation at `max_bytes`.
    pub async fn storage_get(
        &self,
        url: &str,
        max_bytes: usize,
    ) -> Result<(u16, Vec<u8>, bool), GhError> {
        let parsed = url::Url::parse(url).map_err(|_| GhError::Request)?;
        if !matches!(parsed.scheme(), "https" | "http")
            || !parsed.username().is_empty()
            || parsed.password().is_some()
        {
            return Err(GhError::Request);
        }
        let origin = parsed.origin().ascii_serialization();
        // Stream up to the limit and detect overflow without buffering the full body.
        let config = ForgeHttpConfig {
            timeout: Duration::from_secs(15),
            read_retries: 0,
            max_body_bytes: max_bytes,
            ..self.shared.config.clone()
        };
        let client = ForgeHttpClient::new(&origin, config).map_err(|_| GhError::Request)?;
        let response = match client.send(ForgeRequest::get(parsed)).await {
            Ok(response) => response,
            // Assume only successful bodies exceed the cap, as the helper checked `ok` first.
            Err(ForgeHttpError::BodyTooLarge) => return Ok((200, Vec::new(), true)),
            Err(_) => return Err(GhError::Request),
        };
        let status = response.status();
        let mut body = response.into_body();
        let truncated = body.len() > max_bytes;
        body.truncate(max_bytes);
        Ok((status, body, truncated))
    }

    /// Pass the reserve and pauses for one request now (a refusal counts as held spend).
    pub(super) fn admit(&self, key: &RequestKey) -> Result<super::super::policy::Leases, GhError> {
        self.shared
            .policy
            .admit(key, self.now())
            .map_err(|paused| GhError::RateLimited {
                retry_at: Some(paused.retry_at),
                held: true,
            })
    }

    fn request(&self, api: Api, method: ForgeMethod, path: &str) -> Result<ForgeRequest, GhError> {
        let client = self.shared.client(api, &self.urls.origin)?;
        let url = client.url(path).map_err(|_| GhError::Request)?;
        Ok(ForgeRequest::new(method, url)
            .auth(ForgeAuth::bearer(&self.pinned.token))
            .header("x-github-api-version", API_VERSION)
            .credential(&self.identity))
    }

    /// One REST request (v1 `GitHubRest.rest`).
    pub async fn rest(&self, input: Rest) -> Result<RestReply, GhError> {
        let path = self.urls.rest_path(&input.route);
        let pathname = path.split('?').next().unwrap_or_default().to_owned();
        let method_name = method_name(input.method);
        let key = RequestKey {
            host: self.host.clone(),
            scope: self.scope().to_owned(),
            operation: operation_label(input.operation),
            resource: Resource::for_rest_path(&pathname),
            allow_reserve: input.allow_reserve || self.interactive,
            route: Some(rest_route_template(method_name, &pathname)),
        };
        let mut request = self
            .request(Api::Rest, input.method, &path)?
            .header("accept", input.accept.unwrap_or(REST_ACCEPT));
        if let Some(body) = &input.body {
            request = request.json(body);
        }
        if input.conditional {
            request = request.conditional();
        }
        let mutation = !input.method.is_read();
        let (response, leases) = self
            .send(Api::Rest, &key, request, input.timeout, mutation, None)
            .await?;
        let status = response.status();
        let headers = response.headers().clone();
        let not_modified = response.from_cache();
        let mut body = response.into_body();
        let truncated = body.len() > input.max_bytes;
        body.truncate(input.max_bytes);
        let text = String::from_utf8_lossy(&body);
        let tag = if is_rate_limited(status, &headers, None, &text) {
            AnswerTag::RateLimited(rate_limit_kind(&headers, &text, None))
        } else if status == 401 {
            AnswerTag::Unauthorized
        } else if status == 404 {
            AnswerTag::NotFound
        } else if (200..300).contains(&status) {
            AnswerTag::Ok
        } else {
            AnswerTag::Failed
        };
        let messages = if tag == AnswerTag::Failed {
            rest_error_messages(&text)
        } else {
            Vec::new()
        };
        let policy_status = if not_modified { 304 } else { status };
        self.shared
            .policy
            .settle(
                &key,
                leases,
                Answer {
                    tag,
                    status: policy_status,
                    headers: &headers,
                    graphql_cost: None,
                },
                self.now(),
            )
            .map_err(|paused| GhError::RateLimited {
                retry_at: Some(paused.retry_at),
                held: false,
            })?;
        match tag {
            AnswerTag::Ok => Ok(RestReply {
                status,
                headers,
                body,
                truncated,
            }),
            AnswerTag::Unauthorized => Err(GhError::Unauthorized),
            AnswerTag::NotFound => Err(GhError::NotFound {
                messages: Vec::new(),
            }),
            AnswerTag::RateLimited(_) => Err(GhError::RateLimited {
                retry_at: None,
                held: false,
            }),
            AnswerTag::Failed => Err(GhError::Failed {
                status,
                messages,
                types: Vec::new(),
                paths: Vec::new(),
            }),
        }
    }

    /// One GraphQL operation (v1 `GitHubGraphQlAuth` + `call`): the answer's `data` without
    /// `goatRateLimit`. Any GraphQL error fails: NOT_FOUND on a lookup only is [GhError::NotFound].
    pub async fn graphql(&self, input: Graphql) -> Result<Value, GhError> {
        let key = self.graphql_key(&input);
        self.graphql_admitted(input, key, None).await
    }

    /// Admit all `Promise.all` siblings before any reply can rate-limit the rest. Send
    /// sequentially and return results in input order.
    pub async fn graphql_all(&self, inputs: Vec<Graphql>) -> Vec<Result<Value, GhError>> {
        let mut ticket = self
            .ticket
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        let admitted: Vec<_> = inputs
            .into_iter()
            .map(|input| {
                let key = self.graphql_key(&input);
                let leases = ticket
                    .take()
                    .map_or_else(|| self.admit(&key), |Ticket(result)| result);
                (input, key, leases)
            })
            .collect();
        let mut answers = Vec::with_capacity(admitted.len());
        for (input, key, leases) in admitted {
            answers.push(match leases {
                Ok(leases) => self.graphql_admitted(input, key, Some(leases)).await,
                Err(error) => Err(error),
            });
        }
        answers
    }

    fn graphql_key(&self, input: &Graphql) -> RequestKey {
        RequestKey {
            host: self.host.clone(),
            scope: self.scope().to_owned(),
            operation: operation_label(input.operation),
            resource: Resource::Graphql,
            allow_reserve: input.allow_reserve || self.interactive,
            route: None,
        }
    }

    async fn graphql_admitted(
        &self,
        input: Graphql,
        key: RequestKey,
        admitted: Option<super::super::policy::Leases>,
    ) -> Result<Value, GhError> {
        let mut payload = json!({"query": input.document, "variables": input.variables});
        if let Some(name) = input.operation_name {
            payload["operationName"] = json!(name);
        }
        let request = self
            .request(Api::Graphql, ForgeMethod::Post, self.urls.graphql_path)?
            .header("accept", GRAPHQL_ACCEPT)
            .json(&payload);
        let mutation = !input.document.trim_start().starts_with("query")
            && !input.document.trim_start().starts_with('{');
        let (response, leases) = self
            .send(
                Api::Graphql,
                &key,
                request,
                DEFAULT_TIMEOUT,
                mutation,
                admitted,
            )
            .await?;
        let status = response.status();
        let headers = response.headers().clone();
        let body = response.into_body();
        let truncated = body.len() > input.max_bytes;
        let parsed: Option<Value> = if truncated {
            None
        } else {
            serde_json::from_slice(&body).ok()
        };
        let text = String::from_utf8_lossy(&body);
        let errors: Vec<Value> = parsed
            .as_ref()
            .and_then(|v| v.get("errors"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let has_errors = parsed
            .as_ref()
            .is_some_and(|v| v.get("errors").is_some_and(|e| !e.is_null()));
        let views: Vec<GraphqlErrorView<'_>> = errors
            .iter()
            .map(|e| GraphqlErrorView {
                kind: e.get("type").and_then(Value::as_str),
                message: e.get("message").and_then(Value::as_str),
            })
            .collect();
        let error_views = has_errors.then_some(views.as_slice());
        let ok_status = (200..300).contains(&status);
        let tag = if is_rate_limited(
            status,
            &headers,
            error_views,
            if ok_status { "" } else { &text },
        ) {
            AnswerTag::RateLimited(rate_limit_kind(
                &headers,
                if ok_status { "" } else { &text },
                error_views,
            ))
        } else if !ok_status && status == 401 {
            AnswerTag::Unauthorized
        } else if !ok_status && status == 404 {
            AnswerTag::NotFound
        } else if !ok_status {
            AnswerTag::Failed
        } else {
            AnswerTag::Ok
        };
        let mut data = parsed
            .as_ref()
            .and_then(|v| v.get("data"))
            .cloned()
            .unwrap_or(Value::Null);
        let mut cost = None;
        if let Some(object) = data.as_object_mut()
            && let Some(rate) = object.remove(RATE_LIMIT_ALIAS)
        {
            cost = rate
                .get("cost")
                .and_then(Value::as_u64)
                .filter(|c| *c <= 9_007_199_254_740_991);
        }
        self.shared
            .policy
            .settle(
                &key,
                leases,
                Answer {
                    tag,
                    status,
                    headers: &headers,
                    graphql_cost: cost,
                },
                self.now(),
            )
            .map_err(|paused| GhError::RateLimited {
                retry_at: Some(paused.retry_at),
                held: false,
            })?;
        match tag {
            AnswerTag::RateLimited(_) => {
                return Err(GhError::RateLimited {
                    retry_at: None,
                    held: false,
                });
            }
            AnswerTag::Unauthorized => return Err(GhError::Unauthorized),
            AnswerTag::NotFound => {
                return Err(GhError::NotFound {
                    messages: Vec::new(),
                });
            }
            AnswerTag::Failed => {
                return Err(GhError::Failed {
                    status,
                    messages: Vec::new(),
                    types: Vec::new(),
                    paths: Vec::new(),
                });
            }
            AnswerTag::Ok => {}
        }
        if truncated || parsed.is_none() {
            return Err(GhError::Failed {
                status,
                messages: Vec::new(),
                types: Vec::new(),
                paths: Vec::new(),
            });
        }
        if has_errors
            && input.tolerate_missing_pull_ref
            && !errors.is_empty()
            && errors.iter().all(|error| {
                error.get("type").and_then(Value::as_str) == Some("NOT_FOUND")
                    && error.get("path")
                        == Some(&json!(["repository", "pullRequest", "baseRef", "compare"]))
            })
        {
            return Ok(data);
        }
        if has_errors {
            let messages = errors
                .iter()
                .map(|e| {
                    let message = e.get("message").and_then(Value::as_str).unwrap_or_default();
                    match e.get("path").and_then(Value::as_array) {
                        Some(path) if !path.is_empty() => format!(
                            "{message} (at {})",
                            path.iter()
                                .map(|p| p.as_str().map_or_else(|| p.to_string(), str::to_owned))
                                .collect::<Vec<_>>()
                                .join(".")
                        ),
                        _ => message.to_owned(),
                    }
                })
                .collect();
            if errors.iter().all(not_found_on_lookup) {
                return Err(GhError::NotFound { messages });
            }
            return Err(GhError::Failed {
                status,
                messages,
                types: errors
                    .iter()
                    .map(|e| e.get("type").and_then(Value::as_str).map(str::to_owned))
                    .collect(),
                paths: errors
                    .iter()
                    .map(|e| e.get("path").and_then(Value::as_array).cloned())
                    .collect(),
            });
        }
        Ok(data)
    }
}

/// v1 `isNotFoundOnly` for one error: NOT_FOUND on a root field (and its list items),
/// `repository.pullRequest` or `repository.issueOrPullRequest`.
fn not_found_on_lookup(error: &Value) -> bool {
    if error.get("type").and_then(Value::as_str) != Some("NOT_FOUND") {
        return false;
    }
    let Some(path) = error.get("path").and_then(Value::as_array) else {
        return true;
    };
    path.iter().skip(1).all(Value::is_number)
        || (path.len() == 2
            && path[0].as_str() == Some("repository")
            && matches!(path[1].as_str(), Some("pullRequest" | "issueOrPullRequest")))
}

/// v1 `restErrorMessages`: `message` and each error's message (or `field code`).
fn rest_error_messages(body: &str) -> Vec<String> {
    let Ok(value) = serde_json::from_str::<Value>(body) else {
        return Vec::new();
    };
    let mut messages = Vec::new();
    if let Some(message) = value.get("message").and_then(Value::as_str) {
        messages.push(message.to_owned());
    }
    for error in value
        .get("errors")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(text) = error.as_str() {
            messages.push(text.to_owned());
        } else if let Some(message) = error.get("message").and_then(Value::as_str) {
            messages.push(message.to_owned());
        } else if let (Some(field), Some(code)) = (
            error.get("field").and_then(Value::as_str),
            error.get("code").and_then(Value::as_str),
        ) {
            messages.push(format!("{field} {code}"));
        }
    }
    messages
}

fn method_name(method: ForgeMethod) -> &'static str {
    match method {
        ForgeMethod::Get => "GET",
        ForgeMethod::Head => "HEAD",
        ForgeMethod::Post => "POST",
        ForgeMethod::Put => "PUT",
        ForgeMethod::Patch => "PATCH",
        ForgeMethod::Delete => "DELETE",
    }
}
