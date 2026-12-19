//! Conversions between the stored scheduled task model and its `goat2_contracts` wire types.

use super::*;

impl From<goat2_contracts::ScheduledTaskNotificationPolicy> for StoredNotificationPolicy {
    fn from(value: goat2_contracts::ScheduledTaskNotificationPolicy) -> Self {
        match value {
            goat2_contracts::ScheduledTaskNotificationPolicy::AllRuns => Self::AllRuns,
            goat2_contracts::ScheduledTaskNotificationPolicy::FailedRunsOnly => {
                Self::FailedRunsOnly
            }
            goat2_contracts::ScheduledTaskNotificationPolicy::ImportantUpdates => {
                Self::ImportantUpdates
            }
        }
    }
}

impl From<StoredNotificationPolicy> for goat2_contracts::ScheduledTaskNotificationPolicy {
    fn from(value: StoredNotificationPolicy) -> Self {
        match value {
            StoredNotificationPolicy::AllRuns => Self::AllRuns,
            StoredNotificationPolicy::FailedRunsOnly => Self::FailedRunsOnly,
            StoredNotificationPolicy::ImportantUpdates => Self::ImportantUpdates,
        }
    }
}

impl From<LastRunStatus> for goat2_contracts::ScheduledTaskLastRunStatus {
    fn from(value: LastRunStatus) -> Self {
        match value {
            LastRunStatus::Never => Self::Never,
            LastRunStatus::Running => Self::Running,
            LastRunStatus::Succeeded => Self::Succeeded,
            LastRunStatus::Failed => Self::Failed,
        }
    }
}

impl From<goat2_contracts::ScheduledTaskSchedule> for StoredSchedule {
    fn from(value: goat2_contracts::ScheduledTaskSchedule) -> Self {
        match value {
            goat2_contracts::ScheduledTaskSchedule::Interval { every_ms } => {
                Self::Interval { every_ms }
            }
            goat2_contracts::ScheduledTaskSchedule::FixedTime {
                time_of_day,
                weekdays,
            } => Self::FixedTime {
                time_of_day,
                weekdays,
            },
            goat2_contracts::ScheduledTaskSchedule::Webhook {
                signature,
                max_delivery_age_minutes,
                dedupe,
                filters,
                allow_checks_without_pull_request,
                capture_mode,
            } => Self::Webhook {
                signature: signature.map(|s| StoredWebhookSignature {
                    header: s.header,
                    prefix: s.prefix,
                    encoding: s.encoding,
                    required: s.required,
                    secret_set: s.secret_set || s.secret.as_deref().is_some_and(|v| !v.is_empty()),
                    secret_ref: s.secret_ref,
                    scheme: s.scheme.map(|scheme| {
                        match scheme {
                            goat2_contracts::ScheduledTaskWebhookScheme::Hmac => "hmac",
                            goat2_contracts::ScheduledTaskWebhookScheme::Github => "github",
                            goat2_contracts::ScheduledTaskWebhookScheme::Slack => "slack",
                            goat2_contracts::ScheduledTaskWebhookScheme::StandardWebhooks => {
                                "standard_webhooks"
                            }
                        }
                        .to_owned()
                    }),
                }),
                max_delivery_age_minutes,
                dedupe: dedupe.map(|d| StoredWebhookDedupe {
                    replay_key: d.replay_key,
                    coalesce_key: d.coalesce_key,
                    coalesce_window_seconds: d.coalesce_window_seconds,
                }),
                filters: filters.map(|list| {
                    list.into_iter()
                        .map(|f| StoredWebhookFilter {
                            path: f.path,
                            op: match f.op {
                                goat2_contracts::ScheduledTaskWebhookFilterOp::Equals => {
                                    StoredWebhookFilterOp::Equals
                                }
                                goat2_contracts::ScheduledTaskWebhookFilterOp::NotEquals => {
                                    StoredWebhookFilterOp::NotEquals
                                }
                                goat2_contracts::ScheduledTaskWebhookFilterOp::StartsWith => {
                                    StoredWebhookFilterOp::StartsWith
                                }
                                goat2_contracts::ScheduledTaskWebhookFilterOp::In => {
                                    StoredWebhookFilterOp::In
                                }
                                goat2_contracts::ScheduledTaskWebhookFilterOp::Exists => {
                                    StoredWebhookFilterOp::Exists
                                }
                            },
                            value: f.value,
                        })
                        .collect()
                }),
                allow_checks_without_pull_request,
                capture_mode,
            },
            goat2_contracts::ScheduledTaskSchedule::McpEvent {
                server,
                event_kind,
                filter,
            } => Self::McpEvent {
                server,
                event_kind: event_kind.into(),
                filter: filter.map(|f| StoredMcpEventFilter {
                    method: f.method,
                    uri_prefix: f.uri_prefix,
                    payload: f
                        .payload
                        .map(|list| list.into_iter().map(StoredWebhookFilter::from).collect()),
                }),
            },
            goat2_contracts::ScheduledTaskSchedule::ThreadEvent { event_kind, filter } => {
                Self::ThreadEvent {
                    event_kind: event_kind.into(),
                    filter: filter.map(|f| StoredThreadEventFilter {
                        payload: f
                            .payload
                            .map(|list| list.into_iter().map(StoredWebhookFilter::from).collect()),
                    }),
                }
            }
        }
    }
}

