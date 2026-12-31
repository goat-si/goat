// FakeHost's module-level helpers: log line and card builders, frame redaction, demo defaults and shared counters.
import type { ThreadWorkspace,WorkspaceStrategy } from "@goat2/contracts-rs";
import { DEFAULT_PROACTIVE_BOT_SETTINGS } from "@goat2/client";
import type { BotProfile,ClientFrame,DiffList,HostSettings,LogLine,ThreadCard,TurnItem } from "../wire.ts";
import { type Ev } from "./types.ts";


/** Process-wide demo sequences shared by every FakeHost (card seqs, demo project ids, forge scope ids). */
export const fakeHostCounters = {
  cardSeq: 1000,
  /** Ids of projects the demo host creates (C5-15). */
  project: 0,
  forgeScope: 0,
};

export const encodedBytes = (value: unknown) => new TextEncoder().encode(JSON.stringify(value)).length;

/** The context the host repeats before a partial turn page; completed items never repeat. */
export function inheritedContext(lines: readonly LogLine[], before: number, selected: readonly LogLine[]): LogLine[] | null {
  const runs = new Set<string>();
  const inputs = new Set<string>();
  for (const line of selected) {
    if (line.type === "run.started") { runs.add(line.runId); for (const id of line.inputIds) inputs.add(id); }
    else if (line.type === "run.accepted" || line.type === "run.finished" || line.type === "item.completed") runs.add(line.runId);
    else if (line.type === "input.accepted" || line.type === "input.changed") inputs.add(line.inputId);
    else if (line.type === "input.delivered") { runs.add(line.runId); inputs.add(line.inputId); }
  }
  const context: LogLine[] = [];
  let scanned = 0;
  for (const line of [...lines].reverse()) {
    if (line.seq >= before) continue;
    if (++scanned > 8192) return null;
    let needed = line.type === "checkpoint";
    if (line.type === "run.started" && runs.has(line.runId)) { for (const id of line.inputIds) inputs.add(id); needed = true; }
    else if (line.type === "input.delivered" && (runs.has(line.runId) || inputs.has(line.inputId))) { inputs.add(line.inputId); needed = true; }
    else if ((line.type === "input.accepted" || line.type === "input.changed") && inputs.has(line.inputId)) needed = true;
    if (needed) context.push(line);
    if (line.type === "checkpoint") break;
  }
  return context.reverse();
}

/** The fake has the whole log in memory; use the host's checkpoint and byte boundaries for fresh replay. */
export function fakeFreshTail(lines: readonly LogLine[], maxTurns: number, maxBytes: number, compact: boolean): LogLine[] {
  const reversed: LogLine[] = [];
  const waiting = new Set<string>();
  let runs = 0;
  let bestLength: number | undefined;
  let bytes = 0;
  let stopped = false;
  for (const entry of [...lines].reverse()) {
    const size = encodedBytes(entry) + 1;
    if (compact) {
      if (reversed.length > 0 && bytes + size > maxBytes) { stopped = true; break; }
      bytes += size;
    } else if (bestLength !== undefined) {
      bytes += size;
      if (bytes > maxBytes) { stopped = true; break; }
    }
    if (entry.type === "run.started") { runs++; for (const id of entry.inputIds) waiting.add(id); }
    else if (entry.type === "input.accepted") waiting.delete(entry.inputId);
    reversed.push(entry);
    if (entry.type === "checkpoint" && runs > 0 && waiting.size === 0) {
      if (!compact && bestLength === undefined) bytes = 0;
      bestLength = reversed.length;
      if (runs >= maxTurns) { stopped = true; break; }
    }
  }
  if (stopped && bestLength !== undefined) reversed.length = bestLength;
  return reversed.reverse();
}

export type AuthResponse = Extract<ClientFrame, { type: "provider_auth_respond" }>["response"];

