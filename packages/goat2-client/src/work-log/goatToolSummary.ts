// Parity-Pair: crates/goat2-client-core/src/thread_control/tool_failure.rs
export type GoatMcpToolSummaryAction =
  | "capabilities"
  | "delegate"
  | "task-status"
  | "task-cancel"
  | "schedule-run"
  | "schedule-create"
  | "schedule-list"
  | "schedule-update"
  | "schedule-delete"
  | "thread-create"
  | "thread-list"
  | "thread-read"
  | "thread-send"
  | "thread-wait"
  | "thread-watch"
  | "thread-unwatch"
  | "thread-watch-list"
  | "thread-interrupt"
  | "workflow-stop"
  | "background-wait"
  | "thread-configuration"
  | "thread-configure"
  | "thread-fork"
  | "thread-merge"
  | "thread-search"
  | "thread-transfers"
  | "thread-organize"
  | "thread-update"
  | "queue-list"
  | "queue-read"
  | "queue-edit"
  | "queue-cancel"
  | "queue-reorder"
  | "queue-steer"
  | "question-list"
  | "question-read"
  | "question-respond"
  | "secret-request"
  | "worktree-handoff"
  | "worktree-list"
  | "worktree-status"
  | "worktree-inventory"
  | "worktree-remove"
  | "worktree-cleanup"
  | "storage-usage"
  | "storage-clean"
  | "project-list"
  | "project-read"
  | "repository-snapshot"
  | "project-create"
  | "project-update"
  | "project-delete"
  | "project-clone"
  | "environment-usage"
  | "host-process-history"
  | "host-resource-history"
  | "worktree-diff-preview"
  | "worktree-diff-file"
  | "environment-read"
  | "environment-update"
  | "code-run"
  | "host-status"
  | "provider-diagnose"
  | "ssh-host-list"
  | "ssh-browse"
  | "ssh-thread-launch"
  | "cloud-machine-list"
  | "cloud-machine-change"
  | "connection-list"
  | "connection-add"
  | "connection-remove"
  | "attachment-prepare"
  | "attachment-list"
  | "attachment-discard"
  | "attachment-send"
  | "link-pr"
  | "write-pr"
  | "unlink-pr"
  | "list-prs"
  | "watch-pr"
  | "unwatch-pr"
  | "write-pr-guides"
  | "read-pr-guide"
  | "read-pr"
  | "read-pr-checks"
  | "search-prs"
  | "read-diff"
  | "browser"
  | "device"
  | "html-preview"
  | "html-list"
  | "message-show"
  | "html-render"
  | "channel-message"
  | "channel-reply"
  | "channel-task-read"
  | "channel-task-report"
  | "channel-task-move"
  | "channel-bot-home-read"
  | "channel-bot-home-claim"
  | "channel-bot-list"
  | "channel-bot-propose"
  | "channel-notes-change";

export interface GoatToolSummaryCall {
  readonly input: unknown;
  readonly output: unknown;
  readonly outcome: "completed" | "failed" | "unfinished";
}

function asRecord(value: unknown): Record<string, unknown> | undefined {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : undefined;
}

function id(value: unknown): string | undefined {
  return typeof value === "string" && value.trim() !== "" ? value : undefined;
}

interface ToolResult {
  readonly data?: Record<string, unknown>;
  readonly failed: boolean;
}

// Frames are model-facing; unwrap only for local presentation and leave the original output intact.
function unframeToolOutput(text: string): string | undefined {
  const newline = text.indexOf("\n");
  if (newline < 0) return undefined;
  const header = /^<untrusted_tool_output_([0-9a-f]{12}) tool="[A-Za-z0-9_.:-]{1,96}">$/.exec(text.slice(0, newline));
  if (!header) return undefined;
  const close = `\n</untrusted_tool_output_${header[1]}>`;
  if (!text.endsWith(close)) return undefined;
  const body = text.slice(newline + 1, -close.length);
  return body.startsWith("[SECURITY NOTICE:") ? body.slice(body.indexOf("\n") + 1) : body;
}

