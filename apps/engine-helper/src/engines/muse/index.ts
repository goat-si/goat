import { execFile } from "node:child_process";
import { promisify } from "node:util";
import type { EngineHost, EngineModule, EngineSession } from "../../engine.ts";
import { errorItem, item, TOOL_OUTPUT_READ_MAX_BYTES } from "../../items.ts";
import { detectGoatScreenCall, extractGoatCallTarget, extractGoatToolName, formatGoatScreenApproval, isNonCacheableGoatApproval, sanitizeApprovalPart, type FormattedApproval } from "../../screenApproval.ts";
import { failureCategory, safeFailure } from "../../failures.ts";
import { HelperError, type EngineEvent, type EngineInput, type InitializeParams, type Instructions, type RequestAnswer, type TurnSettings, type TurnStartResult, type SteerResult, type ProbeParams, type ProbeResult } from "../../protocol.ts";
import { createSafeHost, type SafeEngineHost } from "../../redact.ts";
import { clampPercent, isRecord } from "../../usageLimitsCommon.ts";
import type { ProviderUsageSnapshot, ThreadTokenUsageSnapshot } from "@goat2/contracts-rs";
import { createMuseHost, museEnvironment } from "./sdk.ts";
import { buildMuseInputParts, buildMuseTextParts } from "./attachments.ts";
import { projectMuseItem } from "./presentation.ts";
import { generateMuseText } from "./textGeneration.ts";

type Native = Record<string, any>;
type Host = Awaited<ReturnType<typeof createMuseHost>>;
type Active = { id: string; native: string; interrupted: boolean; admitted: boolean; draining: boolean; queue: Array<[string, Native]>; items: Map<string, Native>; deltaBytes: Map<string, Map<string, number>>; completed: Set<string>; joined: Set<string>; done: Promise<void>; finish: () => void; retries: Map<string, { attempt: number; maxAttempts: number | null; retryDelayMs: number | null }> };
const environment = (params: InitializeParams | ProbeParams) => ({ ...process.env, ...params.launch?.env });
const launchOptions = (params: InitializeParams | ProbeParams) => ({ binary: params.launch?.binary || "muse", ...(params.launch?.args ? { args: params.launch.args } : {}), ...(params.cwd ? { cwd: params.cwd } : {}), env: environment(params) });
const textInput = (inputs: readonly EngineInput[]) => inputs.map((input) => input.text).filter(Boolean).join("\n");
async function deadline<T>(operation: Promise<T>, ms: number): Promise<T> {
  let timer: NodeJS.Timeout | undefined;
  try {
    return await Promise.race([operation, new Promise<never>((_, reject) => {
      timer = setTimeout(() => reject(new Error("Muse operation timed out")), ms);
      timer.unref();
    })]);
  } finally { if (timer) clearTimeout(timer); }
}
const count = (value: unknown) => typeof value === "number" && Number.isSafeInteger(value) && value >= 0 ? value : undefined;

const LATEST_DATE_MS = 8.64e15;
const isDateMillis = (value: unknown): value is number =>
  typeof value === "number" && Number.isFinite(value) && value > 0 && value <= LATEST_DATE_MS;

/**
 * Parse account-wide Muse `usage/changed` payload into a `ProviderUsageSnapshot`.
 * Ported from GOAT v1 `packages/provider-muse/src/server/usageLimits.ts:9-33` and
 * `protocol.ts:165-184` (@916b5ccc1b2).
 */
export function parseMuseSubscriptionUsage(
  payload: unknown,
  providerInstanceId: string,
): ProviderUsageSnapshot | undefined {
  if (!isRecord(payload)) return undefined;
  const { observedAtMs, tier, window, weekly } = payload;
  if (!isDateMillis(observedAtMs) || typeof tier !== "string") return undefined;
  if (!isRecord(window) || !isRecord(weekly)) return undefined;
  const win = window;
  const wk = weekly;
  const windowDurationMins =
    typeof win.windowDurationMins === "number" && Number.isFinite(win.windowDurationMins)
      ? Math.round(win.windowDurationMins)
      : NaN;
  if (
    typeof win.usedPercent !== "number" ||
    !Number.isFinite(win.usedPercent) ||
    win.usedPercent < 0 ||
    !Number.isSafeInteger(windowDurationMins) ||
    windowDurationMins < 1 ||
    !isDateMillis(win.resetsAtMs)
  ) {
    return undefined;
  }
  if (
    typeof wk.usedPercent !== "number" ||
    !Number.isFinite(wk.usedPercent) ||
    wk.usedPercent < 0 ||
    !isDateMillis(wk.resetsAtMs)
  ) {
    return undefined;
  }
  return {
    providerInstanceId,
    checkedAt: new Date(observedAtMs).toISOString(),
    windows: [
      {
        id: "session",
        kind: "session",
        label: "Session",
        usedPercent: clampPercent(win.usedPercent),
        resetsAt: new Date(win.resetsAtMs).toISOString(),
        windowDurationMins,
      },
      {
        id: "weekly",
        kind: "weekly",
        label: "Weekly",
        usedPercent: clampPercent(wk.usedPercent),
        resetsAt: new Date(wk.resetsAtMs).toISOString(),
        windowDurationMins: 7 * 24 * 60,
      },
    ],
  };
}

// Values GOAT generates (request handles, request item IDs, question IDs, option values) carry
// no engine text and are matched when an answer comes back: they are kept as generated.
// Redaction covers every string of an event, whatever its field name, including everything
// inside Muse's payloads (tool input, args, text, nested objects). Afterwards only the helper's
// own envelope fields are put back, at their exact paths and only with values from their fixed
// vocabulary, plus the values GOAT generates (turn IDs, handles), which carry no engine text.
const vocab = (...values: string[]) => new Set(values);
const MUSE_STATUSES = vocab("pending", "waiting", "running", "inProgress", "completed", "failed", "cancelled", "interrupted", "declined");
const MUSE_ITEM_TYPES = vocab("assistant_message", "reasoning", "subagent", "compaction", "command_execution", "file_change", "web_search", "dynamic_tool", "approval_request", "user_input_request", "error", "todo_list", "user_message");
const MUSE_STREAM_KINDS = vocab("assistant_text", "reasoning_text", "reasoning_summary_text", "plan_text", "command_output", "file_change_output", "unknown");
const MUSE_REQUEST_KINDS = vocab("approval", "question", "signin");
const MUSE_STEER_STATUSES = vocab("completed", "cancelled");
const MUSE_OUTCOMES = vocab("done", "failed", "interrupted");
const MUSE_DRIVERS = vocab("muse");
const MUSE_REF_STRENGTHS = vocab("strong", "weak", "none");
const MUSE_ITEM_REQUEST_KINDS = vocab("command", "file-read", "file-change", "mcp-elicitation", "permission");
const MUSE_ORIGINS = vocab("provider_native");
const MUSE_FAILURE_CLASSES = vocab("usage_limit", "provider_error", "transport_error", "permission_error", "validation_error", "unknown");
const MUSE_STEP_STATUSES = vocab("pending", "running", "completed");