impl From<StoredSchedule> for goat2_contracts::ScheduledTaskSchedule {
    fn from(value: StoredSchedule) -> Self {
        match value {
            StoredSchedule::Interval { every_ms } => Self::Interval { every_ms },
            StoredSchedule::FixedTime {
                time_of_day,
                weekdays,
            } => Self::FixedTime {
                time_of_day,
                weekdays,
            },
            StoredSchedule::Webhook {
                signature,
                max_delivery_age_minutes,
                dedupe,
                filters,
                allow_checks_without_pull_request,
                capture_mode: _,
            } => Self::Webhook {
                // `scheme`, `secret` and `captureMode` are write-only on the wire (older decoders
                // deny unknown fields); the view carries `webhookAuth` and `captureMode`.
                signature: signature.map(|s| goat2_contracts::ScheduledTaskWebhookSignature {
                    header: s.header,
                    prefix: s.prefix,
                    encoding: s.encoding,
                    required: s.required,
                    secret_set: s.secret_set,
                    secret_ref: s.secret_ref,
                    scheme: None,
                    secret: None,
                }),
                max_delivery_age_minutes,
                dedupe: dedupe.map(|d| goat2_contracts::ScheduledTaskWebhookDedupe {
                    replay_key: d.replay_key,
                    coalesce_key: d.coalesce_key,
                    coalesce_window_seconds: d.coalesce_window_seconds,
                }),
                filters: filters.map(|list| {
                    list.into_iter()
                        .map(|f| goat2_contracts::ScheduledTaskWebhookFilter {
                            path: f.path,
                            op: match f.op {
                                StoredWebhookFilterOp::Equals => {
                                    goat2_contracts::ScheduledTaskWebhookFilterOp::Equals
                                }
                                StoredWebhookFilterOp::NotEquals => {
                                    goat2_contracts::ScheduledTaskWebhookFilterOp::NotEquals
                                }
                                StoredWebhookFilterOp::StartsWith => {
                                    goat2_contracts::ScheduledTaskWebhookFilterOp::StartsWith
                                }
                                StoredWebhookFilterOp::In => {
                                    goat2_contracts::ScheduledTaskWebhookFilterOp::In
                                }
                                StoredWebhookFilterOp::Exists => {
                                    goat2_contracts::ScheduledTaskWebhookFilterOp::Exists
                                }
                            },
                            value: f.value,
                        })
                        .collect()
                }),
                allow_checks_without_pull_request,
                capture_mode: None,
            },
            StoredSchedule::McpEvent {
                server,
                event_kind,
                filter,
            } => Self::McpEvent {
                server,
                event_kind: event_kind.into(),
                filter: filter.map(|f| goat2_contracts::ScheduledTaskMcpEventFilter {
                    method: f.method,
                    uri_prefix: f.uri_prefix,
                    payload: f.payload.map(|list| {
                        list.into_iter()
                            .map(goat2_contracts::ScheduledTaskWebhookFilter::from)
                            .collect()
                    }),
                }),
            },
            StoredSchedule::ThreadEvent { event_kind, filter } => Self::ThreadEvent {
                event_kind: event_kind.into(),
                filter: filter.map(|f| goat2_contracts::ScheduledTaskThreadEventFilter {
                    payload: f.payload.map(|list| {
                        list.into_iter()
                            .map(goat2_contracts::ScheduledTaskWebhookFilter::from)
                            .collect()
                    }),
                }),
            },
        }
    }
}

impl From<goat2_contracts::ScheduledTaskMcpEventKind> for StoredMcpEventKind {
    fn from(value: goat2_contracts::ScheduledTaskMcpEventKind) -> Self {
        use goat2_contracts::ScheduledTaskMcpEventKind as K;
        match value {
            K::ToolsListChanged => Self::ToolsListChanged,
            K::ResourcesUpdated => Self::ResourcesUpdated,
            K::ResourcesListChanged => Self::ResourcesListChanged,
            K::PromptsListChanged => Self::PromptsListChanged,
            K::ServerStateChanged => Self::ServerStateChanged,
            K::ToolApprovalBlocked => Self::ToolApprovalBlocked,
            K::Notification => Self::Notification,
        }
    }
}