function readResult(value: unknown, depth = 0): ToolResult {
  if (depth > 4) return { failed: false };
  if (typeof value === "string") {
    try {
      return readResult(JSON.parse(unframeToolOutput(value) ?? value), depth + 1);
    } catch {
      return { failed: false };
    }
  }
  if (Array.isArray(value)) {
    let data: ToolResult["data"];
    let failed = false;
    for (const block of value) {
      const record = asRecord(block);
      const text = record?.text ?? asRecord(record?.content)?.text;
      const result = readResult(asRecord(text)?.text ?? text, depth + 1);
      data ??= result.data;
      failed ||= result.failed;
    }
    return { ...(data ? { data } : {}), failed };
  }
  const record = asRecord(value);
  if (!record) return { failed: false };
  const failed =
    record.isError === true ||
    record.is_error === true ||
    (typeof record._tag === "string" && /(?:Error|Failure)$/.test(record._tag)) ||
    record.error != null;
  const content = record.structuredContent ?? record.content;
  if (content !== undefined) {
    const result = readResult(content, depth + 1);
    return { ...(result.data ? { data: result.data } : {}), failed: failed || result.failed };
  }
  return { data: record, failed };
}

function readInput(value: unknown): Record<string, unknown> | undefined {
  const input = readResult(value).data;
  // Historical Cursor items retain the MCP args envelope.
  return input && typeof input.toolName === "string" ? asRecord(input.args) : input;
}

/** MCP errors can be returned as data even when the provider completed the tool call. */
export function goatToolResultIndicatesFailure(output: unknown): boolean {
  return readResult(output).failed;
}

function countEntities(ids: ReadonlyArray<string | undefined>): number {
  return (
    new Set(ids.filter((value) => value !== undefined)).size +
    ids.filter((value) => value === undefined).length
  );
}

function quantity(count: number, noun: string, plural = `${noun}s`): string {
  return `${count} ${count === 1 ? noun : plural}`;
}

/** One PR per single call; a batch counts what its result reports. */
function pullRequestQuantity(
  calls: ReadonlyArray<{
    readonly input: Record<string, unknown> | undefined;
    readonly output: Record<string, unknown> | undefined;
  }>,
  countKey: "linkedCount" | "unlinkedCount",
): string {
  let count = 0;
  for (const call of calls) {
    const reported = call.output?.[countKey];
    if (typeof reported === "number") count += reported;
    else if (call.input?.url !== undefined || call.input?.number !== undefined) count += 1;
    // A batch result too large to compact loses its count, so the label drops the number.
    else return "pull requests";
  }
  return quantity(count, "pull request");
}