type EnvelopeFields = Record<string, unknown>;

/** The object behind an event field, or undefined for a missing or scalar value. */
function envelopeFields(value: unknown): EnvelopeFields | undefined {
  return typeof value === "object" && value !== null ? (value as EnvelopeFields) : undefined;
}

function envelopeList(value: unknown): readonly unknown[] {
  return Array.isArray(value) ? value : [];
}

function restoreField(from: unknown, to: unknown, field: string, allowed?: Set<string>) {
  const source = envelopeFields(from), target = envelopeFields(to);
  if (!source || !target) return;
  const value = source[field];
  if (typeof value !== "string") return;
  if (allowed === undefined || allowed.has(value)) target[field] = value;
}

function preserveMuseEnvelope(original: EngineEvent, redacted: EngineEvent): EngineEvent {
  const event = envelopeFields(original), cleaned = envelopeFields(redacted);
  if (!event || !cleaned) return redacted;
  cleaned.type = event.type;
  restoreField(event, cleaned, "turnId");
  restoreField(event, cleaned, "streamKind", MUSE_STREAM_KINDS);
  restoreField(event, cleaned, "kind", MUSE_REQUEST_KINDS);
  if (typeof event.status === "string") restoreField(event, cleaned, "status", MUSE_STATUSES);
  else restoreField(event.status, cleaned.status, "type", MUSE_STEER_STATUSES);
  restoreField(event.outcome, cleaned.outcome, "type", MUSE_OUTCOMES);
  restoreField(event.locator, cleaned.locator, "turnId");
  const item = envelopeFields(event.item), out = envelopeFields(cleaned.item);
  if (item && out) {
    restoreField(item, out, "type", MUSE_ITEM_TYPES);
    restoreField(item, out, "status", MUSE_STATUSES);
    restoreField(item, out, "providerTurnId");
    restoreField(item.nativeItemRef, out.nativeItemRef, "driver", MUSE_DRIVERS);
    restoreField(item.nativeItemRef, out.nativeItemRef, "strength", MUSE_REF_STRENGTHS);
    restoreField(item, out, "requestKind", MUSE_ITEM_REQUEST_KINDS);
    restoreField(item, out, "origin", MUSE_ORIGINS);
    restoreField(item, out, "driver", MUSE_DRIVERS);
    restoreField(item.failure, out.failure, "class", MUSE_FAILURE_CLASSES);
    const outSteps = envelopeList(out.steps);
    envelopeList(item.steps).forEach((step, index) => restoreField(step, outSteps[index], "status", MUSE_STEP_STATUSES));
  }
  if (event.type === "provider_usage") {
    // Every field in provider_usage is fixed vocabulary, ISO timestamp, finite number, or GOAT's own instanceId.
    cleaned.usage = event.usage;
    return redacted;
  }
  if (event.type === "request_closed" || event.type === "continuation_requested" || event.type === "continuation_withdrawn") cleaned.key = event.key;
  // The continuation offer's text is GOAT's fixed sentence.
  if (event.type === "continuation_requested") cleaned.text = event.text;
  if (event.type !== "request_opened" && event.type !== "session_request_opened") return redacted;
  cleaned.key = event.key; cleaned.itemId = event.itemId;
  // A question's summary is GOAT's fixed text, never Muse's.
  if (event.kind === "question") cleaned.summary = event.summary;
  if (item && out) {
    out.id = item.id; out.requestId = item.requestId;
    const outQuestions = envelopeList(out.questions);
    envelopeList(item.questions).forEach((entry, index) => {
      const question = envelopeFields(entry), target = envelopeFields(outQuestions[index]);
      if (!question || !target) return;
      target.id = question.id;
      const outOptions = envelopeList(target.options);
      envelopeList(question.options).forEach((choice, at) => {
        const option = envelopeFields(choice), targetOption = envelopeFields(outOptions[at]);
        if (option && targetOption) targetOption.value = option.value;
      });
    });
  }
  return redacted;
}

