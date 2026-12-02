import { normalizeProjectPathForComparison } from "@goat/shared/path";
import {
  IDLE_COMPACTION_TEXT,
  isLiveSubagentShell,
  ProjectId,
  ThreadId,
  RunId,
  type OrchestrationV2ShellThreadStatus,
  type OrchestrationV2ThreadShell,
} from "@goat/contracts";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import type * as SqlClient from "effect/sql/SqlClient";
import type { ShellSnapshotOptions } from "./ProjectionStore.ts";
import type { ShellRun } from "./threadShellProjection.ts";
import { reduceShellChunks } from "./shellChunks.ts";

export type ShellSubscriberOptions = Pick<
  ShellSnapshotOptions,
  "location" | "familyOf" | "worktreePath" | "threadIds" | "omitIdleSubagents"
>;

/** What a shell subscriber's trims read from an active thread, without building its shell. */
export interface ActiveShellIndexEntry extends Pick<
  OrchestrationV2ThreadShell,
  | "id"
  | "projectId"
  | "lineage"
  | "sideChatOf"
  | "settledOverride"
  | "settledAt"
  | "pinnedAt"
  | "pinOrderKey"
  | "snoozedUntil"
> {
  /** Thread on this machine that launched this thread via a non-delegate launch, or null. */
  readonly localLauncherThreadId: ThreadId | null;
  /** False only when no run, request, handoff, work item, or PR watch can make the shell live. */
  readonly mayBeLive: boolean;
}

type ActiveShellIndexRow = {
  readonly thread_id: string;
  readonly project_id: string;
  readonly relationship_to_parent: string | null;
  readonly parent_thread_id: string | null;
  readonly root_thread_id: string | null;
  readonly side_chat_of: string | null;
  readonly local_launcher_thread_id: string | null;
  readonly settled_override: string | null;
  readonly settled_at: string | null;
  readonly pinned_at: string | null;
  readonly pin_order_key: string | null;
  readonly snoozed_until: string | null;
  readonly may_be_live: number;
};

export function activeShellIndexEntryFromShell(
  thread: OrchestrationV2ThreadShell,
): ActiveShellIndexEntry {
  const launcher = thread.launchedBy;
  const localLauncherThreadId =
    launcher?.kind === "launch" &&
    launcher.via !== "delegate_task" &&
    launcher.environmentId === null
      ? launcher.threadId
      : null;
  return {
    id: thread.id,
    projectId: thread.projectId,
    lineage: thread.lineage,
    ...(thread.sideChatOf == null ? {} : { sideChatOf: thread.sideChatOf }),
    settledOverride: thread.settledOverride,
    settledAt: thread.settledAt,
    pinnedAt: thread.pinnedAt,
    pinOrderKey: thread.pinOrderKey,
    snoozedUntil: thread.snoozedUntil,
    localLauncherThreadId,
    mayBeLive: isLiveSubagentShell(thread),
  };
}

function activeShellIndexEntryFromRow(row: ActiveShellIndexRow): ActiveShellIndexEntry {
  return {
    id: ThreadId.make(row.thread_id),
    projectId: ProjectId.make(row.project_id),
    lineage: {
      parentThreadId: row.parent_thread_id === null ? null : ThreadId.make(row.parent_thread_id),
      relationshipToParent:
        row.relationship_to_parent === "subagent" || row.relationship_to_parent === "fork"
          ? row.relationship_to_parent
          : null,
      rootThreadId: ThreadId.make(row.root_thread_id ?? row.thread_id),
    },
    ...(row.side_chat_of === null ? {} : { sideChatOf: ThreadId.make(row.side_chat_of) }),
    localLauncherThreadId:
      row.local_launcher_thread_id === null ? null : ThreadId.make(row.local_launcher_thread_id),
    settledOverride:
      row.settled_override === "settled" || row.settled_override === "active"
        ? row.settled_override
        : null,
    settledAt: row.settled_at === null ? null : Option.getOrNull(DateTime.make(row.settled_at)),
    pinnedAt: row.pinned_at === null ? null : Option.getOrNull(DateTime.make(row.pinned_at)),
    pinOrderKey: row.pin_order_key,
    snoozedUntil:
      row.snoozed_until === null ? null : Option.getOrNull(DateTime.make(row.snoozed_until)),
    mayBeLive: row.may_be_live === 1,
  };
}