/** Credentials values and terminal data are secrets: keep the shape, never the values. */
export function redactAuthResponse(r: AuthResponse): AuthResponse {
  if (r.type === "credentials") return { type: "credentials", values: Object.fromEntries(Object.keys(r.values).map((k) => [k, "<redacted>"])) };
  if (r.type === "terminal") return { ...r, data: "<redacted>" };
  return r;
}

/** A client frame as the test log keeps it: secrets replaced, the shape kept. */
export function redactFrame(frame: ClientFrame): ClientFrame {
  if (frame.type === "terminal_input") return { ...frame, data: "<redacted>" };
  if (frame.type === "provider_auth_respond") return { ...frame, response: redactAuthResponse(frame.response) };
  // A secret answer keeps only its kind (save, save_login, save_card, use_saved_card, decline, reference).
  if (frame.type === "answer_secret_request") return { ...frame, answer: { type: frame.answer.type } as typeof frame.answer };
  if (frame.type === "set_provider_instance") {
    // Environment values are secrets and config values can be home paths: names only.
    const out = { ...frame };
    if (frame.environment) out.environment = frame.environment.map((e) => ({ ...e, value: e.value === null ? null : "<redacted>" }));
    if (frame.config) out.config = Object.fromEntries(Object.entries(frame.config).map(([k, v]) => [k, v === null ? null : "<redacted>"]));
    return out;
  }
  if (frame.type === "upsert_mcp_server") {
    // MCP env/headers carry write-only secrets: keep keys and kinds only.
    const redactEntries = (entries: Record<string, unknown> | undefined) =>
      Object.fromEntries(Object.entries(entries ?? {}).map(([k]) => [k, { kind: "keep" as const }]));
    const server =
      frame.server.transport === "stdio"
        ? { ...frame.server, env: redactEntries(frame.server.env) }
        : { ...frame.server, headers: redactEntries(frame.server.headers) };
    return { ...frame, server };
  }
  if (frame.type === "create_secret" || frame.type === "rotate_secret" || frame.type === "hold_composer_secret" || frame.type === "scrub_thread_secret") return { ...frame, value: "<redacted>" };
  if (frame.type === "change_vault_password") return { ...frame, password: "<redacted>" };
  if (frame.type === "save_vault_login" || frame.type === "check_vault_login") return { ...frame, login: { ...frame.login, username: "<redacted>", password: "<redacted>" } };
  // A new Vault item keeps only its kind.
  if (frame.type === "create_vault_item") return { ...frame, item: { ...frame.item, content: { type: frame.item.content.type } as typeof frame.item.content } };
  if (frame.type === "unlock_vault" && frame.passphrase !== undefined) return { ...frame, passphrase: "<redacted>" };
  if (frame.type === "bot_channel" && frame.request.op === "upsert_sidecar_slot" && frame.request.slot.bearerToken !== undefined) {
    return { ...frame, request: { ...frame.request, slot: { ...frame.request.slot, bearerToken: "<redacted>" } } };
  }
  if (frame.type === "proactive_action" && frame.action.action === "update_discord_token" && frame.action.token !== undefined) {
    return { ...frame, action: { action: "update_discord_token", token: "<redacted>" } };
  }
  return frame;
}

export function line(seq: number, at: string, ev: Ev): LogLine {
  return { v: 1, seq, at, ...ev } as LogLine;
}

/** The remote-checkpoints scene's `vcs_diff` turn list: turn 0 before the first run, then one per finished run, each
 * with one changed file; the shown turn is `runId`'s, else the latest. */