// Adapted from adapter.ts:250-299, 1255-1460 and museInbox.ts:11-48 at 916b5ccc1b2.
class MuseSession implements EngineSession {
  readonly engineRef: string;
  private active: Active | undefined;
  private closed = false;
  /**
   * Workflow-child approvals under full access that Muse has not settled yet, each with the token
   * of its latest accept: an accept a newer update replaced no longer owns the approval.
   */
  private readonly childAccepts = new Map<string, object>();
  /**
   * The handle each native request is shown under. Handles are opaque ("approval:<uuid>",
   * "question:<uuid>") and carry no engine text, so redaction can never change a key and no
   * native ID reaches a stored key, item ID or locator; the native ID goes back to Muse only in
   * approval/decide and userInput/answer. Each new revision of a shown request gets a new handle
   * and the old one is closed; an answer to an old or unknown handle decides nothing.
   */
  private readonly shownKeys = new Map<string, string>();
  private starting = false;
  private uncertain = false;
  private pending = new Map<string, Native>();
  /** A held background turn, offered to the host under a GOAT handle (never Muse's turn ID). */
  private wake: { id: string; offer: string; events: Array<[string, Native]> } | undefined;
  /** The thread's latest usage snapshot (v1 thread.contextUsage, merged as adapter.ts:1268-1289, 1461-1480 do). */
  private usage: ThreadTokenUsageSnapshot | undefined;
  private preamble: string;
  /** The first accepted turn carried the preamble; withdrawMemory never adds it back. */
  private preambleSent = false;
  private model: string;
  private readonly deltaKinds = new Map<string, "assistant_text" | "reasoning_text" | "command_output">();
  private readonly native: Host;
  private readonly params: InitializeParams;
  private readonly host: SafeEngineHost;
  constructor(native: Host, params: InitializeParams, host: EngineHost, id: string) {
    this.native = native;
    this.params = params;
    this.host = createSafeHost(host, {
      params,
      deltaHoldback: "prefix",
      preserveEnvelope: preserveMuseEnvelope,
    });
    this.engineRef = id;
    // Muse has no separate system-prompt slot on session/start or session/resume, so preserve
    // appendSystemPrompt on the first turn after resume while gating firstMessagePreamble to new sessions.
    this.preamble = this.composePreamble(params.instructions ?? null);
    this.model = params.modelSelection.model;
    const connection = native.host.connection;
    connection.onNotification(({ method, params }) => this.notify(method, params ?? {}));
    connection.onProtocolError(() => this.fail("Muse protocol error"));
    connection.onServerRequest(async (request) => {
      if (request.method === "approval/request" || request.method === "userInput/request") return {};
      throw new Error("Unsupported Muse server request");
    });
    void connection.closed.then(() => this.fail("Muse connection closed"), () => this.fail("Muse connection closed"));
    void native.host.exited.then(() => this.fail("Muse process exited"), () => this.fail("Muse process exited"));
  }
  private composePreamble(instructions: Instructions | null) {
    return (this.params.resume !== null
      ? [instructions?.appendSystemPrompt]
      : [instructions?.appendSystemPrompt, instructions?.firstMessagePreamble]
    ).filter(Boolean).join("\n\n");
  }
  /** P0-01.8: the next first prompt carries the replacement; nothing to call. */
  async withdrawMemory(instructions: Instructions | null) {
    if (!this.preambleSent) this.preamble = this.composePreamble(instructions);
  }
  private delta(turn: Active, id: string, text: string, final = false, kind: "assistant_text" | "reasoning_text" | "command_output" = "assistant_text") {
    const key = `${turn.id}:${id}`;
    if (final) {
      this.host.flushItem(key);
      this.deltaKinds.delete(key);
      return;
    }
    if (this.deltaKinds.has(key) && this.deltaKinds.get(key) !== kind) return;
    this.deltaKinds.set(key, kind);
    if (text) {
      if (kind === "assistant_text") this.host.emit({ type: "text_delta", turnId: turn.id, itemId: key, text });
      else this.host.emit({ type: "content_delta", turnId: turn.id, itemId: key, streamKind: kind, text });
    }
  }
  private fail(reason: string) {
    if (this.closed) return;
    this.closed = true;
    this.withdrawWake();
    const turn = this.active;
    this.active = undefined;
    turn?.finish();
    for (const key of this.pending.keys()) { this.pending.delete(key); this.forgetShown(key); this.host.emit({ type: "request_closed", key }); }
    if (turn?.admitted) this.host.emit({ type: "turn_finished", turnId: turn.id, outcome: { type: "failed", reason } });
    this.host.fail(reason);
    void this.native.close().catch(() => {});
  }
  private withdrawWake() {
    if (!this.wake) return;
    const key = this.wake.offer;
    this.wake = undefined;
    this.host.emit({ type: "continuation_withdrawn", key });
  }
  private async command(method: string, params: Native, commandId?: string) {
    try {
      return await deadline(this.native.host.connection.command(method, { sessionId: this.engineRef, ...params }, { ...(method === "turn/start" ? {} : { maxAttempts: 1 }), ...(commandId ? { commandId } : {}) }), 30_000);
    } catch (error) {
      if (error instanceof Error && error.message === "Muse operation timed out") this.fail("Muse request timed out");
      throw error;
    }
  }
  private emitItem(turn: Active, native: Native) {
    if (typeof native.itemId !== "string") return;
    const id = `${turn.id}:${native.itemId}`;
    if (turn.completed.has(id)) return;
    turn.completed.add(id);
    const value = projectMuseItem(native, turn.id, id, this.host.now(), this.params.modelSelection.instanceId);
    if (value) this.host.emit({ type: "item_completed", turnId: turn.id, item: value, locator: { turnId: turn.id, itemId: native.itemId } });
  }
  private notify(method: string, p: Native) {
    if (this.closed) return;
    // usage/changed is account-wide and carries no sessionId (v1 adapter.ts:1257-1264).
    if (method === "usage/changed") {
      const instanceId = this.params.instanceId?.trim() || this.params.modelSelection.instanceId;
      const usage = parseMuseSubscriptionUsage(p, instanceId);
      if (usage) this.host.emit({ type: "provider_usage", usage });
      return;
    }
    if (p.sessionId !== this.engineRef) return;
    if (method === "view/gap") return this.fail("Muse delivery gap requires session recovery");
    if (method === "session/closed") return this.fail("Muse session closed");
    const turn = this.active;
    if (turn && (!turn.admitted || turn.draining)) { if (turn.queue.length >= 2048) return this.fail("Muse event inbox exceeded capacity"); turn.queue.push([method, p]); return; }
    // Context usage is session-wide (no turn id): v1 adapter.ts:1268-1289. Bad values are ignored.
    if (method === "session/contextUsage") {
      const used = count(p.usedTokens);
      if (used === undefined) return;
      const window = count(p.windowTokens);
      this.usage = { ...this.usage, usedTokens: used, ...(window ? { maxTokens: window } : {}) };
      this.host.emit({ type: "token_usage", turnId: turn?.id ?? null, usage: this.usage });
      return;
    }
    // Workflow child approvals have their own native run and outlive GOAT turns.
    const requestKey = `${method.startsWith("approval") ? "approval" : "question"}:${method.startsWith("approval") ? p.approvalId : p.userInputId}`;
    const foreignQuestion = method.startsWith("userInput/") && (!turn || (typeof p.turnId === "string" && p.turnId !== turn.native && !turn.joined.has(p.turnId)));
    // v1 adapter.ts:1183-1199: Muse does not pass allowAll to workflow children, so under full
    // access GOAT accepts their approvals itself and shows one only if accepting fails.
    // Muse settled it: an accept still in flight must not show it afterwards.
    if (method === "approval/resolved") this.childAccepts.delete(requestKey);
    if (p.subagentOrigin !== undefined && (method === "approval/requested" || method === "approval/updated") && this.params.runtimeMode === "full-access") {
      // v1 republishes an update only for an approval it already holds.
      if (method === "approval/updated" && !this.childAccepts.has(requestKey) && !this.shownKeys.has(requestKey)) return;
      const token = {};
      this.childAccepts.set(requestKey, token);
      void this.acceptChildApproval(requestKey, token, p);
      return;
    }
    if ((p.subagentOrigin !== undefined && method.startsWith("approval/")) || foreignQuestion || (this.pending.get(this.shownKeys.get(requestKey) ?? requestKey)?.runless && (method === "approval/resolved" || method === "userInput/settled"))) {
      if (method === "approval/requested" || method === "approval/updated" || method === "userInput/requested") this.openRequest(undefined, method, p);
      else if (method === "approval/resolved" || method === "userInput/settled") this.closeRequest(method, p);
      return;
    }
    const nativeId = p.turnId ?? p.item?.turnId;
    if (this.wake && nativeId === this.wake.id) {
      if (this.wake.events.length >= 2048) return this.fail("Muse wake event buffer exceeded capacity");
      this.wake.events.push([method, p]);
      return;
    }
    if (!turn) {
      if (method === "approval/resolved" || method === "userInput/settled") this.closeRequest(method, p);
      if (method === "turn/started" && typeof p.turnId === "string" && !this.wake) {
        this.wake = { id: p.turnId, offer: `continuation:${globalThis.crypto.randomUUID()}`, events: [] };
        this.host.emit({ type: "continuation_requested", key: this.wake.offer, text: "Background work completed" });
      }
      return;
    }
    const id = p.turnId ?? p.item?.turnId;
    if (method === "turn/started" && typeof id === "string" && id !== turn.native) turn.joined.add(id);
    if (typeof id === "string" && id !== turn.native && !turn.joined.has(id) && !(method.startsWith("approval/") && p.subagentOrigin !== undefined)) return;
    if (method === "item/started" || method === "item/updated" || method === "item/completed") {
      const native = p.item;
      if (!native || typeof native.itemId !== "string") return;
      const previous = turn.items.get(native.itemId);
      if (previous && previous.revision >= native.revision) return;
      turn.items.set(native.itemId, native);
      turn.deltaBytes.delete(native.itemId);
      if (native.status !== "inProgress") this.delta(turn, native.itemId, "", true);
      if (native.kind === "subagent") this.host.emit({ type: "subagent_update", turnId: turn.id, subagentId: native.subagentId ?? native.itemId, status: native.status === "inProgress" ? "running" : native.status === "completed" ? "completed" : native.status === "cancelled" ? "cancelled" : "failed", title: native.objective ?? native.role ?? "Muse agent", progress: native.result?.summary ?? null });
      if (method === "item/completed" || (native.status !== "inProgress" && method === "item/updated")) this.emitItem(turn, native);
    } else if (method === "item/delta") {
      const native = turn.items.get(p.itemId);
      if (!native || native.status !== "inProgress" || typeof p.delta !== "string") return;
      const field = p.field ?? "text";
      if (field === "text") native.text = this.appendBoundedDelta(turn, native.itemId, "text", native.text, p.delta);
      else if (field === "output" || field === "visibleOutput") native.visibleOutput = this.appendBoundedDelta(turn, native.itemId, "visibleOutput", native.visibleOutput, p.delta);
      else if (/^summary\.(?:0|[1-9]\d?)$/.test(field)) {
        const index = Number(field.slice(8));
        native.summary ??= [];
        native.summary[index] = this.appendBoundedDelta(turn, native.itemId, field, native.summary[index], p.delta);
      } else return;
      if (native.kind === "agentMessage" && field === "text") this.delta(turn, native.itemId, p.delta);
      else if (native.kind === "reasoning" && (field === "text" || field.startsWith("summary."))) this.delta(turn, native.itemId, p.delta, false, "reasoning_text");
      else if ((native.kind === "userShell" || /shell|bash|exec_command/i.test(native.tool ?? "")) && (field === "output" || field === "visibleOutput" || field === "text")) this.delta(turn, native.itemId, p.delta, false, "command_output");
    } else if (method === "turn/completed" && p.turnId === turn.native) {
      this.active = undefined;
      turn.finish();
      for (const native of turn.items.values()) if (native.status === "inProgress") {
        this.delta(turn, native.itemId, "", true);
        this.emitItem(turn, { ...native, status: p.terminal === "completed" ? "completed" : "cancelled" });
      }
      for (const [id, retry] of turn.retries) {
        const failure = errorItem({ id: `${turn.id}:${id}`, turnId: turn.id, driver: "muse", now: this.host.now(), status: p.terminal === "completed" ? "completed" : "interrupted" }, "Muse model request retried");
        if (failure.type === "error") this.host.emit({ type: "item_completed", turnId: turn.id, item: { ...failure, retry }, locator: null });
      }
      const outcome = p.terminal === "completed" ? { type: "done" as const } : p.terminal === "cancelled" && turn.interrupted ? { type: "interrupted" as const } : { type: "failed" as const, reason: "Muse turn failed" };
      if (outcome.type === "failed") {
        const detail = String(p.error?.message ?? p.reason ?? "");
        // Muse's error text is classified only, never shown (failures.ts).
        const category = p.error?.quota !== undefined ? "usage_limit" as const : failureCategory({ status: p.error?.status, code: p.error?.code, text: detail })
          ?? (/auth|login|sign.?in|unauthor/i.test(detail) ? "auth" as const : /quota|usage.limit|rate.limit/i.test(detail) ? "usage_limit" as const : undefined);
        const classified = category === undefined ? undefined : safeFailure("Muse", category);
        if (classified?.auth) this.host.emit({ type: "auth_required", turnId: turn.id, url: null, message: "Muse requires sign-in" });
        if (classified) outcome.reason = classified.message;
        const failure = errorItem({ id: `${turn.id}:failure`, turnId: turn.id, driver: "muse", now: this.host.now(), status: "failed" }, classified?.message ?? "Muse turn failed", classified?.kind ?? "provider_error");
        this.host.emit({ type: "item_completed", turnId: turn.id, item: failure, locator: null });
      }
      for (const [key, request] of this.pending) if (!request.runless) { this.pending.delete(key); this.forgetShown(key); this.host.emit({ type: "request_closed", key }); }
      this.host.emit({ type: "turn_finished", turnId: turn.id, outcome });
    } else if ((method === "turn/retryScheduled" || method === "turn/modelRetryScheduled") && typeof p.attempt === "number") {
      // retryRows.ts: Muse counts the first request as attempt one.
      const source = p.attempt > 1 ? [...turn.retries.keys()].findLast((key) => key.startsWith(`${method}:`)) : undefined;
      const key = source ?? `${method}:${p.sourceRange?.first?.id ?? turn.retries.size}`;
      turn.retries.set(key, { attempt: p.attempt, maxAttempts: typeof p.maxAttempts === "number" ? Math.max(1, p.maxAttempts - 1) : null, retryDelayMs: typeof p.retryDelayMs === "number" ? Math.trunc(p.retryDelayMs) : null });
    } else if (method === "approval/requested" || method === "approval/updated" || method === "userInput/requested") {
      this.openRequest(turn, method, p);
    } else if (method === "approval/resolved" || method === "userInput/settled") {
      this.closeRequest(method, p);
    } else if (method === "session/tokenUsage") {
      // v1 adapter.ts:1461-1480: turn token counts join the snapshot only once context usage is known.
      const u = p.usage ?? {};
      if (!this.usage) return;
      const fields = { inputTokens: count(u.inputTokens), outputTokens: count(u.outputTokens), cachedInputTokens: count(u.cacheReadTokens ?? u.cachedTokens), reasoningOutputTokens: count(u.reasoningTokens) };
      for (const [key, value] of Object.entries(fields)) if (value !== undefined) (this.usage as Record<string, unknown>)[key] = value;
      this.host.emit({ type: "token_usage", turnId: turn.id, usage: { ...this.usage } });
    } else if (method === "session/todoListChanged" && Array.isArray(p.items)) {
      const key = `${turn.id}:todo`;
      const steps = p.items.filter((v: Native) => typeof v.text === "string" && v.text.trim() && v.status !== "cancelled").map((v: Native, i: number) => ({ id: `${key}:${i}`, text: v.text.trim(), status: v.status === "completed" ? "completed" as const : v.status === "inProgress" ? "running" as const : "pending" as const }));
      const value = item({ id: key, turnId: turn.id, driver: "muse", now: this.host.now() }, "todo_list", { planId: key, steps });
      this.host.emit({ type: "item_completed", turnId: turn.id, item: value, locator: { turnId: turn.id, itemId: "todo" } });
    }
  }
  private appendBoundedDelta(turn: Active, itemId: string, fieldKey: string, current: string | undefined, delta: string): string {
    let perField = turn.deltaBytes.get(itemId);
    if (!perField) {
      perField = new Map();
      turn.deltaBytes.set(itemId, perField);
    }
    const kept = current ?? "";
    const trackedBytes = perField.get(fieldKey) ?? Buffer.byteLength(kept, "utf8");
    const totalBytes = trackedBytes + Buffer.byteLength(delta, "utf8");
    perField.set(fieldKey, totalBytes);
    if (kept.length > TOOL_OUTPUT_READ_MAX_BYTES || trackedBytes > TOOL_OUTPUT_READ_MAX_BYTES) {
      return kept;
    }
    const remaining = TOOL_OUTPUT_READ_MAX_BYTES + 1 - kept.length;
    return delta.length > remaining ? kept + delta.slice(0, remaining) : kept + delta;
  }
  /**
   * Accept a workflow child's approval under full access (v1 adapter.ts:1183-1199) with v1's
   * "accept" choice: an "approved" choice ranked once < session < any other scope
   * (protocol.ts:235-249). If none exists or the decision fails, show it, but only while Muse has
   * not settled it meanwhile (v1 shows it only if still pending).
   */
  private async acceptChildApproval(key: string, token: object, p: Native) {
    const rank = (choice: Native) => (choice.scope === "once" ? 0 : choice.scope === "session" ? 2 : 4);
    const choice = (p.availableChoices ?? []).filter((entry: Native) => entry.decision === "approved")
      .sort((a: Native, b: Native) => rank(a) - rank(b))[0];
    try {
      if (!choice || typeof p.approvalId !== "string") throw new Error("no accept choice");
      await this.command("approval/decide", { approvalId: p.approvalId, requirementId: p.currentRequirementId, choiceId: choice.choiceId });
    } catch {
      // v1 adapter.ts:1196-1199 shows it only while the pending entry is still this one: not when
      // a newer update superseded this accept, Muse resolved it, or its resolution is still
      // queued behind a turn being admitted.
      if (this.closed || this.childAccepts.get(key) !== token) return;
      // A queued resolution or a queued newer revision both supersede this accept.
      const queued = this.active?.queue.some(([method, params]) => (method === "approval/resolved" || method === "approval/updated") && params?.approvalId === p.approvalId);
      if (queued) return;
      // Shown or not, (re)show it with this requirement: v1 re-shows a shown request on each
      // update, so the visible item and an answer use the same requirement.
      this.openRequest(undefined, "approval/requested", p);
    }
  }
  // Approval choices and question conversion follow adapter.ts:1026-1247, 2226-2290.
  private closeRequest(method: string, p: Native) {
    const nativeKey = `${method.startsWith("approval") ? "approval" : "question"}:${method.startsWith("approval") ? p.approvalId : p.userInputId}`;
    const key = this.shownKeys.get(nativeKey) ?? nativeKey;
    this.shownKeys.delete(nativeKey);
    if (this.pending.delete(key)) this.host.emit({ type: "request_closed", key });
  }
  /** Forget a shown key (the request closed without its native resolution). */
  private forgetShown(key: string) {
    for (const [nativeKey, shown] of this.shownKeys) if (shown === key) this.shownKeys.delete(nativeKey);
  }
  private openRequest(turn: Active | undefined, method: string, p: Native) {
    const approval = method.startsWith("approval");
    const id = approval ? p.approvalId : p.userInputId;
    if (typeof id !== "string") return;
    const nativeKey = `${approval ? "approval" : "question"}:${id}`;
    const shown = this.shownKeys.get(nativeKey);
    if (method === "approval/updated" && shown === undefined) return;
    const key = `${approval ? "approval" : "question"}:${globalThis.crypto.randomUUID()}`;
    // A new revision of a request already shown: close the old handle, open the new one.
    if (shown !== undefined && this.pending.delete(shown)) this.host.emit({ type: "request_closed", key: shown });
    this.shownKeys.set(nativeKey, key);
    // Questions and options are shown under IDs GOAT makes; answers are mapped back to Muse's own
    // question IDs and option labels, which go only to Muse in userInput/answer.
    const shownQuestions = approval ? [] : (p.questions ?? []).map((q: Native) => ({ handle: globalThis.crypto.randomUUID(), native: q, options: (q.options ?? []).map((o: Native) => ({ handle: globalThis.crypto.randomUUID(), native: o })) }));
    this.pending.set(key, { ...p, runless: !turn, shownQuestions });
    // The request item ID holds only the handle: the turn ID can be Muse's own (a wake turn).
    const base = { id: `request:${key}`, turnId: turn?.id ?? "session", driver: "muse", nativeId: id, status: "waiting" as const, completedAt: null, now: this.host.now() };
    const subject = p.subject ?? {};
    const formatted = approval ? formatMuseApproval(p, id) : undefined;
    const kind = subject.kind === "shell" ? "command" : subject.kind === "fileAccess" ? subject.access === "read" ? "file-read" : "file-change" : "permission";
    let value;
    let summary: string;
    let requestKind: "approval" | "question";
    if (formatted) {
      if (formatted.isScreen || formatted.nonCacheable) {
        this.pending.set(key, {
          ...p,
          runless: !turn,
          shownQuestions,
          isScreen: Boolean(formatted.isScreen),
          nonCacheable: Boolean(formatted.nonCacheable),
        });
      }
      requestKind = "approval";
      summary = formatted.summary;
      value = item(base, "approval_request", { requestId: key, requestKind: kind, prompt: formatted.prompt, ...(formatted.reason === undefined ? {} : { reason: formatted.reason }) });
    } else {
      requestKind = "question";
      summary = "Muse asks a question";
      value = item(base, "user_input_request", { requestId: key, questions: shownQuestions.map(({ handle, native: q, options }: Native) => ({ id: handle, header: q.header || "Question", question: q.question, options: options.map(({ handle: value, native: o }: Native) => ({ label: o.label, description: o.description || o.label, value })), multiSelect: q.selection?.mode === "multiple", allowCustomAnswer: true, required: true })) });
    }
    const request = { key, itemId: base.id, kind: requestKind, summary, item: turn ? value : { ...value, providerTurnId: null } };
    if (turn) this.host.emit({ type: "request_opened", turnId: turn.id, ...request });
    else this.host.emit({ type: "session_request_opened", ...request });
  }
  async startContinuation(key: string, _inputs: readonly EngineInput[], settings: TurnSettings): Promise<TurnStartResult> {
    const wake = this.wake;
    if (!wake || wake.offer !== key || this.closed || this.active || this.starting || this.uncertain) return { status: "declined", reason: "Muse continuation is no longer available" };
    if (settings.modelSelection.instanceId !== this.params.modelSelection.instanceId || settings.runtimeMode !== this.params.runtimeMode) return { status: "declined", reason: "Muse continuation settings do not match" };
    this.wake = undefined;
    let finish: () => void = () => {};
    const done = new Promise<void>(resolve => { finish = resolve; });
    // The host sees a GOAT turn ID; Muse's own wake turn ID is used only towards Muse.
    const turn: Active = { id: globalThis.crypto.randomUUID(), native: wake.id, interrupted: false, admitted: true, draining: true, queue: wake.events, items: new Map(), deltaBytes: new Map(), completed: new Set(), joined: new Set(), done, finish, retries: new Map() };
    this.active = turn;
    setImmediate(() => { if (this.active !== turn) return; turn.draining = false; for (const [method, params] of turn.queue.splice(0)) this.notify(method, params); });
    return { status: "accepted", turnId: turn.id };
  }
  async startTurn(inputs: readonly EngineInput[], settings: TurnSettings): Promise<TurnStartResult> {
    if (this.closed) return { status: "declined", reason: "Muse host is closed" };
    if (this.uncertain) return { status: "declined", reason: "Muse turn admission requires session recovery" };
    if (this.active || this.starting) return { status: "declined", reason: "Muse already has an active turn" };
    if (settings.modelSelection.instanceId !== this.params.modelSelection.instanceId) return { status: "declined", reason: "Model selection belongs to another Muse instance" };
    if (settings.runtimeMode !== this.params.runtimeMode) return { status: "declined", reason: "Runtime mode changes require a fresh Muse host" };
    this.starting = true;
    // Set right before turn/start goes out: from then on Muse may hold the input, so a failure is
    // unknown (fail() on a timeout clears this.active, which must not read as "never sent").
    let sent = false;
    try {
      const preamble = this.preamble;
      const built = inputs.some((input) => input.attachments.length > 0)
        ? await buildMuseInputParts(inputs, { preamble })
        : buildMuseTextParts(inputs, preamble);
      if (!built.ok) return { status: "declined", reason: built.reason };
      if (this.closed) return { status: "declined", reason: "Muse host is closed" };
      if (settings.modelSelection.model !== this.model) { await this.command("session/setModel", { model: { modelId: settings.modelSelection.model, providerId: "meta" } }); this.model = settings.modelSelection.model; }
      const id = this.native.host.connection.mintCommandId();
      let finish: () => void = () => {};
      const done = new Promise<void>((resolve) => { finish = resolve; });
      const turn: Active = { id, native: id, interrupted: false, admitted: false, draining: true, queue: [], items: new Map(), deltaBytes: new Map(), completed: new Set(), joined: new Set(), done, finish, retries: new Map() };
      this.active = turn;
      const wake = this.wake;
      if (wake) { this.withdrawWake(); turn.joined.add(wake.id); turn.queue.push(...wake.events); }
      const effort = settings.modelSelection.options?.find((option) => option.id === "reasoningEffort")?.value;
      sent = true;
      // Pin workspaceRoots to [cwd] (v1 adapter.ts:2010-2011) so skillDirs never widen Muse's edit scope.
      const result = await this.command("turn/start", { input: built.parts, displayText: textInput(inputs) || "Image attachment", workspaceRoots: [this.params.cwd], ifBusy: "queue", ...(typeof effort === "string" ? { reasoningEffort: effort } : {}) }, id);
      if (result.turnId !== id) { this.fail("Muse admitted an unowned turn"); return { status: "unknown", reason: "Muse admitted an unowned turn" }; }
      if (this.closed || this.active !== turn) return { status: "unknown", reason: "Muse host exited during turn admission" };
      this.preamble = ""; this.preambleSent = true;
      turn.admitted = true;
      setImmediate(() => { if (this.active !== turn) return; turn.draining = false; for (const [method, params] of turn.queue.splice(0)) this.notify(method, params); });
      return { status: "accepted", turnId: id };
    } catch (error) {
      this.active = undefined;
      if (/auth|login|sign.?in|unauthor/i.test(error instanceof Error ? error.message : "")) this.host.emit({ type: "auth_required", turnId: null, url: null, message: "Muse requires sign-in" });
      const kind = (error as { kind?: unknown } | null)?.kind;
      const refused = !sent || ["commandRejected", "invalidParams", "inputTooLarge", "backpressured"].includes(String(kind));
      if (!refused) this.uncertain = true;
      return { status: refused ? "declined" : "unknown", reason: refused ? "Muse could not start the turn" : "Muse turn admission is unknown" };
    } finally { this.starting = false; }
  }
  async steer(turnId: string, inputs: readonly EngineInput[]): Promise<SteerResult> {
    if (!this.active || this.active.id !== turnId) return { status: "declined", reason: "This Muse turn cannot be steered" };
    const built = inputs.some((input) => input.attachments.length > 0)
      ? await buildMuseInputParts(inputs)
      : buildMuseTextParts(inputs);
    if (!built.ok) return { status: "declined", reason: built.reason };
    const turn = this.active;
    if (!turn || turn.id !== turnId) return { status: "declined", reason: "This Muse turn cannot be steered" };
    try {
      // Muse answers with its own turn ID; the host knows the turn by GOAT's ID.
      const native = turn.native;
      const result = await this.command("turn/steer", { expectedTurnId: native, input: built.parts });
      if (this.closed || this.active !== turn) {
        return { status: "unknown", reason: "Muse turn ended before steering settled" };
      }
      if (result.turnId !== native) return { status: "unknown", reason: "Muse steering targeted a different turn" };
      // MSP turn/steer answers once the input is in the running turn, so it is read on acceptance;
      // the goat2 contract wants every accepted steer settled before that turn's turn_finished.
      this.host.emit({ type: "steer_updated", turnId, inputIds: inputs.map((input) => input.inputId), status: { type: "completed" } });
      return { status: "accepted" };
    }
    catch (error) {
      const kind = (error as { kind?: unknown } | null)?.kind;
      const refused = ["commandRejected", "invalidParams", "inputTooLarge", "backpressured"].includes(String(kind));
      return { status: refused ? "declined" : "unknown", reason: refused ? "Muse declined steering" : "Muse steering outcome is unknown" };
    }
  }
  async interrupt(turnId: string): Promise<void> {
    const turn = this.active;
    if (!turn || turn.id !== turnId) return;
    turn.interrupted = true;
    try {
      for (const id of turn.joined) await this.command("turn/interrupt", { turnId: id }).catch(() => {});
      await this.command("turn/interrupt", { turnId: turn.native });
      await deadline(turn.done, 30_000);
    } catch {
      this.fail("Muse did not confirm interruption");
      throw new HelperError("transport", "Muse could not interrupt the turn");
    }
  }
  async answerRequest(key: string, answer: RequestAnswer): Promise<void> {
    const request = this.pending.get(key);
    if (!request) {
      // An old revision's or unknown handle: it never decides the requirement shown now. Close it
      // so the host does not keep an unanswerable request open.
      this.host.log("info", `Muse request ${key} is no longer pending; answer ignored`);
      this.host.emit({ type: "request_closed", key });
      return;
    }
    try {
      if (key.startsWith("approval:")) {
        const effectiveOutcome = (request.isScreen || request.nonCacheable) && (answer.outcome === "acceptForSession" || answer.outcome === "acceptAlways") ? "accept" : answer.outcome;
        const mapping: Record<string, string[]> = { accept: ["approved"], acceptForSession: ["approvedForSession", "approvedPolicyAmendment"], acceptAlways: ["approvedPolicyAmendment"], decline: ["denied", "deniedPolicyAmendment", "abort"], cancel: ["abort"] };
        const choices = (request.availableChoices ?? []).filter((choice: Native) => mapping[effectiveOutcome]?.includes(choice.decision)).filter((choice: Native) => choice.decision !== "approvedPolicyAmendment" || (effectiveOutcome === "acceptForSession" ? choice.scope === "session" : choice.scope === "localPersistent"));
        choices.sort((a: Native, b: Native) => (a.scope === "once" ? 0 : a.scope === "session" ? 2 : 4) - (b.scope === "once" ? 0 : b.scope === "session" ? 2 : 4));
        if (!choices.length) throw new HelperError("bad_request", "Muse did not offer this approval decision");
        await this.command("approval/decide", { approvalId: request.approvalId, requirementId: request.currentRequirementId, choiceId: choices[0].choiceId });
      } else {
        const answers = (request.shownQuestions ?? []).map(({ handle, native: q, options }: Native) => {
          // The shown question ID and option values are GOAT's; Muse's own question ID and
          // option labels are still accepted from clients that answer with them.
          const raw = answer.answers?.[handle] ?? answer.answers?.[q.id] ?? answer.text;
          const byHandle = new Map<string, string>(options.map(({ handle: value, native: o }: Native) => [value, o.label]));
          const values = (typeof raw === "string" ? [raw] : Array.isArray(raw) ? [...new Set(raw)].filter((v): v is string => typeof v === "string") : []).map((v) => byHandle.get(v) ?? v);
          const selected = values.filter((v) => q.options?.some((o: Native) => o.label === v));
          const free = values.filter((v) => !selected.includes(v)).join("\n");
          if ((!selected.length && !free) || free.length > 500 || (q.selection?.mode === "single" && selected.length > 1) || (selected.length > 0 && (selected.length < (q.selection?.minSelections ?? 0) || selected.length > (q.selection?.maxSelections ?? Infinity)))) throw new HelperError("bad_request", "Muse question answer is invalid");
          return { questionId: q.id, ...(selected.length ? q.selection?.mode === "single" ? { selectedLabel: selected[0] } : { selectedLabels: selected } : {}), ...(free ? selected.length ? { note: free } : { freeText: free } : {}) };
        });
        await this.command("userInput/answer", { userInputId: request.userInputId, answers });
      }
    } catch (error) { if (error instanceof HelperError) throw error; throw new HelperError("transport", "Muse could not answer the request"); }
  }
  async shutdown() {
    if (this.closed) return;
    this.closed = true;
    this.withdrawWake();
    const turn = this.active;
    this.active = undefined;
    turn?.finish();
    for (const key of this.pending.keys()) { this.pending.delete(key); this.forgetShown(key); this.host.emit({ type: "request_closed", key }); }
    if (turn?.admitted) this.host.emit({ type: "turn_finished", turnId: turn.id, outcome: { type: "interrupted" } });
    await this.native.close();
  }
}

