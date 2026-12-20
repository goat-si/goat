import { entry } from "../entry.ts";

export const scheduleEntries = {
  "schedule.create": entry({
    resource: "schedule",
    verb: "create",
    name: "schedule_task",
    toolkit: "orchestrator",
    summary: "Schedule a recurring task",
    description:
      "Create persistent recurring timer or webhook work in the app scheduler; runs continue without an active turn. Runs in this thread's project post here by default; otherwise, or with bindToCurrentThread=false, each run starts a new thread. Webhook data reaches a run only through prompt placeholders; unsigned URLs let anyone trigger work. A returned webhookUrl does not prove the tunnel runs.",
    guide:
      "notificationPolicy accepts all_runs (default), failed_runs_only, or important_updates (bound threads only). Policies are evaluated at completion. Important updates suppresses only successful no-change runs with an explicit matching run/attempt report.\n\nPass schedule as a structured object, never JSON text. For hourly runs, use {type:'interval', everyMs:3600000}. For weekday mornings, use {type:'fixed_time', timeOfDay:'09:00', weekdays:[1,2,3,4,5]}. For an MCP server event on this host, use {type:'mcp_event', server, eventKind, filter?}. server is 1-128 characters of letters, digits, '.', '_', '-' or ':' and must not contain '..'. eventKind is tools_list_changed, resources_updated, resources_list_changed, prompts_list_changed, server_state_changed, tool_approval_blocked, or notification. filter may set method, uriPrefix, and up to 16 payload predicates. Payload paths are dot paths from the event payload, and in accepts strings, numbers and booleans. Report the returned nextRunAt.\n\nUse {type:'webhook'} for a generated request URL. Accepted requests can trigger runs, subject to filters, replay suppression, coalescing and admission checks. Configure webhook dedupe with replayKey and coalesceKey templates and coalesceWindowSeconds (10–3600, default 120). Replay keys expire after 7 days. Coalescing retains the latest payload in a fixed window measured from its first delivery.\n\nExpose request data through {{body.path}}, such as {{body.action}} or {{body.release.tag_name}}, {{headers.name}}, {{query.name}}, {{body}} or {{request}}. {{request}} includes the method, headers with credentials redacted, and body. Values arrive framed as untrusted request data; $skill, @file and /command mentions inside them do not act.\n\nFor a sender that signs requests, first call goat_handoff_create so the user enters the secret privately. Never ask for the secret in chat or invent one. Set signature with the returned secretRef. For GitHub, use {type:'webhook', signature:{header:'x-hub-signature-256', encoding:'hex', prefix:'sha256=', secretRef}}.\n\nAdd filters to restrict triggering; all filters must match. For example: filters:[{path:'headers.x-github-event', op:'equals', value:'pull_request'}, {path:'body.action', op:'in', value:['opened','reopened']}]. Supported operators are equals, notEquals, in, startsWith and exists. A path segment ending in [] fans out over an array: {path:'body.issue.labels[].name', op:'equals', value:'needs more info'} matches when any label has that name. With notEquals, no label may equal the value.\n\nGive the user the returned webhookUrl. If absent, report webhookUrlUnavailableReason, which explains why and what to do. Public URLs need GOAT Connect, which is coming soon. A sender that reaches the server directly can use the address in Settings → Scheduled Tasks. Never share a path instead of a URL. A webhookUrl confirms tunnel configuration; it does not confirm the tunnel is running.\n\nOmit projectId for this thread's project. Keeping runs in this thread suits an orchestrator that sees triggers, delegates work and deduplicates against work in flight. Use bindToCurrentThread=false only when the user wants a fresh top-level thread for each run. In another project, each run launches a fresh thread.\n\nProvider and model inherit from this thread, or from the project default when no thread calls. Runtime and interaction modes come from the caller's limits. Bound runs follow the bound thread's current provider.",
    parameters: {
      prompt:
        "What each run is asked to do, up to 120000 characters. Webhook data enters only through placeholders such as {{body.action}}.",
      notificationPolicy:
        "all_runs (default), failed_runs_only, or important_updates (runs bound to this thread only).",
      title: "The task's name in Settings → Scheduled Tasks.",
    },
    examples: [
      {
        title: "Run every hour in this thread",
        args: {
          prompt: "Check the dev branch CI and report failures.",
          schedule: { type: "interval", everyMs: 3600000 },
        },
      },
      {
        title: "Run on weekday mornings in a fresh thread each time",
        args: {
          prompt: "Summarize yesterday's merged pull requests.",
          schedule: { type: "fixed_time", timeOfDay: "09:00", weekdays: [1, 2, 3, 4, 5] },
          bindToCurrentThread: false,
        },
      },
    ],
    effect: "destructive",
    capability: "threads.launch",
    hostRoutable: false,
    requires: "either",
    dryRun: "unsupported",
    humanSteps: ["secret"],
    idempotencyReason:
      "clientRequestId fixes the scheduled task id, so a repeat never creates a second task, but it upserts that row with the repeated arguments and can undo an edit made in between.",
    annotations: {
      title: "Schedule a recurring task",
      idempotentHint: false,
      openWorldHint: true,
    },
  }),
  "schedule.list": entry({
    resource: "schedule",
    verb: "list",
    name: "list_scheduled_tasks",
    toolkit: "orchestrator",
    summary: "List scheduled tasks",
    description:
      "Read recurring scheduled tasks, including their schedule, prompt, enabled state, bound thread, next run time, last run status, run count and last run time. Omit projectId for this thread's project, or all projects when no thread calls.",
    guide: "Use the returned scheduledTaskId with goat_schedule_update or goat_schedule_delete.",
    effect: "read",
    hostRoutable: false,
    requires: "either",
    dryRun: "unsupported",
    humanSteps: [],
    annotations: {
      title: "List scheduled tasks",
      idempotentHint: true,
      openWorldHint: true,
    },
  }),
  "schedule.delivery_list": entry({
    resource: "schedule",
    verb: "delivery_list",
    name: "goat_schedule_delivery_list",
    toolkit: "orchestrator",
    summary: "List scheduled task webhook delivery summaries",
    description:
      "Read retained webhook delivery summaries for a scheduled task, including filtered and duplicate requests that did not start a run. Thread callers can read deliveries for tasks in their own project.",
    parameters: { scheduledTaskId: "The scheduled task ID from goat_schedule_list." },
    effect: "read",
    hostRoutable: false,
    requires: "either",
    dryRun: "unsupported",
    humanSteps: [],
    annotations: {
      idempotentHint: true,
      openWorldHint: true,
    },
  }),
  "schedule.update": entry({
    resource: "schedule",
    verb: "update",
    name: "update_scheduled_task",
    toolkit: "orchestrator",
    summary: "Update a scheduled task",
    description:
      "Update a scheduled task, pause it with enabled=false, or move its runs between this thread, one thread with a fresh session each run (freshSession=true) and a new thread per run (bindToCurrentThread=false, the only way to unbind). Omitted top-level fields stay unchanged. Supplying a webhook schedule without signature clears signature checks. Retry with the same clientRequestId.",
    guide:
      "notificationPolicy accepts all_runs, failed_runs_only, or bound-thread-only important_updates. Omit it to preserve the current policy, including future unknown values. When unbinding an important_updates task, explicitly choose all_runs or failed_runs_only in the same request.\n\nPass scheduledTaskId from goat_schedule_list.\n\nOmit a top-level field to keep its stored value. Set enabled=false to pause future automatic runs without deleting the task. Set bindToCurrentThread=true to post runs into this thread, or false to unbind and launch a fresh thread per run (saved as threadMode new_thread); an update that omits it keeps the bound thread. freshSession=true keeps runs in one thread, each in a fresh session; to give a bound task fresh sessions in a new thread, unbind first, then set freshSession in a second call.\n\nWebhook dedupe accepts replayKey, coalesceKey and coalesceWindowSeconds (10–3600, default 120). Replay keys suppress replays for 7 days. Coalescing retains the latest payload in each fixed window.\n\nWhen supplying a webhook schedule, omitted filters keep the stored filters; pass filters to replace them or filters:[] to clear them. When supplying an mcp_event schedule, omitting filter keeps the stored filter and filter:null clears it. Supplying schedule replaces other trigger settings except the explicitly preserved filters and dedupe settings; include signature to keep signature checks.\n\nA retry with the same clientRequestId passes the task checks again, then returns the first result without saving again, so a signature secretRef is used once. If the outcome was lost, compare goat_schedule_list with what you sent: a secretRef saved by the update shows as webhookSignatureSecretRef. If it did not save, update again with a new key; a secretRef it already used needs a new secret request. The Rotate action in Settings → Scheduled Tasks, which replaces a live task's URL on purpose, is a person's; agents have no rotate path. An update that moves a webhook schedule to another trigger ends its URL, and moving it back issues a new token (the response carries webhookUrl, or webhookUrlUnavailableReason when no address can be shown); make that change only when the user asks for it.",
    idempotency: "key",
    reconcile: "schedule.list",
    effect: "destructive",
    capability: "threads.launch",
    hostRoutable: false,
    requires: "either",
    dryRun: "unsupported",
    humanSteps: ["secret"],
    annotations: {
      title: "Update a scheduled task",
      idempotentHint: false,
      openWorldHint: true,
    },
  }),
  "schedule.delete": entry({
    resource: "schedule",
    verb: "delete",
    name: "delete_scheduled_task",
    toolkit: "orchestrator",
    summary: "Delete a scheduled task",
    description:
      "Permanently delete a scheduled task and prevent future scheduled runs. Already dispatched provider work continues. To pause the schedule instead, use goat_schedule_update with enabled=false.",
    guide: "Pass scheduledTaskId from goat_schedule_list.",
    idempotencyReason:
      "ScheduledTaskService.delete removes the row and webhook records by scheduledTaskId; OrchestratorMcpService refuses a missing task on repeat, so it cannot delete another schedule or stop dispatched work.",
    effect: "destructive",
    capability: "threads.launch",
    hostRoutable: false,
    requires: "either",
    dryRun: "unsupported",
    humanSteps: [],
    annotations: {
      title: "Delete a scheduled task",
      idempotentHint: false,
      openWorldHint: true,
    },
  }),
  "schedule.run": entry({
    resource: "schedule",
    verb: "run",
    name: "run_scheduled_task_now",
    toolkit: "thread",
    summary: "Run a scheduled task now through the existing scheduler.",
    description:
      "Dispatch a manual run of a scheduled task. Retry with the same clientRequestId to reuse the first firing. The response acknowledges dispatch; lastRun.status tracks the actual queued, running or terminal run. threadId names the dispatched thread, or is null before a destination is known.",
    guide:
      "Requires a full-access/default caller. Retry with the same clientRequestId to reuse the first manual firing; a new key requests a new firing. Webhook tasks refuse manual runs. The response includes taskId, threadId, lastRun, lastRunStatus, lastRunError when set, runCount and nextRunAt. lastRun.firingId identifies this firing, and lastRun.runId names its exact run. lastRun.dispatchStatus accepted means dispatch succeeded; only lastRun.status completed means the agent run completed. Use schedule.list to reconcile a cached mutation response. Older hosts omit lastRun; their succeeded status only proves dispatch. A task without a bound thread reports the fresh thread it launched.",
    idempotency: "key",
    reconcile: "schedule.list",
    effect: "destructive",
    capability: "threads.launch",
    hostRoutable: false,
    requires: "either",
    dryRun: "unsupported",
    humanSteps: [],
    annotations: {
      idempotentHint: false,
      openWorldHint: true,
    },
  }),
} as const;