// One JSON parameter instead of one per id keeps large lists under SQLite's variable limit.
const encodeIdList = Schema.encodeSync(Schema.fromJsonString(Schema.Array(Schema.String)));

export type ShellThreadRow = {
  readonly thread_id: string;
  readonly payload_json: string;
  readonly forked_from_run_source_thread_id: string | null;
  readonly worktree_path: string | null;
  readonly lineage_relationship: string | null;
  readonly lineage_parent_thread_id: string | null;
  readonly local_launcher_thread_id: string | null;
  readonly has_pull_request_watch: number;
  readonly latest_run_id: string | null;
  readonly latest_run_status: string | null;
  readonly latest_run_requested_at: string | null;
  readonly latest_run_started_at: string | null;
  readonly latest_run_completed_at: string | null;
  readonly latest_run_completion_notification: string | null;
  readonly blocking_run_completion_notification: string | null;
  readonly latest_run_stop_requested: number;
  readonly latest_run_background_wake: number;
  readonly latest_run_start_held: number;
  readonly active_run_id: string | null;
  readonly active_run_status: string | null;
  readonly activity_run_status: string | null;
  readonly activity_run_started_at: string | null;
  readonly last_error: string | null;
  readonly terminal_failure_payload_json: string | null;
  readonly blocking_run_id: string | null;
  readonly blocking_run_requested_at: string | null;
  readonly blocking_run_started_at: string | null;
  readonly blocking_run_completed_at: string | null;
  readonly blocking_run_stop_requested: number;
  readonly blocking_run_background_wake: number;
  readonly blocking_failure_payload_json: string | null;
  readonly pending_request_payload_json: string | null;
  readonly pending_secret_request_payload_json: string | null;
  readonly latest_user_message_at: string | null;
  readonly latest_user_authored_message_at: string | null;
  readonly has_actionable_proposed_plan: number;
};