export function formatMuseApproval(p: Native, id: string): FormattedApproval {
  const subject = p.subject ?? {};
  const callId = typeof p.toolCallId === "string" && p.toolCallId.trim().length > 0 ? p.toolCallId.trim() : id;
  const serverName = typeof subject.serverName === "string" ? subject.serverName.trim() : typeof subject.server === "string" ? subject.server.trim() : "";
  const subjectTool = typeof subject.toolName === "string" ? subject.toolName.trim() : typeof subject.tool === "string" ? subject.tool.trim() : "";
  const serverQualified = serverName.toLowerCase() === "goat" && subjectTool.length > 0 ? `mcp__goat__${subjectTool}` : undefined;
  const candidates = [
    typeof p.toolName === "string" ? p.toolName : undefined,
    typeof subject.toolName === "string" ? subject.toolName : undefined,
    typeof subject.target === "string" ? subject.target : undefined,
    serverQualified,
  ];
  const inputs = [
    subject.input,
    subject.arguments,
    subject.args,
    p.input,
    p.arguments,
    p.args,
    subject,
  ];
  const patterns = typeof subject.target === "string" ? [subject.target] : [];
  const screen = detectGoatScreenCall({ candidates, inputs, patterns });
  if (screen !== undefined) {
    return formatGoatScreenApproval(screen, callId);
  }
  for (const candidate of candidates) {
    const goatTool = extractGoatToolName(candidate);
    if (goatTool === undefined) continue;
    const cleanTool = sanitizeApprovalPart(goatTool);
    const cleanId = sanitizeApprovalPart(callId);
    const target = goatTool.toLowerCase() === "goat_call"
      ? inputs.map((input) => extractGoatCallTarget(input)).find((t) => t !== undefined)
      : undefined;
    const toolLabel = target ? `goat.${cleanTool} (${sanitizeApprovalPart(target)})` : `goat.${cleanTool}`;
    const prompt = typeof p.toolName === "string" && p.toolName.trim().length > 0
      ? p.toolName
      : typeof subject.toolName === "string" && subject.toolName.trim().length > 0
        ? subject.toolName
        : toolLabel;
    return {
      summary: prompt,
      prompt,
      reason: cleanId.length > 0 ? `Tool: ${toolLabel}; call ${cleanId}` : `Tool: ${toolLabel}`,
      isScreen: false,
      nonCacheable: isNonCacheableGoatApproval({ candidates }),
    };
  }
  const prompt = subject.command ?? subject.path ?? subject.host ?? subject.target ?? p.toolName ?? "Muse requests permission";
  return { summary: prompt, prompt, isScreen: false, nonCacheable: isNonCacheableGoatApproval({ candidates }) };
}