export function demoTurnCheckpoints(lines: readonly LogLine[], runId: string | undefined): DiffList {
  const runs = lines.flatMap((l) => (l.type === "run.finished" ? [l.runId] : []));
  const file = (n: number) => ({ path: `src/fleet-load-${n}.ts`, previousPath: null, changeType: "modified", additions: 12, deletions: 3 });
  const turns = [
    { turn: 0, runId: null, status: "ready", capturedAt: lines[0]?.at ?? "", files: { count: 0, additions: 0, deletions: 0 } },
    ...runs.map((id, i) => ({ turn: i + 1, runId: id, status: "ready", capturedAt: lines[0]?.at ?? "", files: { count: 1, additions: 12, deletions: 3 } })),
  ];
  const shown = runId !== undefined && runs.includes(runId) ? runs.indexOf(runId) + 1 : runs.length;
  return {
    scope: "turn", state: "ready", turn: shown, ...(shown > 0 ? { runId: runs[shown - 1] } : {}),
    from: "1".repeat(40), to: "2".repeat(40), files: shown > 0 ? [file(shown)] : [],
    totals: shown > 0 ? { count: 1, additions: 12, deletions: 3 } : { count: 0, additions: 0, deletions: 0 },
    turns, restoreSafety: { externalEditCount: 0, externalEditPaths: [], truncated: false },
  } as DiffList;
}

export function item(threadId: string, runId: string, id: string, at: string, body: Record<string, unknown> & { type: TurnItem["type"] }): TurnItem {
  return {
    id, threadId, runId, providerThreadId: null, providerTurnId: null, nativeItemRef: null, parentItemId: null,
    ordinal: 0, status: "completed", title: null, startedAt: at, completedAt: at, updatedAt: at, ...body,
  } as TurnItem;
}

/**
 * A parent archive's cascade stamp: nanosecond precision, as goat2-host (`SecondsFormat::Nanos`). The clock's stamp is
 * first written with milliseconds, so a stamp without them still differs from a direct archive's.
 */
export function cascadeStamp(at: string): string {
  return new Date(at).toISOString().replace(/\.(\d{3})Z$/, ".$1000000Z");
}

export function defaultFakeHostSettings(overrides?: Partial<HostSettings>): HostSettings {
  return {
    providerOrder: [],
    goatBotAlerts: "needs_you",
    newWorktreesStartFromOrigin: true,
    textGenerationModelSelection: { instanceId: "codex", model: "gpt-6-luna", options: [{ id: "reasoningEffort", value: "low" }] },
    sourceControlWritingStyle: "repo_conventions",
    githubAccountChoices: {},
    pullRequestWatchPolicySupported: true,
    pullRequestWatchPolicy: { checksFailed: "react", checksPassed: "react", humanRemarks: "react", botRemarks: "ignore", allowedBotLogins: [], conflicts: "react", conflictMaxIdleDays: 3 },
    sourceControlCustomInstructions: "",
    followChangeRequestTemplates: true,
    threadTitleInstructions: "",
    disabledGlobalSkills: [],
    agentToolListing: "core",
    enableAgentThemeWrites: false,
    mcpLazyStartServers: [],
    mcpEagerServers: [],
    disabledBuiltInSkills: [],
    mcpServers: {},
    storageCleanup: { worktreeKeepWhen: "uncommitted-changes", worktreeAfterDays: 7, worktreeSettledAfterDays: null, worktreeOnMerge: true, worktreeOnDelete: true, worktreeUnchanged: false, worktreeOnArchive: true, worktreeSnapshotChanges: true, worktreeKeepRecent: 15, worktreeCleanupPreview: true, worktreeSnapshotDays: 30 },
    snoozePresets: [
      { kind: "after", minutes: 60 },
      { kind: "after", minutes: 180 },
      { kind: "at", day: "today", time: "18:00" },
      { kind: "at", day: "tomorrow", time: "09:00" },
      { kind: "at", day: "monday", time: "09:00" },
    ],
    snoozeLimitedThreads: false,
    autoResumeLimitedThreads: false,
    sidebarAutoSettleOnMerge: true,
    sidebarAutoSettleKeepPullRequests: false,
    promptSuggestions: true,
    defaultExecutionMachine: "last",
    keepAwakeWhileAgentsWork: true,
    computerUseEnabled: true,
    remoteLiveAccess: { devices: "control", desktop: "control", browser: "control" },
    browserCaptureRedaction: "skip-localhost",
    showAgentCursor: true,
    cursorNameLabel: "minimal",
    cursorWindowBorder: true,
    memoryEnabled: true,
    memorySyncEnabled: true,
    proactiveBot: DEFAULT_PROACTIVE_BOT_SETTINGS,
    ...overrides,
  };
}