// SQL fragments share the enclosing projection operation's span.
export const makeShellThreadRows = (sql: SqlClient.SqlClient) => {
  // Mirror idleCompactionOf, including JavaScript trim whitespace.
  const isIdleCompactionMessage = (alias: string) => {
    const payload = sql.literal(`${alias}.payload_json`);
    return sql`(
        ${sql.literal(`${alias}.role`)} = 'user'
        AND lower(trim(json_extract(${payload}, '$.text'),
          char(9, 10, 11, 12, 13, 32, 160, 5760, 8192, 8193, 8194, 8195,
            8196, 8197, 8198, 8199, 8200, 8201, 8202, 8232, 8233, 8239, 8287, 12288, 65279)
        )) = ${IDLE_COMPACTION_TEXT}
        AND coalesce(json_array_length(${payload}, '$.attachments'), 0) = 0
        AND (
          json_extract(${payload}, '$.idleCompaction') IS NOT NULL
          OR (
            json_extract(${payload}, '$.createdBy') = 'agent'
            AND json_extract(${payload}, '$.creationSource') = 'server'
          )
        )
      )`;
  };
  // Mirrors isIdleCompactionRun: prompted by an idle compaction whose compaction did not fail.
  const isIdleCompactionRun = (alias: string) => {
    const run = sql.literal(alias);
    return sql`(
        EXISTS (
          SELECT 1 FROM orchestration_v2_projection_messages prompt
          WHERE prompt.message_id = json_extract(${run}.payload_json, '$.userMessageId')
            AND ${isIdleCompactionMessage("prompt")}
        ) AND NOT EXISTS (
          SELECT 1 FROM orchestration_v2_projection_turn_items compaction
          WHERE compaction.thread_id = ${run}.thread_id AND compaction.run_id = ${run}.run_id
            AND compaction.type = 'compaction'
            AND compaction.status = 'failed'
        )
      )`;
  };
  // Mirrors isSilentRunForShell.
  const isSilentShellRun = (alias: string) =>
    sql`(${sql.literal(alias)}.status <> 'failed' AND ${isIdleCompactionRun(alias)})`;

  // Mirrors isBackgroundWakeRunForShell. Stored sources keep the legacy encoding, where a
  // command is background_command and a subagent is background_task with work "subagent".
  const isBackgroundWakeShellRun = (alias: string) => {
    const run = sql.literal(alias);
    return sql`EXISTS (
      SELECT 1 FROM orchestration_v2_projection_messages wake
      WHERE wake.message_id = json_extract(${run}.payload_json, '$.userMessageId')
        AND json_extract(wake.payload_json, '$.notification.source.kind')
          IN ('background_task', 'background_command', 'command', 'monitor')
        AND json_extract(wake.payload_json, '$.notification.source.work') IS NULL
        AND json_extract(wake.payload_json, '$.notification.outcome') = 'updated'
        AND json_extract(wake.payload_json, '$.delegatedCompletion') IS NULL
    ) AND NOT EXISTS (
      SELECT 1 FROM orchestration_v2_projection_messages steer
      WHERE steer.run_id = ${run}.run_id
        AND json_extract(steer.payload_json, '$.createdBy') = 'user'
    )`;
  };

  const selectShellThreadRows = (
    threadId?: ThreadId,
    {
      location,
      projectId,
      unsettledOnly = false,
      familyOf,
      worktreePath,
      threadIds,
      listedOnly = false,
      includeDeleted = false,
    }: ShellSnapshotOptions & {
      readonly listedOnly?: boolean;
      readonly includeDeleted?: boolean;
    } = {},
  ) =>
    sql<ShellThreadRow>`
            SELECT
              t.thread_id,
              t.payload_json,
              CASE
                WHEN json_extract(t.payload_json, '$.forkedFrom.type') = 'run'
                  THEN json_extract(t.payload_json, '$.forkedFrom.threadId')
                ELSE NULL
              END AS forked_from_run_source_thread_id,
              json_extract(t.payload_json, '$.worktreePath') AS worktree_path,
              json_extract(t.payload_json, '$.lineage.relationshipToParent') AS lineage_relationship,
              json_extract(t.payload_json, '$.lineage.parentThreadId') AS lineage_parent_thread_id,
              CASE WHEN json_extract(t.payload_json, '$.launchedBy.kind') = 'launch'
                AND json_extract(t.payload_json, '$.launchedBy.via') IS NOT 'delegate_task'
                AND json_extract(t.payload_json, '$.launchedBy.environmentId') IS NULL
                THEN json_extract(t.payload_json, '$.launchedBy.threadId') ELSE NULL END AS local_launcher_thread_id,
              EXISTS (SELECT 1 FROM json_each(t.payload_json, '$.pullRequests') e
                WHERE json_extract(e.value, '$.watch') IS NOT NULL) AS has_pull_request_watch,
              presented.run_id AS latest_run_id,
              presented.status AS latest_run_status,
              (json_extract(presented.payload_json, '$.startHold') IS NOT NULL) AS latest_run_start_held,
              presented.requested_at AS latest_run_requested_at,
              json_extract(presented.payload_json, '$.startedAt') AS latest_run_started_at,
              presented.completed_at AS latest_run_completed_at,
              json_extract(presented.payload_json,'$.completionNotification') AS latest_run_completion_notification,
              json_extract(blocked.payload_json,'$.completionNotification') AS blocking_run_completion_notification,
              EXISTS (
                SELECT 1 FROM orchestration_v2_projection_turn_items stop_request
                WHERE stop_request.thread_id = t.thread_id AND stop_request.run_id = presented.run_id
                  AND stop_request.type = 'run_interrupt_request'
              ) AS latest_run_stop_requested,
              ${isBackgroundWakeShellRun("presented")} AS latest_run_background_wake,
              active.run_id AS active_run_id,
              active.status AS active_run_status,
              (
                SELECT r.status
                -- Read active runs by status. Walking the ordinal index to skip this sort
                -- reads every run of a thread with none active.
                FROM orchestration_v2_projection_runs r
                  INDEXED BY orchestration_v2_projection_runs_thread_status_idx
                WHERE r.thread_id = t.thread_id
                  AND r.status IN ('preparing', 'starting', 'running', 'waiting')
                  AND NOT ${isSilentShellRun("r")}
                ORDER BY r.ordinal DESC, r.run_id DESC
                LIMIT 1
              ) AS activity_run_status,
              (
                -- Mirrors orchestrationV2RunWorkStartedAt.
                SELECT COALESCE(
                  json_extract(r.payload_json, '$.workStartedAt'),
                  json_extract(r.payload_json, '$.startedAt'),
                  r.requested_at
                )
                FROM orchestration_v2_projection_runs r
                  INDEXED BY orchestration_v2_projection_runs_thread_status_idx
                WHERE r.thread_id = t.thread_id
                  AND r.status IN ('preparing', 'starting', 'running', 'waiting')
                  AND NOT ${isSilentShellRun("r")}
                ORDER BY r.ordinal DESC, r.run_id DESC
                LIMIT 1
              ) AS activity_run_started_at,
              (
                SELECT json_extract(session.payload_json, '$.lastError')
                -- Keep bindings outermost: one provider instance can hold every session.
                FROM orchestration_v2_projection_provider_session_bindings binding
                CROSS JOIN orchestration_v2_projection_provider_sessions session
                  ON session.provider_session_id = binding.provider_session_id
                WHERE binding.thread_id = t.thread_id
                  AND session.provider_instance_id = t.provider_instance_id
                ORDER BY session.updated_at DESC, session.provider_session_id DESC
                LIMIT 1
              ) AS last_error,
              (
                SELECT item.payload_json
                FROM orchestration_v2_projection_turn_items item
                WHERE presented.status = 'failed'
                  AND item.thread_id = t.thread_id
                  AND item.run_id = presented.run_id
                  AND item.type = 'error' AND item.status = 'failed'
                  AND item.node_id IS json_extract(presented.payload_json, '$.rootNodeId')
                ORDER BY item.updated_at DESC, item.ordinal DESC, item.turn_item_id DESC
                LIMIT 1
              ) AS terminal_failure_payload_json,
              blocked.run_id AS blocking_run_id,
              blocked.requested_at AS blocking_run_requested_at,
              json_extract(blocked.payload_json, '$.startedAt') AS blocking_run_started_at,
              blocked.completed_at AS blocking_run_completed_at,
              EXISTS (
                SELECT 1 FROM orchestration_v2_projection_turn_items stop_request
                WHERE stop_request.thread_id = t.thread_id AND stop_request.run_id = blocked.run_id
                  AND stop_request.type = 'run_interrupt_request'
              ) AS blocking_run_stop_requested,
              ${isBackgroundWakeShellRun("blocked")} AS blocking_run_background_wake,
              (
                SELECT item.payload_json
                FROM orchestration_v2_projection_turn_items item
                WHERE item.thread_id = t.thread_id
                  AND item.run_id = blocked.run_id
                  AND item.type = 'error' AND item.status = 'failed'
                  AND item.node_id IS json_extract(blocked.payload_json, '$.rootNodeId')
                ORDER BY item.updated_at DESC, item.ordinal DESC, item.turn_item_id DESC
                LIMIT 1
              ) AS blocking_failure_payload_json,
              COALESCE(
                (
                  SELECT request.payload_json
                  FROM orchestration_v2_projection_runtime_requests request
                  WHERE request.thread_id = t.thread_id
                    AND request.status = 'pending'
                    AND request.kind NOT IN ('auth_refresh', 'dynamic_tool_call')
                  ORDER BY (request.kind = 'user_input') ASC, request.created_at DESC, request.runtime_request_id DESC
                  LIMIT 1
                ),
                (
                  SELECT request.payload_json
                  FROM orchestration_v2_projection_runtime_requests request
                  WHERE request.thread_id = t.thread_id
                    AND request.status = 'pending'
                  ORDER BY (request.kind = 'user_input') ASC, request.created_at DESC, request.runtime_request_id DESC
                  LIMIT 1
                )
              ) AS pending_request_payload_json,
              (
                SELECT candidate.payload_json FROM (
                  SELECT * FROM (
                    SELECT secret.payload_json, COALESCE(json_extract(secret.payload_json, '$.startedAt'), secret.updated_at) AS request_at, secret.turn_item_id
                    FROM orchestration_v2_projection_runs r
                      INDEXED BY orchestration_v2_projection_runs_thread_status_idx
                    CROSS JOIN orchestration_v2_projection_turn_items secret
                      INDEXED BY orchestration_v2_projection_turn_items_thread_run_idx
                    WHERE r.thread_id = t.thread_id
                      AND r.status IN ('preparing', 'starting', 'running', 'waiting')
                      AND secret.thread_id = t.thread_id AND secret.run_id = r.run_id
                      AND secret.type = 'secret_request' AND secret.status = 'waiting'
                    ORDER BY request_at DESC, secret.turn_item_id DESC
                    LIMIT 1
                  )
                  UNION ALL
                  SELECT * FROM (
                    SELECT handoff.payload_json, COALESCE(json_extract(handoff.payload_json, '$.startedAt'), handoff.updated_at) AS request_at, handoff.turn_item_id
                    FROM orchestration_v2_projection_turn_items handoff
                    WHERE handoff.thread_id = t.thread_id
                      AND handoff.type IN ('human_handoff', 'secret_request')
                      AND handoff.type = 'human_handoff' AND handoff.status = 'waiting'
                    ORDER BY request_at DESC, handoff.turn_item_id DESC
                    LIMIT 1
                  )
                ) candidate
                ORDER BY candidate.request_at DESC, candidate.turn_item_id DESC
                LIMIT 1
              ) AS pending_secret_request_payload_json,
              (
                SELECT message.updated_at
                FROM orchestration_v2_projection_messages message
                WHERE message.thread_id = t.thread_id
                  AND message.role = 'user'
                  AND NOT ${isIdleCompactionMessage("message")}
                ORDER BY message.updated_at DESC, message.message_id DESC
                LIMIT 1
              ) AS latest_user_message_at,
              (
                SELECT message.updated_at
                FROM orchestration_v2_projection_messages message
                WHERE message.thread_id = t.thread_id
                  AND message.role = 'user'
                  AND json_extract(message.payload_json, '$.createdBy') = 'user'
                ORDER BY message.updated_at DESC, message.message_id DESC
                LIMIT 1
              ) AS latest_user_authored_message_at,
              EXISTS (
                SELECT 1
                FROM orchestration_v2_projection_plans plan
                WHERE plan.thread_id = t.thread_id
                  AND plan.kind = 'proposed_plan'
                  AND plan.status = 'active'
              ) AS has_actionable_proposed_plan
            FROM orchestration_v2_projection_threads t
            LEFT JOIN orchestration_v2_projection_runs active ON active.run_id = (
              SELECT r.run_id
              FROM orchestration_v2_projection_runs r
                INDEXED BY orchestration_v2_projection_runs_thread_status_idx
              WHERE r.thread_id = t.thread_id
                AND r.status IN ('preparing', 'starting', 'running')
                AND NOT ${isSilentShellRun("r")}
              ORDER BY r.ordinal DESC, r.run_id DESC
              LIMIT 1
            )
            -- The newest run not held or outlived before it started, matching latestUnheldRun.
            LEFT JOIN orchestration_v2_projection_runs presented ON presented.run_id = (
              SELECT candidate.run_id
              FROM orchestration_v2_projection_runs candidate
              WHERE candidate.thread_id = t.thread_id
                AND NOT (
                  candidate.status = 'queued'
                  AND json_extract(candidate.payload_json, '$.queueHeld') IS 1
                )
                AND NOT (
                  candidate.status = 'cancelled'
                  AND json_extract(candidate.payload_json, '$.startedAt') IS NULL
                  AND candidate.completed_at IS NOT NULL
                  -- Walk back from the nearest earlier run: a steered run matches at once.
                  AND (
                    SELECT 1 FROM orchestration_v2_projection_runs earlier
                    WHERE earlier.thread_id = candidate.thread_id
                      AND earlier.ordinal < candidate.ordinal
                      AND earlier.status <> 'queued'
                      AND NOT ${isSilentShellRun("earlier")}
                      AND (
                        earlier.completed_at IS NULL
                        OR julianday(earlier.completed_at) >= julianday(candidate.completed_at)
                      )
                    ORDER BY earlier.ordinal DESC
                    LIMIT 1
                  ) IS NOT NULL
                )
                AND NOT ${isSilentShellRun("candidate")}
              ORDER BY candidate.ordinal DESC, candidate.run_id DESC
              LIMIT 1
            )
            LEFT JOIN orchestration_v2_projection_runs blocked ON blocked.run_id = (
              SELECT candidate.run_id
              FROM orchestration_v2_projection_runs candidate
              WHERE candidate.thread_id = t.thread_id
                AND candidate.status <> 'queued'
                AND NOT (
                  candidate.status = 'cancelled'
                  AND json_extract(candidate.payload_json, '$.startedAt') IS NULL
                )
              -- latestExecutedRun: the run that ended last (runRanAfter).
              ORDER BY candidate.completed_at IS NULL DESC, candidate.completed_at DESC,
                candidate.ordinal DESC, candidate.run_id DESC
              LIMIT 1
            ) AND blocked.status = 'failed'
            WHERE ${includeDeleted ? sql`1 = 1` : sql`t.deleted_at IS NULL`}${listedOnly ? sql` AND json_extract(t.payload_json, '$.lineage.relationshipToParent') IS NOT 'subagent' AND json_extract(t.payload_json, '$.sideChatOf') IS NULL` : sql``}${threadId === undefined ? sql`` : sql` AND t.thread_id = ${threadId}`}${
              projectId === undefined ? sql`` : sql` AND t.project_id = ${projectId}`
            }${
              location === "active"
                ? sql` AND t.archived_at IS NULL`
                : location === "archive"
                  ? sql` AND t.archived_at IS NOT NULL`
                  : sql``
            }${
              unsettledOnly
                ? sql` AND json_extract(t.payload_json, '$.settledAt') IS NULL AND json_extract(t.payload_json, '$.settledOverride') IS NOT 'settled'`
                : sql``
            }${
              familyOf === undefined
                ? sql``
                : sql` AND CASE WHEN json_valid(t.payload_json)
                    THEN json_extract(t.payload_json, '$.lineage.rootThreadId') END = (
                    SELECT json_extract(member.payload_json, '$.lineage.rootThreadId')
                    FROM orchestration_v2_projection_threads member
                    WHERE member.thread_id = ${familyOf}
                  )`
            }${
              worktreePath === undefined
                ? sql``
                : sql` AND CASE WHEN json_valid(t.payload_json)
                    THEN lower(rtrim(replace(trim(json_extract(t.payload_json, '$.worktreePath')), '\\', '/'), '/'))
                  END = lower(rtrim(replace(trim(${worktreePath}), '\\', '/'), '/'))`
            }${threadIds === undefined ? sql`` : sql` AND t.thread_id IN (SELECT value FROM json_each(${encodeIdList(threadIds)}))`}
            ORDER BY t.updated_at ASC, t.thread_id ASC
          `;

  // Migration 197 indexes these exact expressions so listActiveShellIndex reads them from the
  // index without parsing every active thread's payload. Changing one needs a matching index.
  const indexedField = (path: string, read: "json_extract" | "json_type" = "json_extract") =>
    sql.literal(`CASE WHEN json_valid(t.payload_json) THEN ${read}(t.payload_json, '${path}') END`);
  const indexedLocalLauncher = sql.literal(
    `CASE WHEN json_valid(t.payload_json)
      AND json_extract(t.payload_json, '$.launchedBy.kind') = 'launch'
      AND json_extract(t.payload_json, '$.launchedBy.via') IS NOT 'delegate_task'
      AND json_extract(t.payload_json, '$.launchedBy.environmentId') IS NULL
      THEN json_extract(t.payload_json, '$.launchedBy.threadId') END`,
  );
  const activeShellIndex = sql.literal(
    "INDEXED BY orchestration_v2_projection_threads_active_shell_idx",
  );
  const activeRunsIndex = sql.literal(
    "INDEXED BY orchestration_v2_projection_runs_active_status_idx",
  );
  const pendingRequestsIndex = sql.literal(
    "INDEXED BY orchestration_v2_projection_runtime_requests_pending_thread_idx",
  );
  const pendingItemsIndex = sql.literal(
    "INDEXED BY orchestration_v2_projection_turn_items_shell_pending_idx",
  );
  const selectActiveShellIndex = () =>
    sql<ActiveShellIndexRow>`
      SELECT
        t.thread_id,
        t.project_id,
        ${indexedField("$.lineage.relationshipToParent")} AS relationship_to_parent,
        ${indexedField("$.lineage.parentThreadId")} AS parent_thread_id,
        ${indexedField("$.lineage.rootThreadId")} AS root_thread_id,
        ${indexedField("$.sideChatOf")} AS side_chat_of,
        ${indexedLocalLauncher} AS local_launcher_thread_id,
        ${indexedField("$.settledOverride")} AS settled_override,
        ${indexedField("$.settledAt")} AS settled_at,
        ${indexedField("$.pinnedAt")} AS pinned_at,
        ${indexedField("$.pinOrderKey")} AS pin_order_key,
        ${indexedField("$.snoozedUntil")} AS snoozed_until,
        -- Strict superset of isLiveSubagentShell: each source is one list for the whole read,
        -- served by its partial index so finished threads cost no secondary lookups.
        (
          t.thread_id IN (
            SELECT r.thread_id FROM orchestration_v2_projection_runs r ${activeRunsIndex}
            WHERE r.status IN ('preparing', 'queued', 'starting', 'running', 'waiting')
          )
          OR t.thread_id IN (
            SELECT request.thread_id
            FROM orchestration_v2_projection_runtime_requests request ${pendingRequestsIndex}
            WHERE request.status = 'pending'
          )
          OR t.thread_id IN (
            SELECT handoff.thread_id FROM orchestration_v2_projection_turn_items handoff
            WHERE handoff.type IN ('human_handoff', 'secret_request')
              AND handoff.status = 'waiting'
          )
          OR t.thread_id IN (
            SELECT item.thread_id
            FROM orchestration_v2_projection_turn_items item ${pendingItemsIndex}
            WHERE item.type IN ('command_execution', 'dynamic_tool', 'subagent')
              AND item.status NOT IN ('completed', 'interrupted', 'failed', 'cancelled')
          )
          OR t.thread_id IN (
            SELECT coalesce(
              nullif(provider_thread.thread_id, ''),
              json_extract(provider_thread.payload_json, '$.appThreadId')
            )
            FROM orchestration_v2_projection_provider_threads provider_thread
            WHERE provider_thread.has_pending_background_work = 1
          )
          -- Only a thread with a pull request link parses its payload. CASE, not AND: SQLite
          -- evaluates both AND operands here.
          OR CASE WHEN ${indexedField("$.pullRequests[0]", "json_type")} IS NOT NULL
            THEN EXISTS (
              SELECT 1 FROM json_each(t.payload_json, '$.pullRequests') link
              WHERE json_extract(link.value, '$.watch') IS NOT NULL
            )
            ELSE 0 END
        ) AS may_be_live
      FROM orchestration_v2_projection_threads t ${activeShellIndex}
      WHERE t.deleted_at IS NULL
        AND t.archived_at IS NULL
      ORDER BY t.updated_at ASC, t.thread_id ASC
    `.pipe(Effect.map((rows) => rows.map(activeShellIndexEntryFromRow)));

  return {
    selectShellThreadRows,
    selectActiveShellIndex,
    isIdleCompactionMessage,
    isIdleCompactionRun,
    isSilentShellRun,
  };
};