export type MuseMcpServerConfig =
  | {
      readonly transport: "streamableHttp";
      readonly mode: "optional";
      readonly url: string;
      readonly headers: Record<string, string>;
    }
  | {
      readonly transport: "stdio";
      readonly mode: "optional";
      readonly command: string;
      readonly args: string[];
      readonly env: Record<string, string>;
    };

export function museMcpServers(
  params: Pick<InitializeParams, "mcp" | "externalMcpServers">,
): Record<string, MuseMcpServerConfig> | undefined {
  const servers: Record<string, MuseMcpServerConfig> = {};
  for (const server of params.externalMcpServers ?? []) {
    if (server.providerName.toLowerCase() === "goat") continue;
    servers[server.providerName] =
      server.transport === "stdio"
        ? {
            transport: "stdio",
            mode: "optional",
            command: server.command,
            args: [...server.args],
            env: { ...server.env },
          }
        : {
            transport: "streamableHttp",
            mode: "optional",
            url: server.url,
            headers: { ...server.headers },
          };
  }
  if (params.mcp !== null) {
    // Built-in "goat" is assigned LAST so it always wins over any external entry.
    servers["goat"] = {
      transport: "streamableHttp",
      mode: "optional",
      url: params.mcp.url,
      headers: { Authorization: `Bearer ${params.mcp.bearerToken}` },
    };
  }
  return Object.keys(servers).length === 0 ? undefined : servers;
}