export function blankCard(id: string, kind: ThreadCard["kind"], title: string, at: string, o: { botId: string | null; parent: ThreadCard["parent"]; model: string; cwd: string; projectId?: string | null }): ThreadCard {
  return {
    interactionMode: "default", id, kind, title, projectId: o.projectId ?? null, botId: o.botId, parent: o.parent,
    ...(o.cwd.trim() ? { effectiveCwd: o.cwd.trim() } : {}),
    engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: o.model }, runtimeMode: "full-access", cwd: o.cwd }, engineRef: null,
    status: "idle", needsYou: null, latestAnswerExcerpt: "", children: { running: 0, total: 0 }, archivedAt: null,
    followUpMode: kind === "bot" ? "followup" : "steer", updatedAt: at, epoch: "demo", appliedSeq: 0, cardSeq: ++fakeHostCounters.cardSeq,
  };
}

/** The workspace P5-W's host gives a thread started with a strategy (goat2 9fbe006: crates/goat2-host/src/worktree), the
 * demo's way: the host prepares a managed worktree or attaches an existing one (preparation "preparing", then "ready";
 * prepare.rs) and the demo skips straight to ready: a managed worktree on goat/<hex> (unless a branch is given), an
 * existing worktree attached unmanaged; root only records the branch (no checkout, v1 launchBranch.ts). */
export function demoWorkspace(root: string, strategy: WorkspaceStrategy, threadId: string): ThreadWorkspace {
  if (strategy.type === "worktree" || strategy.type === "snapshot") {
    const hex = Array.from(threadId).reduce((h, c) => (h * 31 + c.charCodeAt(0)) >>> 0, 7).toString(16).padStart(8, "0").slice(0, 8);
    const name = root.split("/").filter(Boolean).at(-1) ?? "project";
    return { mode: "worktree", root, worktreePath: `/Users/you/.goat2/worktrees/${name}-${hex}`, branch: (strategy.type === "worktree" ? strategy.branch : undefined) ?? `goat/${hex}`, baseRef: (strategy.type === "worktree" ? strategy.baseRef : undefined) ?? "HEAD", managed: true, preparation: "ready" };
  }
  if (strategy.type === "existing_worktree") {
    return { mode: "worktree", root, worktreePath: strategy.worktreePath, branch: strategy.branch ?? null, baseRef: null, managed: false, preparation: "ready" };
  }
  return { mode: "local", root, worktreePath: null, branch: strategy.branch ?? null, baseRef: null, managed: false, preparation: null };
}

export function updatedFakeBot(prev: BotProfile, frame: Extract<ClientFrame, { type: "update_bot" }>): BotProfile {
  const bot: BotProfile = {
    ...prev,
    ...(frame.name !== undefined ? { name: frame.name } : {}),
    ...(frame.purpose !== undefined ? { purpose: frame.purpose } : {}),
    ...(frame.face !== undefined ? { face: frame.face } : {}),
    ...(frame.defaultModelSelection !== undefined ? { defaultModelSelection: frame.defaultModelSelection } : {}),
    ...(frame.runtimeMode !== undefined ? { runtimeMode: frame.runtimeMode } : {}),
    ...(frame.finalConfirm !== undefined ? { finalConfirm: frame.finalConfirm } : {}),
    ...(frame.instructions !== undefined ? { instructions: frame.instructions } : {}),
    ...(frame.tools !== undefined ? { tools: frame.tools } : {}),
  };
  if (frame.defaultWorkMachineId === null) delete bot.defaultWorkMachineId;
  else if (frame.defaultWorkMachineId !== undefined) bot.defaultWorkMachineId = frame.defaultWorkMachineId;
  return bot;
}
