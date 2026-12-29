//! `ClientFrame` variants, part 9 of 10: scheduled tasks, SSH, tailnet, code join, identity, fleet update and dev import. Each part appends its variants and passes
//! them on; the last part calls `client_frame_enum!` in `subscribe.rs`, which declares the enum.

macro_rules! client_frame_remote_access {
    ($($variants:tt)*) => {
        client_frame_pull_request_writes! {
            $($variants)*
            /// List scheduled tasks on this host (or on `machine`), optionally filtered by `projectId`.
            #[serde(deserialize_with = "closed_list_scheduled_tasks")]
            #[schemars(extend("additionalProperties" = false))]
            ListScheduledTasks {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(length(min = 1, max = 256))]
                project_id: Option<String>,
                /// Routines on another computer (only sent when `host_status.remoteRoutines`): that computer answers.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Create a persistent scheduled task on this host, or on `machine` (interval and fixed time only there).
            #[serde(deserialize_with = "closed_create_scheduled_task")]
            #[schemars(extend("additionalProperties" = false))]
            CreateScheduledTask {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(length(min = 1, max = 256))]
                project_id: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(length(min = 1, max = 200))]
                title: Option<String>,
                #[schemars(length(min = 1, max = 120_000))]
                prompt: String,
                schedule: crate::ScheduledTaskSchedule,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                notification_policy: Option<crate::ScheduledTaskNotificationPolicy>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                enabled: Option<bool>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(length(min = 1, max = 256))]
                bound_thread_id: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                fresh_session: Option<bool>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(length(min = 1, max = 4000))]
                gate_script: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(range(min = 100, max = 120_000))]
                gate_timeout_ms: Option<u32>,
                /// Routines on another computer (only sent when `host_status.remoteRoutines`): that computer answers.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
                /// When the routine ends: an RFC 3339 time with an offset. It then turns itself off.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "String", regex(pattern = crate::serde_util::RFC3339_PATTERN))]
                expires_at: Option<String>,
            },
            /// Partially update an existing scheduled task on this host, or on `machine`.
            #[serde(deserialize_with = "closed_update_scheduled_task")]
            #[schemars(extend("additionalProperties" = false))]
            UpdateScheduledTask {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[schemars(length(min = 1, max = 256))]
                scheduled_task_id: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(length(min = 1, max = 200))]
                title: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(length(min = 1, max = 120_000))]
                prompt: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                schedule: Option<crate::ScheduledTaskSchedule>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                notification_policy: Option<crate::ScheduledTaskNotificationPolicy>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                enabled: Option<bool>,
                #[serde(
                    default,
                    deserialize_with = "crate::serde_util::present_nullable",
                    skip_serializing_if = "Option::is_none"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::serde_util::Nullable<String>")]
                bound_thread_id: Option<Option<String>>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                fresh_session: Option<bool>,
                #[serde(
                    default,
                    deserialize_with = "crate::serde_util::present_nullable",
                    skip_serializing_if = "Option::is_none"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::serde_util::Nullable<String>")]
                gate_script: Option<Option<String>>,
                #[serde(
                    default,
                    deserialize_with = "crate::serde_util::present_nullable",
                    skip_serializing_if = "Option::is_none"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::serde_util::Nullable<u32>")]
                gate_timeout_ms: Option<Option<u32>>,
                /// Routines on another computer (only sent when `host_status.remoteRoutines`): that computer answers.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
                /// A new end (RFC 3339 with an offset); null removes the end.
                #[serde(
                    default,
                    deserialize_with = "crate::serde_util::present_nullable",
                    skip_serializing_if = "Option::is_none"
                )]
                #[ts(optional)]
                #[schemars(
                    with = "crate::serde_util::Nullable<String>",
                    regex(pattern = crate::serde_util::RFC3339_PATTERN)
                )]
                expires_at: Option<Option<String>>,
            },
            /// Permanently delete a scheduled task on this host, or on `machine`.
            #[serde(deserialize_with = "closed_delete_scheduled_task")]
            #[schemars(extend("additionalProperties" = false))]
            DeleteScheduledTask {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[schemars(length(min = 1, max = 256))]
                scheduled_task_id: String,
                /// Routines on another computer (only sent when `host_status.remoteRoutines`): that computer answers.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Trigger an immediate manual run of a scheduled task on this host, or on `machine`.
            #[serde(deserialize_with = "closed_run_scheduled_task")]
            #[schemars(extend("additionalProperties" = false))]
            RunScheduledTask {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[schemars(length(min = 1, max = 256))]
                scheduled_task_id: String,
                /// Routines on another computer (only sent when `host_status.remoteRoutines`): that computer answers.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Mint a new signing secret for a signed webhook scheduled task on this host (capability
            /// `HostStatus.mobileRoutineCrud`; the URL token rotates with `rotate_webhook_token`). The
            /// live ingress gateway takes the new secret before the routine stores its digest. The
            /// reply's `webhookSecretOnce` holds the new secret once; a repeat of the same
            /// clientRequestId answers without it.
            #[serde(deserialize_with = "closed_rotate_scheduled_task_webhook_token")]
            #[schemars(extend("additionalProperties" = false))]
            RotateScheduledTaskWebhookToken {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[schemars(length(min = 1, max = 256))]
                scheduled_task_id: String,
                /// How long the previous one keeps working, in seconds. Omitted or 0: it stops at once. Clients
                /// that offer a grace period suggest one day (86400).
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "u32", range(max = 604_800))]
                grace_period_seconds: Option<u32>,
            },
            /// List a webhook routine's recorded requests (newest first). With `deliveryId`: that one
            /// request with its redacted headers, query, body and rendered prompt.
            #[serde(deserialize_with = "closed_list_webhook_deliveries")]
            #[schemars(extend("additionalProperties" = false))]
            ListWebhookDeliveries {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[schemars(length(min = 1, max = 256))]
                scheduled_task_id: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(length(min = 1, max = 256))]
                delivery_id: Option<String>,
                /// Routines on another computer (only sent when `host_status.remoteRoutines`): that computer answers.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Send a test request to a webhook routine through the same intake as a real one (the
            /// sender's credential check is skipped). `body` defaults to `{}`.
            #[serde(deserialize_with = "closed_test_webhook_task")]
            #[schemars(extend("additionalProperties" = false))]
            TestWebhookTask {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[schemars(length(min = 1, max = 256))]
                scheduled_task_id: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(length(max = 65536))]
                body: Option<String>,
                /// Routines on another computer (only sent when `host_status.remoteRoutines`): that computer answers.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Run a routine's gate script once, in the folder and mode of a real run, without running the
            /// routine: no record, no thread, no model. `gateScript` and `gateTimeoutMs` replace the stored ones.
            #[serde(deserialize_with = "closed_test_gate_script")]
            #[schemars(extend("additionalProperties" = false))]
            TestGateScript {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[schemars(length(min = 1, max = 256))]
                scheduled_task_id: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(length(min = 1, max = 4000))]
                gate_script: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(range(min = 100, max = 120_000))]
                gate_timeout_ms: Option<u32>,
                /// Routines on another computer (only sent when `host_status.remoteRoutines`): that computer answers.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Pause every enabled routine bound to one thread at once.
            #[serde(deserialize_with = "closed_pause_thread_automations")]
            #[schemars(extend("additionalProperties" = false))]
            PauseThreadAutomations {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
            },
            /// Send a recorded request of a webhook routine again as a new request. With
            /// `payloadOverride` the new request carries that body instead of the recorded one.
            #[serde(deserialize_with = "closed_replay_webhook_delivery")]
            #[schemars(extend("additionalProperties" = false))]
            ReplayWebhookDelivery {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[schemars(length(min = 1, max = 256))]
                scheduled_task_id: String,
                #[schemars(length(min = 1, max = 256))]
                delivery_id: String,
                /// Routines on another computer (only sent when `host_status.remoteRoutines`): that computer answers.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
                /// At most 65536 bytes of UTF-8 (the schema below can only count characters).
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "String", length(max = 65536))]
                payload_override: Option<String>,
            },
            /// Give a webhook routine a new URL token; the old URL stops working at once, or after
            /// `gracePeriodSeconds`.
            #[serde(deserialize_with = "closed_rotate_webhook_token")]
            #[schemars(extend("additionalProperties" = false))]
            RotateWebhookToken {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[schemars(length(min = 1, max = 256))]
                scheduled_task_id: String,
                /// How long the previous one keeps working, in seconds. Omitted or 0: it stops at once. Clients
                /// that offer a grace period suggest one day (86400).
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "u32", range(max = 604_800))]
                grace_period_seconds: Option<u32>,
            },
            /// List the connections on this host that can trigger app event routines.
            #[serde(deserialize_with = "closed_list_app_event_catalog")]
            #[schemars(extend("additionalProperties" = false))]
            ListAppEventCatalog {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
            },
            /// Send an app event routine a test event through the same intake as a real one
            /// (filters, deduplication and framing apply). `text` defaults to a sample.
            #[serde(deserialize_with = "closed_test_app_event_task")]
            #[schemars(extend("additionalProperties" = false))]
            TestAppEventTask {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[schemars(length(min = 1, max = 256))]
                scheduled_task_id: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(length(max = 8000))]
                text: Option<String>,
            },
            /// List an app event routine's recent attempts (newest first, at most 200).
            #[serde(deserialize_with = "closed_list_app_event_attempts")]
            #[schemars(extend("additionalProperties" = false))]
            ListAppEventAttempts {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[schemars(length(min = 1, max = 256))]
                scheduled_task_id: String,
            },
            /// List active durable `bot.wait_until` waits and pending wakes on this host.
            #[serde(deserialize_with = "closed_list_bot_waits")]
            #[schemars(extend("additionalProperties" = false))]
            ListBotWaits {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                bot_id: Option<crate::BotId>,
            },
            /// Cancel an active durable `bot.wait_until` wait by waitId.
            #[serde(deserialize_with = "closed_cancel_bot_wait")]
            #[schemars(extend("additionalProperties" = false))]
            CancelBotWait {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[schemars(length(min = 1, max = 256))]
                wait_id: String,
            },
            /// List declarative multi-bot team routines stored under `<dataDir>/team-routines/`.
            #[serde(deserialize_with = "closed_list_team_routines")]
            #[schemars(extend("additionalProperties" = false))]
            ListTeamRoutines {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
            },
            /// Auto-bootstrap or upgrade a remote headless `goat2-host` server over key-only SSH and
            /// diagnose its provider CLIs.
            #[serde(deserialize_with = "closed_ssh_host_prepare")]
            #[schemars(extend("additionalProperties" = false))]
            SshHostPrepare {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[schemars(length(min = 1, max = 256))]
                host: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(length(min = 1, max = 1024))]
                archive: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(length(min = 1, max = 1024))]
                binary: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(length(min = 64, max = 64))]
                sha256: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(length(min = 1, max = 1024))]
                base_url: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(length(min = 1, max = 128))]
                version: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(length(min = 1, max = 512))]
                data_dir: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(length(min = 1, max = 512))]
                join_code: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(range(min = 1, max = 65535))]
                port: Option<u16>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                force_upgrade: Option<bool>,
            },
            /// The SSH hosts a person can pick in Add a machine: literal `Host` names from `~/.ssh/config` and the files it
            /// includes (Pen's aliases among them), GOAT's own aliases and `known_hosts` entries no config names. Names
            /// only: never a host name, user, port or identity file. Local UI socket only.
            #[serde(deserialize_with = "closed_ssh_hosts_list")]
            #[schemars(extend("additionalProperties" = false))]
            SshHostsList {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
            },
            /// Connect a machine over SSH (Add a machine): check the host and its key, install GOAT there and join it to
            /// this fleet. `target` is a ssh alias or an address (`user@host`, `host:port`, `[v6]:port`); `user` and
            /// `port` are for an address only. A key nobody approved answers `needs_trust` with its fingerprint and a
            /// single-use `trustToken` the host bound to the resolved endpoint and that key; the person connects again
            /// with the same target and the token, and the host pins the key only when it re-resolves the same endpoint
            /// and re-collects the same key. Each call takes a fresh `clientRequestId`. Local UI socket only.
            #[serde(deserialize_with = "closed_ssh_connect")]
            #[schemars(extend("additionalProperties" = false))]
            SshConnect {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[schemars(
                    length(min = 1, max = 256),
                    regex(pattern = r"^[^\x00-\x1f\x7f-\x9f]+$")
                )]
                target: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(
                    with = "String",
                    length(min = 1, max = 64),
                    regex(pattern = r"^[^\x00-\x1f\x7f-\x9f]+$")
                )]
                user: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "u16", range(min = 1, max = 65535))]
                port: Option<u16>,
                /// The `trustToken` of the `needs_trust` result whose key the person approved.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(
                    with = "String",
                    length(min = 16, max = 128),
                    regex(pattern = r"^[A-Za-z0-9_-]+$")
                )]
                trust_token: Option<String>,
            },
            /// Forget an SSH host GOAT added for an address: remove its alias and pinned key (`~/.ssh/goat2-hosts`). The
            /// machine stays in the fleet until it is forgotten there. Local UI socket only.
            #[serde(deserialize_with = "closed_ssh_forget")]
            #[schemars(extend("additionalProperties" = false))]
            SshForget {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[schemars(
                    length(min = 1, max = 256),
                    regex(pattern = r"^[^\x00-\x1f\x7f-\x9f]+$")
                )]
                alias: String,
            },
            /// The online devices on this machine's tailnet that are not in this fleet yet, each with whether GOAT 2 answers
            /// there (Add a machine, first run J2). Never replayed: a repeat reads Tailscale and asks the devices again. Local
            /// UI socket only.
            #[serde(deserialize_with = "closed_tailnet_peers_list")]
            #[schemars(extend("additionalProperties" = false))]
            TailnetPeersList {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
            },
            /// Join the fleet of the GOAT machine at a tailnet or LAN address with a six-digit code (first run J2 -> J3, Pen
            /// v1.10 Code join): this machine's Pen reaches that machine's directly, both show the same code, and the answer
            /// carries it. The join waits until `code_join_finish`. Refused when this machine is in a fleet with others.
            /// Never replayed. Local UI socket only.
            #[serde(deserialize_with = "closed_code_join_start")]
            #[schemars(extend("additionalProperties" = false))]
            CodeJoinStart {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                /// The other machine's address: an IP literal as `tailnet_peers_list` gives it (the host adds the
                /// channel's direct port), or a Tailscale MagicDNS name and port `<node>.<tailnet>.ts.net:<port>` (Pen
                /// v1.18, sent only to a Pen listing `join.code.magicdns/1`). The host refuses any other address with
                /// `details.refusal` (`code_join_address_*`, `code_join_pen_too_old`).
                #[schemars(
                    length(min = 1, max = 260),
                    regex(pattern = r"^[^\x00-\x1f\x7f-\x9f\u2028\u2029]+$")
                )]
                address: String,
                /// This machine's name in the joined fleet; absent keeps its Pen name.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(
                    with = "String",
                    length(min = 1, max = 32),
                    regex(pattern = r"^[a-z0-9][a-z0-9._-]*$")
                )]
                name: Option<String>,
            },
            /// End a code join this machine started: `confirm` true when its person saw the same code on both screens
            /// (then waits until the other machine's person accepts, at most 10 minutes), false when the codes differ or the
            /// person cancels. Never replayed. Local UI socket only.
            #[serde(deserialize_with = "closed_code_join_finish")]
            #[schemars(extend("additionalProperties" = false))]
            CodeJoinFinish {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[schemars(length(min = 16, max = 16), regex(pattern = r"^[A-Za-z0-9_-]{16}$"))]
                join_id: String,
                confirm: bool,
            },
            /// Keep connections on this network open while an Add a machine dialog is open (docs/design/pen-lan-off.md rule 4
            /// B), so a new machine can join with a code: the dialog takes lease `leaseId` when it opens and renews it every
            /// minute, and ends it with `release` when it closes; a lease not renewed ends after 10 minutes. Refused on Windows
            /// (relay only) and on a host without `host_status.lanConnections`. The answer carries `lanConnections`. Never
            /// replayed. Local UI socket only.
            #[serde(deserialize_with = "closed_lan_lease")]
            #[schemars(extend("additionalProperties" = false))]
            LanLease {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[schemars(length(min = 1, max = 64), regex(pattern = r"^[A-Za-z0-9_-]{1,64}$"))]
                lease_id: String,
                release: bool,
            },
            /// Accept or decline a machine waiting in `host_status.codeJoins` (the Home's dock, J4). Accepting admits it
            /// once its own person confirmed the code too. Local UI socket only.
            #[serde(deserialize_with = "closed_code_join_answer")]
            #[schemars(extend("additionalProperties" = false))]
            CodeJoinAnswer {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[schemars(length(min = 16, max = 16), regex(pattern = r"^[A-Za-z0-9_-]{16}$"))]
                id: String,
                accept: bool,
            },
            /// Approve or deny a machine signed into the same GOAT account waiting in
            /// `host_status.accountJoinApprovals` on a locked Pen 2 mesh. Local UI socket only.
            #[serde(deserialize_with = "closed_account_join_answer")]
            #[schemars(extend("additionalProperties" = false))]
            AccountJoinAnswer {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[schemars(length(min = 8, max = 64), regex(pattern = r"^[0-9A-Fa-f ]{8,64}$"))]
                id: String,
                accept: bool,
            },
            /// Mint a single-use Pen 2 machine invite token so another computer can join this fleet over relays.
            /// Never cached for replay (the reply holds a secret token). Local UI socket only.
            #[serde(deserialize_with = "closed_machine_invite_create")]
            #[schemars(extend("additionalProperties" = false))]
            MachineInviteCreate {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
            },
            /// Join another machine's Pen 2 fleet using a single-use invite token (`goat2pen1_...` / `goat2devpen1_...`).
            /// Refused by Pen if this machine is already in a multi-member fleet. Never replayed. Local UI socket only.
            #[serde(deserialize_with = "closed_machine_join_invite")]
            #[schemars(extend("additionalProperties" = false))]
            MachineJoinInvite {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                /// Single-use Pen 2 invite token minted by the target machine.
                #[schemars(length(min = 8, max = 512), regex(pattern = r"^[\x21-\x7e]{8,512}$"))]
                token: String,
                /// Optional Pen name for this machine in the joined fleet.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(
                    with = "String",
                    length(min = 1, max = 32),
                    regex(pattern = r"^[a-z0-9][a-z0-9._-]*$")
                )]
                name: Option<String>,
            },
            /// Read this machine's owner name, machine name and how it reaches its other machines (first run, account
            /// menu). Never replayed: a repeat reads Pen and Tailscale again. Local UI socket only.
            #[serde(deserialize_with = "closed_identity_read")]
            #[schemars(extend("additionalProperties" = false))]
            IdentityRead {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
            },
            /// Confirm or change the owner name (Pen's signed, mesh-wide owner record) and this machine's name (its Pen
            /// name), and mark both confirmed on this machine. An absent field keeps its value. Local UI socket only.
            #[serde(deserialize_with = "closed_identity_set")]
            #[schemars(extend("additionalProperties" = false))]
            IdentitySet {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(length(min = 1, max = 64))]
                owner_name: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(
                    length(min = 1, max = 32),
                    regex(pattern = r"^[a-z0-9][a-z0-9._-]{0,31}$")
                )]
                machine_name: Option<String>,
            },
            /// Check local and remote fleet machines for `goat2-host`, provider CLI, and OpenCodex updates.
            #[serde(deserialize_with = "closed_fleet_update_check")]
            #[schemars(extend("additionalProperties" = false))]
            FleetUpdateCheck {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                include_runtimes: Option<bool>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                force: Option<bool>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                hosts: Option<Vec<String>>,
            },
            /// Apply selected server and runtime updates across the fleet (OpenCodex Home before Children).
            #[serde(deserialize_with = "closed_fleet_update_apply")]
            #[schemars(extend("additionalProperties" = false))]
            FleetUpdateApply {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(default)]
                server_ids: Vec<String>,
                #[serde(default)]
                runtime_ids: Vec<String>,
                /// A person's "Force update now" (#4750): run even while threads are working on the
                /// target machines (they may be interrupted). Absent or false: those items wait.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                force: Option<bool>,
            },
            /// Sync OpenCodex's current models into Codex config on the Home machine and each Child.
            #[serde(deserialize_with = "closed_opencodex_sync")]
            #[schemars(extend("additionalProperties" = false))]
            OpencodexSync {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                hosts: Option<Vec<String>>,
            },
            /// Owner session (local UI or owner-paired Pen device; v1 `AuthStandardClientScopes` ->
            /// `settings:write`, plus `providers:manage` for provider-instance writes; refused for MCP
            /// agents and below-owner trust levels): import non-secret settings, provider instances,
            /// re-registered projects, and approved setup scripts from a local GOAT 2 (Dev) data dir
            /// without touching the source or overwriting existing files.
            #[serde(deserialize_with = "closed_import_from_dev")]
            #[schemars(extend("additionalProperties" = false))]
            ImportFromDev {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
            },
            /// Owner session (local UI or owner-paired Pen device; v1 `AuthStandardClientScopes` ->
            /// `settings:write`; refused for MCP agents and below-owner trust levels): dismiss the
            /// one-time first-run offer to import settings from GOAT 2 (Dev).
            #[serde(deserialize_with = "closed_dismiss_dev_import_offer")]
            #[schemars(extend("additionalProperties" = false))]
            DismissDevImportOffer {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
            },
            /// Local UI only (the source folder is on this computer; refused on phone sockets, and
            /// MCP agents cannot send it): import GOAT 1 thread history from a GOAT 1 data folder
            /// (#5518). The source is read, never written or locked; threads already in GOAT 2 are
            /// left alone, so a second run imports only what is new. Answers `goat1Import`.
            #[serde(deserialize_with = "closed_import_goat1_threads")]
            #[schemars(extend("additionalProperties" = false))]
            ImportGoat1Threads {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                /// Absolute path of the GOAT 1 `userdata` folder holding `statev2.sqlite`; absent:
                /// the first of `~/.goat/desktop/userdata` and `~/.goat/desktop-nightly/userdata`
                /// that exists.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(length(min = 1, max = 4096))]
                from: Option<String>,
                /// Report what an import would do and write nothing.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                dry_run: bool,
            },
            /// List the Codex conversations of the target machine that are not in GOAT 2 yet
            /// (#7315). The Codex home is only read. Answers `codexCatalog`.
            #[serde(deserialize_with = "closed_list_codex_threads")]
            #[schemars(extend("additionalProperties" = false))]
            ListCodexThreads {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                /// Only archived conversations, or only active ones; absent lists both.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "bool")]
                archived: Option<bool>,
                /// Rows after this one (`codexCatalog.next`); absent for the first page.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "crate::CodexCatalogCursor")]
                before: Option<crate::CodexCatalogCursor>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Import Codex conversations of the target machine by id (#7315). The Codex home is only
            /// read, and a conversation GOAT 2 already has is left alone. Answers `codexImport`.
            #[serde(deserialize_with = "closed_import_codex_threads")]
            #[schemars(extend("additionalProperties" = false))]
            ImportCodexThreads {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[schemars(length(min = 1, max = 50))]
                thread_ids: Vec<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
        }
    };
}