impl From<StoredMcpEventKind> for goat2_contracts::ScheduledTaskMcpEventKind {
    fn from(value: StoredMcpEventKind) -> Self {
        use StoredMcpEventKind as K;
        match value {
            K::ToolsListChanged => Self::ToolsListChanged,
            K::ResourcesUpdated => Self::ResourcesUpdated,
            K::ResourcesListChanged => Self::ResourcesListChanged,
            K::PromptsListChanged => Self::PromptsListChanged,
            K::ServerStateChanged => Self::ServerStateChanged,
            K::ToolApprovalBlocked => Self::ToolApprovalBlocked,
            K::Notification => Self::Notification,
        }
    }
}

impl From<goat2_contracts::ScheduledTaskWebhookFilter> for StoredWebhookFilter {
    fn from(f: goat2_contracts::ScheduledTaskWebhookFilter) -> Self {
        use goat2_contracts::ScheduledTaskWebhookFilterOp as Op;
        Self {
            path: f.path,
            op: match f.op {
                Op::Equals => StoredWebhookFilterOp::Equals,
                Op::NotEquals => StoredWebhookFilterOp::NotEquals,
                Op::StartsWith => StoredWebhookFilterOp::StartsWith,
                Op::In => StoredWebhookFilterOp::In,
                Op::Exists => StoredWebhookFilterOp::Exists,
            },
            value: f.value,
        }
    }
}

impl From<StoredWebhookFilter> for goat2_contracts::ScheduledTaskWebhookFilter {
    fn from(f: StoredWebhookFilter) -> Self {
        use goat2_contracts::ScheduledTaskWebhookFilterOp as Op;
        Self {
            path: f.path,
            op: match f.op {
                StoredWebhookFilterOp::Equals => Op::Equals,
                StoredWebhookFilterOp::NotEquals => Op::NotEquals,
                StoredWebhookFilterOp::StartsWith => Op::StartsWith,
                StoredWebhookFilterOp::In => Op::In,
                StoredWebhookFilterOp::Exists => Op::Exists,
            },
            value: f.value,
        }
    }
}

impl From<LastRunRecord> for goat2_contracts::ScheduledTaskLastRun {
    fn from(value: LastRunRecord) -> Self {
        Self {
            firing_id: value.firing_id,
            run_id: value.run_id,
            thread_id: value.thread_id,
            status: value.status,
            dispatch_status: value.dispatch_status,
            requested_at: value.requested_at,
            dispatched_at: value.dispatched_at,
            completed_at: value.completed_at,
            error: value.error,
            notification_suppressed: value.notification_suppressed,
        }
    }
}

impl From<TaskView> for goat2_contracts::ScheduledTaskView {
    fn from(value: TaskView) -> Self {
        Self {
            routine_mode: value.routine_mode,
            scheduled_task_id: value.scheduled_task_id,
            title: value.title,
            prompt: value.prompt,
            enabled: value.enabled,
            project_id: value.project_id,
            bound_thread_id: value.bound_thread_id,
            fresh_session: value.fresh_session,
            schedule: value.schedule.into(),
            notification_policy: value.notification_policy.into(),
            next_run_at: value.next_run_at,
            last_run_status: value.last_run_status.into(),
            last_run: value.last_run.map(Into::into),
            recent_runs: value.recent_runs.into_iter().map(Into::into).collect(),
            recent_runs_incomplete: value.recent_runs_incomplete,
            last_run_error: value.last_run_error,
            run_count: value.run_count,
            last_run_at: value.last_run_at,
            webhook_url: value.webhook_url,
            webhook_url_unavailable_reason: value.webhook_url_unavailable_reason,
            webhook_signature: value.webhook_signature,
            webhook_signature_secret_ref: value.webhook_signature_secret_ref,
            webhook_auth: value.webhook_auth,
            webhook_path: value.webhook_path.map(|p| p.0),
            capture_mode: value.capture_mode,
            gate_script: value.gate_script,
            gate_timeout_ms: value.gate_timeout_ms.and_then(|ms| u32::try_from(ms).ok()),
        }
    }
}

impl From<RunNowOutcome> for goat2_contracts::ScheduledTaskRunResult {
    fn from(value: RunNowOutcome) -> Self {
        Self {
            scheduled_task_id: value.scheduled_task_id,
            firing_id: value.firing_id,
            thread_id: value.thread_id,
            link: value.link,
            run_id: value.run_id,
            dispatch_status: value.dispatch_status,
            task: value.task.into(),
        }
    }
}