export function summarizeGoatToolCalls(
  action: GoatMcpToolSummaryAction,
  calls: ReadonlyArray<GoatToolSummaryCall>,
): { label: string; failedCount: number } {
  const results = calls.map((call) => {
    const result = readResult(call.output);
    return {
      input: readInput(call.input),
      output: result.data,
      outcome: result.failed ? ("failed" as const) : call.outcome,
    };
  });
  const completed = results.filter((call) => call.outcome === "completed");
  let failedCount = results.filter((call) => call.outcome === "failed").length;
  const selected = completed.length > 0 ? completed : results;
  const times = quantity(selected.length, "time");
  const phrase = (past: string, infinitive: string, object: string) =>
    `${completed.length > 0 ? past : `Tried to ${infinitive}`} ${object}`;
  const entityIds = (key: string) =>
    selected.map((call) => id(call.output?.[key]) ?? id(call.input?.[key]));
  const projectIds = selected.map(
    (call) => id(call.output?.id) ?? id(call.output?.projectId) ?? id(call.input?.projectId),
  );
  const threadIds = selected.map(
    (call) =>
      id(call.output?.threadId) ??
      id(asRecord(call.output?.thread)?.threadId) ??
      id(call.input?.threadId),
  );
  let label: string;
  switch (action) {
    case "thread-send": {
      const messages = countEntities(selected.map((call) => id(call.output?.messageId)));
      const targetsKnown = threadIds.every((value) => value !== undefined);
      const threads = new Set(threadIds).size;
      const object = targetsKnown
        ? messages === threads && messages > 1
          ? `messages to ${quantity(threads, "thread")}`
          : `${quantity(messages, "message")} to ${quantity(threads, "thread")}`
        : quantity(messages, "message");
      label = phrase("Sent", "send", object);
      break;
    }
    case "thread-create": {
      const createdIds: string[] = [];
      const resultsKnown =
        completed.length > 0 &&
        completed.every((call) => {
          const threads = Array.isArray(call.output?.threads) ? call.output.threads : [call.output];
          return threads.every((thread) => {
            const record = asRecord(thread);
            if (record?.status === "rolled_back") return true;
            const threadId = id(record?.threadId);
            if (!threadId) return false;
            createdIds.push(threadId);
            return true;
          });
        });
      label = resultsKnown
        ? `Created ${quantity(new Set(createdIds).size, "thread")}`
        : `Requested thread creation ${times}`;
      break;
    }
    case "delegate":
      label = phrase("Delegated", "delegate", quantity(countEntities(entityIds("taskId")), "task"));
      break;
    case "thread-read":
    case "thread-wait": {
      const targets = threadIds.every((value) => value !== undefined)
        ? quantity(new Set(threadIds).size, "thread")
        : `threads ${times}`;
      label =
        action === "thread-read"
          ? phrase("Read", "read", targets)
          : phrase("Waited on", "wait on", targets);
      break;
    }
    case "thread-watch":
      label = phrase("Watched", "watch", quantity(countEntities(threadIds), "thread"));
      break;
    case "thread-unwatch":
      label = phrase(
        "Stopped watching",
        "stop watching",
        quantity(countEntities(threadIds), "thread"),
      );
      break;
    case "thread-watch-list":
      label = phrase("Listed", "list", `watched threads ${times}`);
      break;
    case "thread-list":
      label = phrase("Listed", "list", `threads ${times}`);
      break;
    case "thread-interrupt":
      label = phrase(
        "Requested interrupts for",
        "interrupt",
        quantity(countEntities(threadIds), "thread"),
      );
      break;
    case "workflow-stop":
      label = phrase(
        "Requested stops for",
        "stop",
        quantity(countEntities(entityIds("subagentId")), "workflow"),
      );
      break;
    case "task-status":
      label = phrase("Checked", "check", `task status ${times}`);
      break;
    case "background-wait":
      label = phrase("Updated", "update", `background waits ${times}`);
      break;
    case "task-cancel":
      label = phrase(
        "Requested cancellation of",
        "cancel",
        quantity(countEntities(entityIds("taskId")), "task"),
      );
      break;
    case "schedule-create":
      label = phrase(
        "Scheduled",
        "schedule",
        quantity(countEntities(entityIds("scheduledTaskId")), "task"),
      );
      break;
    case "schedule-list":
      label = phrase("Listed", "list", `scheduled tasks ${times}`);
      break;
    case "schedule-update":
      label = phrase(
        "Updated",
        "update",
        quantity(countEntities(entityIds("scheduledTaskId")), "scheduled task"),
      );
      break;
    case "schedule-delete":
      label = phrase(
        "Requested deletion of",
        "delete",
        quantity(countEntities(entityIds("scheduledTaskId")), "scheduled task"),
      );
      break;
    case "schedule-run":
      label = phrase("Requested", "request", quantity(selected.length, "scheduled task run"));
      break;
    case "thread-configuration":
      label = phrase("Checked", "check", `thread configuration ${times}`);
      break;
    case "thread-configure":
      label = phrase("Set", "set", `thread model ${times}`);
      break;
    case "thread-fork":
      label = phrase("Requested", "request", quantity(selected.length, "thread fork"));
      break;
    case "thread-merge":
      label = phrase("Requested", "request", quantity(selected.length, "context merge"));
      break;
    case "thread-search":
      label = phrase("Searched", "search", `threads ${times}`);
      break;
    case "thread-transfers":
      label = phrase("Checked", "check", `thread transfers ${times}`);
      break;
    case "thread-organize":
      label = phrase("Organized", "organize", `threads ${times}`);
      break;
    case "thread-update":
      label = phrase("Updated", "update", quantity(countEntities(threadIds), "thread"));
      break;
    case "queue-list":
      label = phrase("Listed", "list", `queued messages ${times}`);
      break;
    case "queue-read":
      label = phrase(
        "Read",
        "read",
        quantity(countEntities(entityIds("queuedRunId")), "queued message"),
      );
      break;
    case "queue-edit":
      label = phrase(
        "Edited",
        "edit",
        quantity(countEntities(entityIds("queuedRunId")), "queued message"),
      );
      break;
    case "queue-cancel":
      label = phrase(
        "Requested cancellation of",
        "cancel",
        quantity(countEntities(entityIds("queuedRunId")), "queued run"),
      );
      break;
    case "queue-reorder":
      label = phrase(
        "Reordered",
        "reorder",
        quantity(countEntities(entityIds("queuedRunId")), "queued run"),
      );
      break;
    case "queue-steer":
      label = phrase(
        "Requested steering with",
        "steer with",
        quantity(countEntities(entityIds("queuedRunId")), "queued message"),
      );
      break;
    case "question-list":
      label = phrase("Listed", "list", `pending questions ${times}`);
      break;
    case "question-read":
      label = phrase(
        "Read",
        "read",
        quantity(countEntities(entityIds("requestId")), "pending question request"),
      );
      break;
    case "question-respond":
      label = phrase(
        "Answered",
        "answer",
        quantity(countEntities(entityIds("requestId")), "pending question request"),
      );
      break;
    case "secret-request":
      label = phrase("Asked for", "ask for", quantity(selected.length, "secret"));
      break;
    case "worktree-handoff":
      label = phrase(
        "Handed off to",
        "hand off to",
        quantity(countEntities(entityIds("worktreePath")), "worktree"),
      );
      break;
    case "worktree-list":
      label = phrase("Listed", "list", `workspace branches ${times}`);
      break;
    case "worktree-status":
      label = phrase("Checked", "check", `worktree status ${times}`);
      break;
    case "worktree-inventory":
      label = phrase("Listed", "list", `worktrees ${times}`);
      break;
    case "worktree-remove":
      label = phrase("Removed", "remove", quantity(countEntities(entityIds("path")), "worktree"));
      break;
    case "worktree-cleanup":
      label = phrase("Cleaned up", "clean up", `stale worktrees ${times}`);
      break;
    case "storage-usage":
      label = phrase("Read", "read", `GOAT disk usage ${times}`);
      break;
    case "storage-clean":
      label = phrase("Cleaned up", "clean up", `GOAT storage ${times}`);
      break;
    case "project-list":
      label = phrase("Listed", "list", `projects ${times}`);
      break;
    case "project-read":
      label = phrase("Read", "read", quantity(countEntities(projectIds), "project"));
      break;
    case "repository-snapshot":
      label = phrase("Read", "read", `repository snapshots ${times}`);
      break;
    case "project-create":
      label = phrase("Registered", "register", quantity(countEntities(projectIds), "project"));
      break;
    case "project-update":
      label = phrase("Updated", "update", quantity(countEntities(projectIds), "project"));
      break;
    case "project-delete":
      label = phrase("Deleted", "delete", quantity(countEntities(projectIds), "project"));
      break;
    case "project-clone":
      label = phrase(
        "Cloned",
        "clone",
        quantity(countEntities(entityIds("cwd")), "repository", "repositories"),
      );
      break;
    case "environment-usage":
      label = phrase("Read", "read", `environment usage ${times}`);
      break;
    case "host-process-history":
      label = phrase("Read", "read", `process resource history ${times}`);
      break;
    case "host-resource-history":
      label = phrase("Read", "read", `host resource history ${times}`);
      break;
    case "worktree-diff-preview":
      label = phrase("Read", "read", `worktree diff preview ${times}`);
      break;
    case "worktree-diff-file":
      label = phrase("Read", "read", `worktree file contents ${times}`);
      break;
    case "environment-read":
      label = phrase("Checked", "check", `environment preferences ${times}`);
      break;
    case "environment-update":
      label = phrase("Updated", "update", `environment preferences ${times}`);
      break;
    case "code-run":
      label = phrase("Ran", "run", `code mode ${times}`);
      break;
    case "host-status":
      label = phrase("Read", "read", `host status ${times}`);
      break;
    case "provider-diagnose":
      label = phrase("Diagnosed", "diagnose", `providers ${times}`);
      break;
    case "ssh-host-list":
      label = phrase("Listed", "list", `SSH hosts ${times}`);
      break;
    case "ssh-browse":
      label = phrase("Browsed", "browse", `folders over SSH ${times}`);
      break;
    case "cloud-machine-list":
      label = phrase("Listed", "list", `cloud machines ${times}`);
      break;
    case "cloud-machine-change":
      label = phrase("Changed", "change", quantity(selected.length, "cloud machine"));
      break;
    case "connection-list":
      label = phrase("Listed", "list", `saved connections ${times}`);
      break;
    case "connection-add":
      label = phrase("Saved", "save", quantity(selected.length, "SSH connection"));
      break;
    case "connection-remove":
      label = phrase("Removed", "remove", quantity(selected.length, "saved connection"));
      break;
    case "ssh-thread-launch": {
      // The threads live on other machines, so they are counted, never linked here.
      const hosts = new Set(selected.map((call) => id(call.input?.host)).filter(Boolean));
      label = phrase(
        "Started",
        "start",
        `${quantity(selected.length, "thread")} on ${hosts.size === 1 ? [...hosts][0] : quantity(hosts.size, "machine")}`,
      );
      break;
    }
    case "attachment-prepare":
      label = phrase(
        "Prepared",
        "prepare",
        quantity(countEntities(entityIds("attachmentId")), "attachment upload"),
      );
      break;
    case "attachment-list":
      label = phrase("Listed", "list", `pending attachment uploads ${times}`);
      break;
    case "attachment-discard":
      label = phrase(
        "Discarded",
        "discard",
        quantity(countEntities(entityIds("attachmentId")), "pending attachment"),
      );
      break;
    case "attachment-send": {
      const messages = new Map<string, (typeof selected)[number]>();
      selected.forEach((call, index) =>
        messages.set(id(call.output?.messageId) ?? `call-${index}`, call),
      );
      const attachmentCount = [...messages.values()].reduce(
        (count, call) =>
          count + (Array.isArray(call.input?.attachments) ? call.input.attachments.length : 0),
        0,
      );
      const countsKnown = [...messages.values()].every(
        (call) => Array.isArray(call.input?.attachments) && call.input.attachments.length > 0,
      );
      const targets = threadIds.every((value) => value !== undefined)
        ? ` to ${quantity(new Set(threadIds).size, "thread")}`
        : "";
      label = phrase(
        "Sent",
        "send",
        countsKnown
          ? `${quantity(attachmentCount, "attachment")}${targets}`
          : `attachments${targets} ${times}`,
      );
      break;
    }
    case "link-pr":
      label = phrase("Linked", "link", pullRequestQuantity(selected, "linkedCount"));
      break;
    case "write-pr":
      label = phrase("Accepted", "request", quantity(selected.length, "pull request change"));
      break;
    case "unlink-pr":
      label = phrase("Unlinked", "unlink", pullRequestQuantity(selected, "unlinkedCount"));
      break;
    case "watch-pr":
      label = phrase("Watching", "watch", quantity(selected.length, "pull request"));
      break;
    case "unwatch-pr":
      label = phrase(
        "Stopped watching",
        "stop watching",
        quantity(selected.length, "pull request"),
      );
      break;
    case "list-prs":
      label = phrase(
        "Checked",
        "check",
        `linked pull requests${selected.length === 1 ? "" : ` ${times}`}`,
      );
      break;
    case "write-pr-guides": {
      // One call writes many guides, and reports a refusal per guide rather than failing.
      const outcomes = selected.flatMap((call) =>
        Array.isArray(call.output?.guides)
          ? call.output.guides.map((guide) => asRecord(guide)?.outcome)
          : [],
      );
      const started = outcomes.filter((outcome) => outcome !== "failed").length;
      const failed = outcomes.length - started;
      failedCount += failed;
      if (outcomes.length === 0) {
        label = phrase(
          "Started writing",
          "start writing",
          `review guides${selected.length === 1 ? "" : ` ${times}`}`,
        );
      } else if (started === 0) {
        label = `Could not start ${quantity(failed, "review guide")}`;
      } else {
        label = phrase(
          "Started",
          "start",
          `${quantity(started, "review guide")}${failed > 0 ? `, ${failed} failed` : ""}`,
        );
      }
      break;
    }
    case "read-pr-guide":
      label = phrase("Read", "read", quantity(selected.length, "review guide"));
      break;
    case "read-pr":
      label = phrase("Read", "read", quantity(selected.length, "pull request"));
      break;
    case "read-pr-checks":
      label = phrase("Checked", "check", `pull request checks ${times}`);
      break;
    case "search-prs":
      label = phrase("Searched", "search", `pull requests ${times}`);
      break;
    case "read-diff":
      label = phrase("Read", "read", quantity(selected.length, "diff"));
      break;
    case "browser":
      label = phrase("Used", "use", `browser ${times}`);
      break;
    case "device":
      label = phrase("Used", "use", `device controls ${times}`);
      break;
    case "html-preview":
      label = phrase("Previewed", "preview", quantity(selected.length, "HTML page"));
      break;
    case "html-list":
      label = phrase("Listed", "list", `saved HTML pages ${times}`);
      break;
    case "message-show":
      label = phrase("Sent", "send", quantity(selected.length, "message"));
      break;
    case "html-render":
      label = phrase("Rendered", "render", quantity(selected.length, "HTML page"));
      break;
    case "capabilities":
      label = phrase("Checked", "check", `orchestration capabilities ${times}`);
      break;
    case "channel-message":
      label = phrase("Messaged", "message", `GOAT's front desk ${times}`);
      break;
    case "channel-reply":
      label = phrase(
        "Read",
        "read",
        quantity(selected.length, "front desk reply", "front desk replies"),
      );
      break;
    case "channel-task-read":
      label = phrase("Checked", "check", `GOAT ledger tasks ${times}`);
      break;
    case "channel-task-move":
      label = phrase("Continued", "continue", `GOAT tasks on another machine ${times}`);
      break;
    case "channel-task-report":
      label = phrase("Reported", "report", `on GOAT ledger tasks ${times}`);
      break;
    case "channel-bot-home-read":
      label = phrase("Checked", "check", `where GOAT Bot lives ${times}`);
      break;
    case "channel-bot-home-claim":
      // claimed:false means a newer claim for another machine won; nothing moved.
      label = completed.some((call) => call.output?.claimed === true)
        ? "Moved GOAT Bot to this machine"
        : "Tried to move GOAT Bot to this machine";
      break;
    case "channel-bot-list":
      label = phrase("Listed", "list", `GOAT bots ${times}`);
      break;
    case "channel-bot-propose":
      label = phrase("Proposed", "propose", quantity(selected.length, "GOAT bot"));
      break;
    case "channel-notes-change":
      // A call may be refused or only allow an edit, so the label never claims the notes changed.
      label = phrase("Requested", "request", `GOAT Bot notes changes ${times}`);
      break;
  }
  return { label, failedCount };
}