// These row helpers run inside the enclosing snapshot or thread-read span.
export const selectShellDecodeRows = Effect.fnUntraced(function* (input: {
  readonly targetThreadIds: ReadonlySet<ThreadId>;
  readonly threadRows: ReadonlyArray<ShellThreadRow>;
  readonly providerThreadRows: ReadonlyArray<{
    readonly thread_id: string;
    readonly has_pending_background_tasks: number;
    /** thread_id, or the payload's appThreadId when thread_id is empty (pendingBackgroundDataByThreadId). */
    readonly owner_thread_id: string | null;
  }>;
  readonly pendingTurnItemRows: ReadonlyArray<{ readonly thread_id: string }>;
}) {
  const { targetThreadIds, threadRows, providerThreadRows, pendingTurnItemRows } = input;
  const shellIndex = yield* reduceShellChunks(
    threadRows,
    { subagentThreadIds: [] as ThreadId[], subagentParentIds: new Set<string>() },
    (result, row) => {
      if (
        targetThreadIds.has(ThreadId.make(row.thread_id)) &&
        row.lineage_relationship === "subagent"
      ) {
        result.subagentThreadIds.push(ThreadId.make(row.thread_id));
        if (row.lineage_parent_thread_id !== null)
          result.subagentParentIds.add(row.lineage_parent_thread_id);
      }
    },
  );
  const providerIds = yield* reduceShellChunks(
    providerThreadRows,
    new Set<string>(),
    (ids, row) => {
      if (row.has_pending_background_tasks === 1 && row.owner_thread_id !== null)
        ids.add(row.owner_thread_id);
    },
  );
  const pendingIds = yield* reduceShellChunks(
    pendingTurnItemRows,
    new Set<string>(),
    (ids, row) => {
      ids.add(row.thread_id);
    },
  );
  const { keep, rowsById } = yield* reduceShellChunks(
    threadRows,
    { keep: new Set<string>(), rowsById: new Map<string, ShellThreadRow>() },
    (result, row) => {
      result.rowsById.set(row.thread_id, row);
      if (
        row.lineage_relationship !== "subagent" ||
        shellIndex.subagentParentIds.has(row.thread_id) ||
        row.activity_run_status !== null ||
        row.active_run_id !== null ||
        (row.latest_run_status !== null &&
          !["completed", "interrupted", "failed", "cancelled", "rolled_back"].includes(
            row.latest_run_status,
          )) ||
        row.pending_request_payload_json !== null ||
        row.pending_secret_request_payload_json !== null ||
        row.has_pull_request_watch === 1 ||
        providerIds.has(row.thread_id) ||
        pendingIds.has(row.thread_id)
      )
        result.keep.add(row.thread_id);
    },
  );
  const pending = [...keep];
  let processed = 0;
  for (let next = pending.pop(); next !== undefined; next = pending.pop()) {
    if (processed > 0 && processed % 250 === 0) yield* Effect.yieldNow;
    processed++;
    const row = rowsById.get(next);
    if (row === undefined) continue;
    for (const dependency of [
      row.forked_from_run_source_thread_id,
      row.local_launcher_thread_id,
      row.lineage_relationship === "subagent" ? row.lineage_parent_thread_id : null,
    ]) {
      if (dependency !== null && rowsById.has(dependency) && !keep.has(dependency)) {
        keep.add(dependency);
        pending.push(dependency);
      }
    }
  }
  return { shellIndex, keep };
});