// Session identity and MCP configuration: adapter.ts:1756-1813.
async function start(params: InitializeParams, host: EngineHost): Promise<EngineSession> {
  let native: Host | undefined;
  try {
    native = await createMuseHost({ ...launchOptions(params), fullAccess: params.runtimeMode === "full-access" });
    const connection = native.host.connection;
    const mcpServers = museMcpServers(params);
    const supportsSessionMcp = native.host.initializeResult.grantedCapabilities.includes("sessionMcp");
    if (params.mcp && !supportsSessionMcp) throw new Error("missing session MCP");
    if (mcpServers && !supportsSessionMcp) {
      host.log("warn", "Muse host does not advertise sessionMcp; skipping optional external MCP servers");
    }
    const id = params.resume ?? connection.mintCommandId();
    const config = mcpServers && supportsSessionMcp ? { mcpServers } : undefined;
    const profile = params.runtimeMode === "full-access" ? ":unrestricted" : ":ask-me";
    const mode = params.runtimeMode === "full-access" ? "allowAll" : "promptUnmatched";
    const result = await deadline(connection.command(params.resume ? "session/resume" : "session/start", { sessionId: id, ...(params.resume ? { excludeItems: true, ...(config ? { config } : {}), permissionProfile: profile } : { workspaceRoot: params.cwd, ...(config ? { config } : {}), modelId: params.modelSelection.model, providerId: "meta", approvalMode: mode, permissionProfile: profile }) }, { maxAttempts: 1 }), 30_000);
    const session = result.session as Native | undefined;
    if (session?.sessionId !== id || (result.history as Native | undefined)?.noneReason === "projectionUnavailable") throw new Error("invalid session");
    if (params.resume) await deadline(connection.command("session/setApprovalMode", { sessionId: id, mode }, { maxAttempts: 1 }), 30_000);
    return new MuseSession(native, params, host, id);
  } catch (error) {
    await native?.close().catch(() => {});
    if (/auth|login|sign.?in|unauthor/i.test(error instanceof Error ? error.message : "")) host.emit({ type: "auth_required", turnId: null, url: null, message: "Muse requires sign-in" });
    throw new HelperError("start_failed", "Muse could not start or resume the session");
  }
}