export function shellStatusFromStoredRunStatus(
  status: string | null,
): OrchestrationV2ShellThreadStatus {
  switch (status) {
    case null:
      return "idle";
    case "preparing":
    case "queued":
    case "starting":
    case "running":
    case "waiting":
    case "completed":
    case "interrupted":
    case "failed":
    case "cancelled":
    case "rolled_back":
      return status;
    default:
      return "failed";
  }
}

export type ShellRunRow = {
  readonly thread_id: string;
  readonly run_id: string;
  readonly ordinal: number;
  readonly rolled_back_at: string | null;
};

export type ShellRunItemCountRow = {
  readonly thread_id: string;
  readonly run_id: string;
  readonly item_count: number;
};

export type ShellItemCountRow = {
  readonly thread_id: string;
  readonly item_count: number;
  readonly runless_item_count: number;
};

export const shellForkSourceIds = Effect.fnUntraced(function* (
  rows: ReadonlyArray<{ readonly forked_from_run_source_thread_id: string | null }>,
) {
  const ids = yield* reduceShellChunks(rows, new Set<ThreadId>(), (result, row) => {
    if (row.forked_from_run_source_thread_id !== null)
      result.add(ThreadId.make(row.forked_from_run_source_thread_id));
  });
  return [...ids];
});