// status.ts:76-178: version check then read-only model/list, with auth unknown.
async function probe(params: ProbeParams, host: EngineHost): Promise<ProbeResult> {
  const base = { installed: false, version: null as string | null, auth: { status: "unknown" as const }, models: [], checkedAt: host.now() };
  const options = launchOptions(params);
  let version: string | null = null;
  try {
    const result = await promisify(execFile)(options.binary, [...(options.args ?? []), "--version"], { cwd: options.cwd, env: museEnvironment(options.env), timeout: 8000, maxBuffer: 65536, windowsHide: true });
    const parseVersion = (output: string | Buffer | undefined): string | null => {
      const text = typeof output === "string" ? output : output?.toString("utf8") ?? "";
      const found = text.match(/\d+\.\d+\.\d+(?:[-+][\w.-]+)?/)?.[0]?.trim();
      return found && found.length > 0 ? found : null;
    };
    version = parseVersion(result.stdout) ?? parseVersion(result.stderr);
  } catch (error) { const missing = (error as NodeJS.ErrnoException).code === "ENOENT"; return { ...base, installed: !missing, status: "error", message: missing ? "Muse CLI was not found" : "Muse CLI version check failed" }; }
  let native: Host | undefined;
  try {
    native = await createMuseHost({ ...options, readOnly: true, timeoutMs: 8000 });
    const result = await deadline(native.host.connection.request("model/list", {}), 4_000);
    if (result.providerId !== "meta" || !Array.isArray(result.models)) throw new Error("invalid catalog");
    const seen = new Set<string>();
    const labels: Record<string, string> = { none: "None", minimal: "Minimal", low: "Low", medium: "Medium", high: "High", xhigh: "Extra High", max: "Max", ultra: "Ultra" };
    const models = result.models.flatMap((m: Native) => {
      if (m.providerId !== "meta" || typeof m.modelId !== "string" || seen.has(m.modelId)) return [];
      seen.add(m.modelId);
      const label = typeof m.displayLabel === "string" && m.displayLabel.trim() || m.modelId;
      const name = label === m.modelId && label.startsWith("muse-") ? label.replaceAll("-", " ").replace(/\b[a-z]/g, (s: string) => s.toUpperCase()) : label;
      const efforts = (Array.isArray(m.variants) ? m.variants : ["low", "medium", "high", "xhigh", "max"]).filter((s: string) => Object.hasOwn(labels, s));
      const current = efforts.includes(m.defaultReasoningEffort) ? m.defaultReasoningEffort : Array.isArray(m.variants) ? efforts[0] : "high";
      return [{ slug: m.modelId, name, isDefault: m.isDefault === true, isCustom: false, capabilities: { optionDescriptors: current ? [{ type: "select" as const, id: "reasoningEffort", label: "Reasoning", currentValue: current, options: efforts.flatMap((id: string) => { const label = labels[id]; if (label === undefined) return []; return [{ id, label, ...(id === current ? { isDefault: true } : {}), ...(m.reasoningEffortVariants?.find((v: Native) => v.tier === id)?.description ? { description: m.reasoningEffortVariants.find((v: Native) => v.tier === id).description } : {}) }]; }) }] : [] } }];
    });
    return { ...base, installed: true, version, status: models.length ? "ready" : "warning", models, ...(models.length ? {} : { message: "Muse returned no models" }) };
  } catch { return { ...base, installed: true, version, status: "error", message: "Muse SDK could not read the model catalog" }; }
  finally { await native?.close().catch(() => {}); }
}
export const museEngine: EngineModule = { start, probe, generateText: generateMuseText };