export const runMapsByThreadId = Effect.fnUntraced(function* (input: {
  readonly runRows: ReadonlyArray<ShellRunRow>;
  readonly itemCountRows: ReadonlyArray<ShellRunItemCountRow>;
}) {
  const runsByThreadId = new Map<ThreadId, Map<RunId, ShellRun>>();
  yield* reduceShellChunks(input.runRows, runsByThreadId, (_, row) => {
    const threadId = ThreadId.make(row.thread_id);
    const runId = RunId.make(row.run_id);
    const existing = runsByThreadId.get(threadId) ?? new Map<RunId, ShellRun>();
    existing.set(runId, {
      ordinal: row.ordinal,
      rolledBackAt: row.rolled_back_at === null ? null : DateTime.makeUnsafe(row.rolled_back_at),
    });
    runsByThreadId.set(threadId, existing);
  });
  const itemCountsByThreadId = new Map<ThreadId, Map<RunId, number>>();
  yield* reduceShellChunks(input.itemCountRows, itemCountsByThreadId, (_, row) => {
    const threadId = ThreadId.make(row.thread_id);
    const runId = RunId.make(row.run_id);
    const existing = itemCountsByThreadId.get(threadId) ?? new Map<RunId, number>();
    existing.set(runId, row.item_count);
    itemCountsByThreadId.set(threadId, existing);
  });
  return { runsByThreadId, itemCountsByThreadId };
});

export const shellItemCountMap = Effect.fnUntraced(function* (
  rows: ReadonlyArray<ShellItemCountRow>,
) {
  return yield* reduceShellChunks(
    rows,
    new Map<ThreadId, { itemCount: number; runlessItemCount: number }>(),
    (result, row) =>
      result.set(ThreadId.make(row.thread_id), {
        itemCount: row.item_count,
        runlessItemCount: row.runless_item_count,
      }),
  );
});

export const worktreePathsMatch = (path: string | null, target: string | undefined) =>
  target === undefined ||
  (path !== null &&
    normalizeProjectPathForComparison(path) === normalizeProjectPathForComparison(target));
