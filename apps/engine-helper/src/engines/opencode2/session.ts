// OpenCode 2 session and event lifecycle adapted from v1 provider-opencode/server/v2/adapter.ts
// at 916b5ccc1b. A helper process owns one GOAT session and one native runtime.
import { randomUUID } from "node:crypto";
import type { FormInfo, ModelInfo, ModelRef, PermissionRequest, V2Event } from "@opencode/client";
import type { EngineHost, EngineSession } from "../../engine.ts";
import { errorItem, item } from "../../items.ts";
import { failureCategory, safeFailure } from "../../failures.ts";
import { HelperError, type EngineInput, type InitializeParams, type Instructions, type RequestAnswer, type TurnOutcome, type TurnSettings } from "../../protocol.ts";
import { externalOpenCodeMcpConfig, goatRemoteMcpConfig, isReservedOpenCodeMcpName } from "../opencode/goatMcpConfig.ts";
import { safeHost } from "../opencode/redact.ts";
import { externalServerUrl } from "../opencode/runtime.ts";
import { buildOpenCode2Prompt } from "./attachments.ts";
import { OpenCode2Projection } from "./events.ts";
import { formQuestions, formReply } from "./forms.ts";
import { modelRef, sameModel } from "./modelRef.ts";
import { cuaMcpServerName, formatOpenCode2Approval, goatMcpServerName, permissionKind, permissionReply, sessionRules, type Rule } from "./permissions.ts";
import { projectToolCompletion } from "./project.ts";
import { startOpenCode2Runtime, type OpenCode2Runtime } from "./runtime.ts";
export { formatOpenCode2Approval } from "./permissions.ts";

// reported: steer_updated completed already went out when the stream showed the delivery.
type Steer = { inputIds: string[]; accepted: boolean; ready: boolean; sent: boolean; invalidated: ReturnType<typeof Promise.withResolvers<void>>; outcome?: "completed" | "cancelled"; reported?: boolean };
type Tool = { name: string; messageId: string; input: Record<string, unknown>; childId?: string; background?: boolean; ambiguous?: boolean; startedAt: string; texts?: Map<string, string>; earlyReport?: string };
type Detached = { childId: string; turnId: string; id: string; tool: Tool; texts: Map<string, string>; ambiguous?: boolean };
type Turn = { id: string; promptId: string; admitted: boolean; draining: boolean; queue: V2Event[]; queueBytes: number; takenWakeKeys?: string[]; takingWake?: boolean; wakeStarted?: boolean; priorWakeEvents?: Set<string>; priorWakeTerminals?: Set<string>; steers: Map<string, Steer>; settled: Set<string>; running: boolean; awaitingStart: boolean; held?: TurnOutcome; interrupted: boolean; stopping: boolean; admissionCancelled: ReturnType<typeof Promise.withResolvers<void>>; finished: ReturnType<typeof Promise.withResolvers<void>>; settlement?: AbortController; projection: OpenCode2Projection; tools: Map<string, Tool>; completedTools: Set<string> };
type Pending = ({ type: "permission"; value: PermissionRequest } | { type: "form"; value: FormInfo }) & { answering?: boolean };
export type OpenCode2Delay = (milliseconds: number, signal: AbortSignal) => Promise<void>;
const delay: OpenCode2Delay = (milliseconds, signal) => new Promise((resolve, reject) => {
  const timer = setTimeout(() => { signal.removeEventListener("abort", abort); resolve(); }, milliseconds);
  const abort = () => { clearTimeout(timer); signal.removeEventListener("abort", abort); reject(new Error("cancelled")); };
  signal.addEventListener("abort", abort, { once: true }); if (signal.aborted) abort();
});
async function bounded<T>(milliseconds: number, parent: AbortSignal | undefined, run: (signal: AbortSignal) => Promise<T>): Promise<T> {
  const controller = new AbortController();
  const cancel = () => controller.abort();
  parent?.addEventListener("abort", cancel, { once: true }); if (parent?.aborted) cancel();
  const timer = setTimeout(cancel, milliseconds); timer.unref();
  const aborted = new Promise<never>((_, reject) => {
    const fail = () => reject(new Error("OpenCode 2 operation cancelled or timed out"));
    controller.signal.addEventListener("abort", fail, { once: true }); if (controller.signal.aborted) fail();
  });
  try { if (controller.signal.aborted) return await aborted; return await Promise.race([run(controller.signal), aborted]); }
  finally { clearTimeout(timer); parent?.removeEventListener("abort", cancel); controller.abort(); }
}
const clearRejections = new Set(["InvalidRequestError", "ConflictError", "UnauthorizedError", "CommandNotFoundError", "SkillNotFoundError"]);
function rejected(error: unknown): boolean {
  if (typeof error !== "object" || error === null) return false;
  const value = error as { _tag?: unknown; name?: unknown };
  return (typeof value._tag === "string" && clearRejections.has(value._tag)) || (typeof value.name === "string" && clearRejections.has(value.name));
}
function olderThan226(version: string): boolean {
  const match = /^(\d+)\.(\d+)\.(\d+)(?:-([^+]+))?/.exec(version);
  if (!match) return false;
  const [major, minor, patch] = [Number(match[1]), Number(match[2]), Number(match[3])];
  return major! < 2 || (major === 2 && (minor! < 2 || (minor === 2 && (patch! < 6 || (patch === 6 && !!match[4])))));
}
function eventSession(event: V2Event): string | undefined {
  if (event.type === "form.created") return event.data?.form?.sessionID;
  const data: unknown = event.data;
  return typeof data === "object" && data !== null && "sessionID" in data && typeof data.sessionID === "string" ? data.sessionID : undefined;
}

export class OpenCode2Session implements EngineSession {
  readonly engineRef: string;
  private readonly runtime: OpenCode2Runtime;
  private readonly host: EngineHost;
  private readonly params: InitializeParams;
  /** GOAT's instructions: written to the server's "goat" instructions entry before every turn; session.withdraw_memory replaces them. */
  private instructions: Instructions | null | undefined;
  /** The last write of the "goat" instructions entry (settled either way): writes go out one at a time, in call order. */
  private entryWrite: Promise<void> = Promise.resolve();
  private readonly timer: OpenCode2Delay;
  private readonly shutdownSignal = new AbortController();
  private readonly requests = new Map<string, Pending>();
  private readonly sessionRequests = new Set<string>();
  private readonly externalPrompts = new Map<string, string>();
  private readonly children = new Set<string>();
  private readonly runningChildren = new Set<string>();
  private readonly detached = new Map<string, Detached>();
  private readonly waitingReports = new Map<string, { status: "completed" | "interrupted"; result: string | null }>();
  private readonly stranded = new Set<string>();
  private readonly catalog = new Map<string, ModelInfo>();
  private active: Turn | undefined;
  private wakes: { key: string; events: V2Event[]; bytes: number; running: boolean }[] = [];
  private pendingWakeOffers: Array<{ key: string }> = [];
  private wakeOffersScheduled = false;
  private recoveredRequestEvents: Array<{ event: V2Event; generation: number }> | undefined;
  private requestRecoveryDone: ReturnType<typeof Promise.withResolvers<void>> | undefined;
  private requestRecoveryBytes = 0;
  private streamGeneration = 0;
  private settings: TurnSettings;
  private nativeModel: ModelRef | undefined;
  private readonly grants = new Map<string, Rule[]>();
  private closed = false;
  private starting = false;
  private uncertain = false;
  private first: boolean;
  private mcpAdded = false;
  private mcpOwned = false;
  private mcpFresh = false;
  private readonly externalMcpOwned = new Set<string>();
  private recovering = false;
  private discardingWake = false;
  private fatalReason: string | undefined;
  private awaitingCancelledForm = false;
  private readonly cancelledRequestIds = new Set<string>();
  private cancelledFormTimer: AbortController | undefined;
  private closing: Promise<void> | undefined;
  /** Resume cancels GOAT steers left in the durable inbox, so unread steers are taken back. */
  readonly unreadSteersCancelledOnExit = true;
  private constructor(runtime: OpenCode2Runtime, params: InitializeParams, host: EngineHost, id: string, model: ModelRef | undefined, catalog: ModelInfo[], wait: OpenCode2Delay) {
    this.runtime = runtime; this.params = params; this.instructions = params.instructions; this.host = safeHost(host, params, runtime.redactionSecrets ?? []); this.engineRef = id; this.nativeModel = model; this.timer = wait;
    this.settings = { modelSelection: params.modelSelection, runtimeMode: params.runtimeMode, ...(params.interactionMode !== undefined ? { interactionMode: params.interactionMode } : {}) }; this.first = params.resume === null;
    for (const entry of catalog) this.catalog.set(`${entry.providerID}/${entry.id}`, entry);
  }
  static async create(params: InitializeParams, host: EngineHost, wait: OpenCode2Delay = delay): Promise<OpenCode2Session> {
    const runtime = await startOpenCode2Runtime({
      cwd: params.cwd,
      launch: params.launch,
      ...(params.skills?.skillDirs?.length ? { skillDirs: params.skills.skillDirs } : {}),
      ...(params.serverUrl !== undefined ? { serverUrl: params.serverUrl } : {}),
      ...(params.serverPassword !== undefined ? { serverPassword: params.serverPassword } : {}),
    });
    return this.fromRuntime(runtime, params, host, wait);
  }
  static async fromRuntime(runtime: OpenCode2Runtime, params: InitializeParams, host: EngineHost, wait: OpenCode2Delay = delay): Promise<OpenCode2Session> {
    try {
      const client = runtime.client;
      let catalog: ModelInfo[] = [];
      try { catalog = (await bounded(10_000, undefined, (signal) => client.model.list({ location: { directory: params.cwd } }, { signal }))).data; } catch { /* v1 keeps the selected variant when the catalog is unavailable. */ }
      const selected = modelRef(params.modelSelection, OpenCode2Session.variants(catalog, params.modelSelection.model));
      if (!selected) throw new HelperError("bad_request", "OpenCode model must use provider/model format");
      const names = params.mcp ? { goat: goatMcpServerName(params.threadId), cua: null } : null;
      const permissions = sessionRules({ runtimeMode: params.runtimeMode, interactionMode: params.interactionMode }, [], [], names, false);
      const native = await bounded(15_000, undefined, (signal) => params.resume ? client.session.get({ sessionID: params.resume }, { signal }) : client.session.create({ location: { directory: params.cwd }, model: selected, permissions }, { signal }));
      if (!native?.id) throw new Error("session missing");
      let cancelledRequest: "form" | "permission" | undefined;
      const cancelledRequestIds: string[] = [];
      if (params.resume) {
        const active = await bounded(5_000, undefined, (signal) => client.session.active({ signal }));
        if (native.id in active) throw new HelperError("start_failed", "OpenCode session has unowned active work");
        const pending = await bounded(5_000, undefined, (signal) => client.permission.request.list({ location: { directory: params.cwd } }, { signal }));
        for (const request of pending.data.filter((entry) => entry.sessionID === native.id)) { await bounded(5_000, undefined, (signal) => client.permission.reply({ sessionID: native.id, requestID: request.id, decision: "reject" }, { signal })); cancelledRequest = "permission"; cancelledRequestIds.push(request.id); }
        for (const form of await bounded(5_000, undefined, (signal) => client.session.form.list({ sessionID: native.id }, { signal }))) { await bounded(5_000, undefined, (signal) => client.session.form.cancel({ sessionID: native.id, formID: form.id }, { signal })); cancelledRequest = "form"; cancelledRequestIds.push(form.id); }
        // OpenCode's inbox is durable: an accepted steer left unread by a broken session was reported
        // cancelled (the host requeues it), so take it back before any prompt or it runs twice.
        for (const entry of await bounded(5_000, undefined, (signal) => client.session.inbox.list({ sessionID: native.id }, { signal }))) {
          if (entry.id.startsWith("msg_t3_steer_")) await bounded(5_000, undefined, (signal) => client.session.inbox.cancel({ sessionID: native.id, inboxID: entry.id }, { signal }));
        }
        await bounded(5_000, undefined, (signal) => client.session.update({ sessionID: native.id, permissions }, { signal }));
        if (native.location?.directory && native.location.directory !== params.cwd) await bounded(5_000, undefined, (signal) => client.session.move({ sessionID: native.id, directory: params.cwd }, { signal }));
      }
      const result = new OpenCode2Session(runtime, params, host, native.id, native.model ?? selected, catalog, wait);
      if (cancelledRequest) result.waitForCancelledForm(cancelledRequest, cancelledRequestIds);
      void runtime.failure.then((error) => { if (error && !result.closed) result.broken("OpenCode 2 server exited"); });
      void result.consume();
      return result;
    } catch (error) {
      try { await bounded(10_000, undefined, () => runtime.close()); }
      catch { throw new HelperError("start_failed", "OpenCode 2 initialization cleanup failed"); }
      if (error instanceof HelperError) throw error;
      throw new HelperError("start_failed", "OpenCode 2 session initialization failed");
    }
  }
  private static variants(catalog: ModelInfo[], slug: string): Set<string> | undefined {
    const entry = catalog.find((model) => `${model.providerID}/${model.id}` === slug.trim());
    return entry ? new Set(entry.variants.map((variant) => variant.id)) : undefined;
  }
  private selection(settings: TurnSettings): ModelRef | undefined { return modelRef(settings.modelSelection, OpenCode2Session.variants([...this.catalog.values()], settings.modelSelection.model)); }
  private async consume() {
    let stream = this.runtime.events;
    let recoveryBuffer: V2Event[] | undefined;
    while (!this.closed) {
      let pumpEnded = false, bufferedBytes = 0;
      const pump = (async () => {
        try {
          for await (const event of stream) {
            if (this.closed) return;
            this.reportDelivery(event);
            if (recoveryBuffer) {
              const bytes = Buffer.byteLength(JSON.stringify(event));
              if (recoveryBuffer.length >= 4096 || bufferedBytes + bytes > 4 * 1024 * 1024) throw new Error("recovery buffer exceeded");
              bufferedBytes += bytes; recoveryBuffer.push(event);
            } else await this.route(event);
          }
        } finally { pumpEnded = true; }
      })();
      void pump.catch(() => {});
      if (recoveryBuffer) {
        try {
          // v1 adapter.ts:2509-2544 reconciles requests from the reconnected stream's snapshot.
          this.streamGeneration++;
          await Promise.race([
            bounded(15_000, this.shutdownSignal.signal, (signal) => this.reconcile(signal, true)),
            pump.then(() => { throw new Error("reconnected stream ended during recovery"); }),
          ]);
          for (let passes = 0; !this.closed; passes++) {
            if (passes >= 128) throw new Error("recovery activity did not settle");
            while (recoveryBuffer.length && !this.closed) await this.route(recoveryBuffer.shift()!);
            if (!this.active?.held || !this.runningChildren.size) break;
            const active = await bounded(5_000, this.shutdownSignal.signal, (signal) => this.runtime.client.session.active({ signal }));
            if (recoveryBuffer.length) continue;
            for (const id of this.runningChildren) if (!(id in active)) this.runningChildren.delete(id);
            break;
          }
          if (pumpEnded) throw new Error("reconnected stream ended during recovery");
          recoveryBuffer = undefined; this.recovering = false;
          const turn = this.active;
          if (turn?.held) { if (turn.steers.size || turn.awaitingStart) this.scheduleSettlement(turn); else this.settleIfReady(turn); }
        } catch { if (!this.closed) this.broken("OpenCode 2 could not reconcile the event stream"); return; }
      }
      try { await pump; } catch { /* A lost stream is recovered below before the session is failed. */ }
      if (this.closed) return;
      this.recovering = true;
      let replacement: AsyncIterable<V2Event> | undefined;
      for (let attempt = 0; attempt < 5 && !this.closed; attempt++) {
        try { replacement = await this.runtime.reconnect({ signal: this.shutdownSignal.signal, timeoutMs: 10_000 }); break; }
        catch { if (attempt < 4 && !this.closed) { try { await this.timer(2_000, this.shutdownSignal.signal); } catch { return; } } }
      }
      if (this.closed) return;
      if (!replacement) { this.broken("OpenCode 2 event stream could not reconnect"); return; }
      this.mcpAdded = false; this.externalMcpOwned.clear(); recoveryBuffer = []; stream = replacement;
    }
  }
  // adapter.ts:2290-2550: subscribe first, then backfill from the owned prompt and reconcile requests.
  private async reconcile(signal: AbortSignal, deferTerminal = false) {
    const client = this.runtime.client; const turn = this.active;
    const active = await client.session.active({ signal });
    const hadBackground = this.wakes.length > 0 || this.detached.size > 0;
    if (hadBackground) {
      if (this.engineRef in active && this.wakes.some((wake) => wake.running)) {
        this.discardingWake = true;
        this.host.log("warn", `OpenCode 2 session ${this.engineRef}: discarding output from a background execution after reconnect`);
      }
      for (const wake of this.wakes.splice(0)) this.host.emit({ type: "continuation_withdrawn", key: wake.key });
      for (const [id, child] of this.detached) if (!(child.childId in active)) this.finishDetached(id, "interrupted", "GOAT lost its connection to OpenCode while this subagent ran, so its result is not shown.");
    }
    if (!turn) {
      if (!hadBackground && this.engineRef in active) throw new Error("unowned work");
      if (hadBackground) {
        await this.discoverActiveChildren(active, signal);
        const owned = [this.engineRef, ...this.children].filter((id) => id in active);
        const known = new Set(this.requests.keys());
        const [permissions, formLists] = await Promise.all([
          client.permission.request.list({ location: { directory: this.params.cwd } }, { signal }),
          Promise.all(owned.map((sessionID) => client.session.form.list({ sessionID }, { signal }))),
        ]);
        const ownedSet = new Set(owned), forms = formLists.flat();
        const present = new Set([...permissions.data.filter((request) => ownedSet.has(request.sessionID)).map((request) => request.id), ...forms.map((form) => form.id)]);
        for (const key of known) if (this.sessionRequests.has(key) && !present.has(key) && this.requests.delete(key)) { this.sessionRequests.delete(key); this.host.emit({ type: "request_closed", key }); }
        for (const request of permissions.data) if (ownedSet.has(request.sessionID) && !known.has(request.id)) await this.openPermission(undefined, request);
        for (const form of forms) if (ownedSet.has(form.sessionID) && !known.has(form.id)) await this.openForm(undefined, form);
      }
      return;
    }
    const history: Awaited<ReturnType<typeof client.message.list>>["data"] = [];
    // V1 skips history backfill when an autonomous continuation has no native boundary.
    let cursor: string | undefined; let found = !turn.promptId;
    if (found) this.host.log("warn", `OpenCode 2 session ${this.engineRef}: continuation has no history boundary; reconnect backfill was skipped`);
    for (let pages = 0; pages < 100 && !found; pages++) {
      const page = await client.message.list({ sessionID: this.engineRef, limit: 50, ...(cursor ? { cursor } : { order: "desc" as const }) }, { signal });
      for (const message of page.data) { history.push(message); if (message.id === turn.promptId) { found = true; break; } }
      if (found || !page.data.length || !page.cursor.next) break;
      cursor = page.cursor.next;
    }
    if (!found || this.active !== turn) { if (this.active !== turn) return; throw new Error("owned prompt missing"); }
    for (const message of history) if (message.type === "user") {
      const steer = turn.steers.get(message.id); if (steer && !steer.outcome) { steer.outcome = "completed"; this.emitSteer(turn, message.id); }
    }
    const idle = history.find((message) => message.type === "idle");
    let compactionOrdinal = 0;
    for (const message of history.toReversed()) {
      if (message.type === "compaction") { turn.projection.recoverCompaction(message.id, compactionOrdinal++, message.status, "summary" in message ? message.summary : undefined); continue; }
      if (message.type !== "assistant" || this.active !== turn) continue;
      const ordinals = { text: 0, reasoning: 0 };
      for (const [index, part] of message.content.entries()) {
        if (part.type === "text" || part.type === "reasoning") {
          const open = message.time.streamed === undefined && index === message.content.length - 1;
          turn.projection.recoverText(message.id, part.type, ordinals[part.type]++, part.text, !open); continue;
        }
        if (part.type !== "tool" || turn.completedTools.has(part.id)) continue;
        const existing = turn.tools.get(part.id);
        const tool = existing ?? { name: part.name, messageId: message.id, input: {}, startedAt: this.host.now() };
        if ("input" in part.state && typeof part.state.input === "object" && part.state.input !== null) tool.input = part.state.input;
        if (part.name === "subagent" && "metadata" in part.state && part.state.metadata && typeof part.state.metadata.sessionID === "string") { tool.childId = part.state.metadata.sessionID; this.children.add(tool.childId); }
        if (part.state.status !== "completed" && part.state.status !== "error") {
          turn.tools.set(part.id, tool);
          if (!existing && part.name === "subagent") this.host.emit({ type: "subagent_update", turnId: turn.id, subagentId: part.id, status: "running", title: typeof tool.input.description === "string" ? tool.input.description : null, progress: null });
          continue;
        }
        const common = { id: `recovery:${part.id}`, created: 0, durable: { aggregateID: this.engineRef, seq: 0, version: 2 }, data: { sessionID: this.engineRef, assistantMessageID: message.id, id: part.id, executed: part.executed ?? true, metadata: part.state.metadata } };
        const recovered = (part.state.status === "completed" ? { ...common, type: "session.tool.success", data: { ...common.data, content: part.state.content.map((entry) => entry.type === "file" && entry.name === null ? { ...entry, name: undefined } : entry) } } : { ...common, type: "session.tool.failed", data: { ...common.data, error: part.state.error } }) as unknown as Extract<V2Event, { type: "session.tool.success" | "session.tool.failed" }>;
        turn.tools.set(part.id, tool); await this.route(recovered, true);
      }
    }
    await this.discoverActiveChildren(active, signal);
    this.runningChildren.clear(); for (const id of this.children) if (id in active) this.runningChildren.add(id);
    const owned = [this.engineRef, ...this.children].filter((id) => id in active);
    const [requests, formLists, inbox] = await Promise.all([
      client.permission.request.list({ location: { directory: this.params.cwd } }, { signal }),
      Promise.all(owned.map((sessionID) => client.session.form.list({ sessionID }, { signal }))),
      client.session.inbox.list({ sessionID: this.engineRef }, { signal }),
    ]);
    if (this.active !== turn) return;
    const forms = formLists.flat(); const ownedSet = new Set(owned);
    const known = new Set([...requests.data.filter((request) => ownedSet.has(request.sessionID)).map((request) => request.id), ...forms.filter((form) => ownedSet.has(form.sessionID)).map((form) => form.id)]);
    for (const [key, request] of this.requests) if (!known.has(key)) { this.requests.delete(key); this.host.emit({ type: "request_closed", key }); }
    for (const request of requests.data) if (this.active === turn && ownedSet.has(request.sessionID) && !this.requests.has(request.id)) await this.openPermission(turn, request);
    for (const form of forms) if (this.active === turn && ownedSet.has(form.sessionID) && !this.requests.has(form.id)) await this.openForm(turn, form);
    const queued = new Set(inbox.map((entry) => entry.id));
    for (const [id, steer] of turn.steers) if (!steer.outcome && !queued.has(id)) throw new Error("steer state unavailable");
    if (this.engineRef in active) { delete turn.held; turn.running = true; return; }
    const outcome: TurnOutcome = idle?.outcome === "succeeded" ? (turn.interrupted ? { type: "interrupted" } : { type: "done" }) : idle?.outcome === "failed" ? { type: "failed", reason: "OpenCode 2 turn failed while reconnecting" } : { type: "interrupted" };
    if (deferTerminal || turn.steers.size || turn.awaitingStart) turn.held = outcome; else this.finish(turn, outcome);
  }
  private async discoverActiveChildren(active: Record<string, unknown>, signal: AbortSignal) {
    const ids = Object.keys(active); if (ids.length > 2048) throw new Error("too many active sessions");
    const parentCache = new Map<string, string | undefined>();
    for (const id of ids) {
      if (id === this.engineRef || this.children.has(id)) continue;
      const chain: string[] = []; let current: string | undefined = id;
      while (current && current !== this.engineRef && !this.children.has(current)) {
        if (chain.includes(current) || chain.length >= 64) throw new Error("invalid session ancestry");
        chain.push(current);
        if (!parentCache.has(current)) {
          const native = await this.runtime.client.session.get({ sessionID: current }, { signal });
          if (!native || native.id !== current) throw new Error("session ancestry unavailable");
          parentCache.set(current, native.parentID);
        }
        current = parentCache.get(current);
      }
      if (current === this.engineRef || (current && this.children.has(current))) for (const child of chain) this.children.add(child);
    }
  }
  private broken(reason: string) {
    if (this.closed) return; this.closed = true; this.shutdownSignal.abort();
    if (this.active?.takenWakeKeys) { for (const key of this.active.takenWakeKeys) this.host.emit({ type: "continuation_withdrawn", key }); delete this.active.takenWakeKeys; }
    for (const wake of this.wakes.splice(0)) this.host.emit({ type: "continuation_withdrawn", key: wake.key });
    for (const id of this.detached.keys()) this.finishDetached(id, "failed");
    const turn = this.active;
    this.fatalReason = reason;
    if (turn?.admitted) { turn.stopping = false; this.finish(turn, { type: "failed", reason }); }
    else { turn?.admissionCancelled.resolve(); this.active = undefined; this.fatalReason = undefined; this.host.fail(reason); }
    void this.closeRuntime().catch(() => this.host.log("warn", "OpenCode 2 runtime cleanup failed"));
  }
  private closeRuntime() { return this.closing ??= bounded(10_000, undefined, () => this.runtime.close()).catch(() => { throw new HelperError("transport", "OpenCode 2 runtime cleanup failed"); }); }
  private offerWake(wake: { key: string }, deferred = false) {
    if (!deferred && !this.wakeOffersScheduled) { this.host.emit({ type: "continuation_requested", key: wake.key, text: "OpenCode background work" }); return; }
    this.pendingWakeOffers.push(wake);
    if (this.wakeOffersScheduled) return;
    this.wakeOffersScheduled = true;
    setImmediate(() => {
      this.wakeOffersScheduled = false;
      for (const pending of this.pendingWakeOffers.splice(0)) if (!this.closed && this.wakes.some((wake) => wake.key === pending.key)) this.host.emit({ type: "continuation_requested", key: pending.key, text: "OpenCode background work" });
    });
  }
  private recoverRequests(events: V2Event[]) {
    const bytes = events.reduce((sum, event) => sum + Buffer.byteLength(JSON.stringify(event)), 0);
    if ((this.recoveredRequestEvents?.length ?? 0) + events.length > 4096 || this.requestRecoveryBytes + bytes > 4 * 1024 * 1024) { this.broken("OpenCode 2 request recovery buffer exceeded its limit"); return; }
    this.requestRecoveryBytes += bytes;
    const entries = events.map((event) => ({ event, generation: this.streamGeneration }));
    if (this.recoveredRequestEvents) { this.recoveredRequestEvents.push(...entries); return; }
    const queue = this.recoveredRequestEvents = entries; const done = this.requestRecoveryDone = Promise.withResolvers<void>();
    setImmediate(() => { void (async () => {
      try {
        while (queue.length && !this.closed) {
          const entry = queue.shift()!, event = entry.event;
          this.requestRecoveryBytes -= Buffer.byteLength(JSON.stringify(event));
          if (entry.generation !== this.streamGeneration) { this.host.log("debug", `OpenCode 2 session ${this.engineRef}: dropping stale request recovery event after reconnect`); continue; }
          if (event.type === "permission.asked") await this.openPermission(undefined, event.data);
          else if (event.type === "form.created") await this.openForm(undefined, event.data.form);
          else if (event.type === "permission.replied" || event.type === "form.replied" || event.type === "form.cancelled") { const key = event.type === "permission.replied" ? event.data.requestID : event.data.id; this.sessionRequests.delete(key); if (this.requests.delete(key)) this.host.emit({ type: "request_closed", key }); }
        }
      } catch { this.broken("OpenCode 2 could not restore a background request"); }
      finally { if (this.recoveredRequestEvents === queue) { this.recoveredRequestEvents = undefined; this.requestRecoveryBytes = 0; } if (this.requestRecoveryDone === done) this.requestRecoveryDone = undefined; done.resolve(); }
    })(); });
  }
  private waitForCancelledForm(kind: "form" | "permission" = "form", ids: ReadonlyArray<string> = []) {
    this.awaitingCancelledForm = true;
    for (const id of ids) this.cancelledRequestIds.add(id);
    this.cancelledFormTimer?.abort();
    const controller = new AbortController(); this.cancelledFormTimer = controller;
    const stop = () => controller.abort(); this.shutdownSignal.signal.addEventListener("abort", stop, { once: true });
    void this.timer(5_000, controller.signal).then(() => { if (this.awaitingCancelledForm && !this.closed) this.broken(`OpenCode 2 cancelled ${kind} did not settle`); })
      .catch(() => { if (!controller.signal.aborted && !this.closed) this.broken("OpenCode 2 cancelled form recovery failed"); })
      .finally(() => { this.shutdownSignal.signal.removeEventListener("abort", stop); if (this.cancelledFormTimer === controller) this.cancelledFormTimer = undefined; });
  }
  private emitSteer(turn: Turn, id: string) {
    const steer = turn.steers.get(id);
    if (!steer?.accepted || !steer.ready || !steer.outcome) return;
    turn.steers.delete(id); turn.settled.add(id);
    if (!steer.reported) this.host.emit({ type: "steer_updated", turnId: turn.id, inputIds: steer.inputIds, status: steer.outcome === "completed" ? { type: "completed" } : { type: "cancelled", reason: "OpenCode turn ended before steering was read" } });
  }
  /**
   * A delivered steer is in OpenCode's session history. Report it read the moment the stream shows
   * the delivery, before the event waits behind recovery, admission draining or earlier routing,
   * so a helper that dies in between does not leave it to the driver's unread-steer ledger (which
   * reports it cancelled and the host requeues it). The routed event later only settles state.
   * Residual: a delivery that arrives before the steer's accepted reply is written (or in the tick
   * before it is ready) is still reported only after that reply.
   */
  private reportDelivery(event: V2Event) {
    if (event.type !== "session.inbox.delivered" || eventSession(event) !== this.engineRef) return;
    const turn = this.active; const steer = turn?.steers.get(event.data.inboxID);
    if (!turn || !steer?.accepted || !steer.ready || steer.outcome || steer.reported) return;
    steer.reported = true;
    this.host.emit({ type: "steer_updated", turnId: turn.id, inputIds: steer.inputIds, status: { type: "completed" } });
  }
  private finish(turn: Turn, outcome: TurnOutcome) {
    if (this.active !== turn) return;
    if (!turn.admitted) { turn.held = outcome; return; }
    if (this.recovering && !this.closed) { if (turn.held?.type !== "failed" || outcome.type === "failed") turn.held = outcome; return; }
    if (turn.stopping) { if (turn.held?.type !== "failed" || outcome.type === "failed") turn.held = outcome; return; }
    const backgroundChildren = new Set([...turn.tools.values()].filter((tool) => tool.background).map((tool) => tool.childId));
    if (!this.closed && [...this.runningChildren].some((id) => ![...this.detached.values()].some((child) => child.childId === id && child.turnId !== turn.id) && (outcome.type !== "done" || !backgroundChildren.has(id)))) { this.broken("OpenCode 2 background subagent work cannot continue outside a GOAT turn"); return; }
    if (outcome.type !== "done") {
      for (const [id, steer] of turn.steers) if (!steer.accepted) { turn.steers.delete(id); if (steer.sent && !steer.outcome) this.stranded.add(id); steer.invalidated.resolve(); }
    }
    if ([...turn.steers.values()].some((steer) => !steer.ready)) { turn.held = outcome; return; }
    // An accepted steer still unread sits in OpenCode's inbox; it is reported cancelled (the host
    // requeues it), so it is taken back before the next prompt (v1 v2/adapter.ts:1201,3679-3680).
    for (const [id, steer] of turn.steers) { if (!steer.outcome) { steer.outcome = "cancelled"; this.stranded.add(id); } this.emitSteer(turn, id); }
    if (outcome.type === "failed") for (const [id, child] of this.detached) if (child.turnId === turn.id) this.finishDetached(id, "failed");
    for (const key of this.requests.keys()) if (!this.sessionRequests.has(key)) { this.requests.delete(key); this.host.emit({ type: "request_closed", key }); }
    const model = this.catalog.get(this.settings.modelSelection.model); const limit = model?.limit?.input ?? model?.limit?.context;
    if (outcome.type === "done") for (const [id, tool] of turn.tools) if (tool.background && tool.childId) this.detached.set(id, { childId: tool.childId, turnId: turn.id, id, tool, texts: tool.texts ?? new Map() });
    turn.projection.finish(limit, outcome.type); this.active = undefined;
    this.host.emit({ type: "turn_finished", turnId: turn.id, outcome });
    turn.finished.resolve(); turn.settlement?.abort();
    if (this.fatalReason) { const reason = this.fatalReason; this.fatalReason = undefined; this.host.fail(reason); }
  }
  private settleIfReady(turn: Turn) {
    if (this.active !== turn || this.recovering || !turn.held || turn.awaitingStart || turn.steers.size > 0) return;
    const outcome = turn.held; delete turn.held; turn.settlement?.abort(); delete turn.settlement; this.finish(turn, outcome);
  }
  private scheduleSettlement(turn: Turn) {
    if (turn.settlement || this.closed || this.recovering) return;
    const controller = new AbortController(); turn.settlement = controller;
    const abort = () => controller.abort(); this.shutdownSignal.signal.addEventListener("abort", abort, { once: true });
    void this.timer(5_000, controller.signal).then(async () => {
      if (this.active !== turn || !turn.held || controller.signal.aborted) return;
      try { await bounded(15_000, this.shutdownSignal.signal, (signal) => this.reconcile(signal)); } catch { /* the visible failure below preserves unresolved inputs */ }
      if (this.active === turn && turn.held && !controller.signal.aborted) this.broken("OpenCode 2 could not settle queued steering");
    }).catch(() => { if (!controller.signal.aborted && !this.closed) this.broken("OpenCode 2 steering recovery timer failed"); }).finally(() => { this.shutdownSignal.signal.removeEventListener("abort", abort); if (turn.settlement === controller) delete turn.settlement; });
  }
  private finishDetached(id: string, status: "idle" | "completed" | "failed" | "interrupted", result?: string | null) {
    const child = this.detached.get(id); if (!child) return;
    this.detached.delete(id); this.waitingReports.delete(id);
    this.host.emit({ type: "subagent_update", turnId: child.turnId, subagentId: child.id, status, title: typeof child.tool.input.description === "string" ? child.tool.input.description : null, progress: null });
    const base = { id: child.id, nativeId: child.id, turnId: child.turnId, driver: "opencode", now: this.host.now(), status } as const;
    this.host.emit({ type: "item_completed", turnId: child.turnId, item: item(base, "subagent", { subagentId: child.id, origin: "provider_native", driver: "opencode", providerInstanceId: this.params.modelSelection.instanceId, childThreadId: null, prompt: typeof child.tool.input.prompt === "string" ? child.tool.input.prompt : "", result: result === undefined ? [...child.texts.values()].join("\n") || null : result }), locator: { turnId: child.turnId, itemId: child.id } });
  }
  private waitForReport(child: Detached, status: "completed" | "interrupted") {
    const result = [...child.texts.values()].join("\n") || null;
    if (!child.ambiguous && child.tool.earlyReport !== undefined) { this.finishDetached(child.id, status, result ?? child.tool.earlyReport); return; }
    this.waitingReports.set(child.id, { status, result });
    if (this.waitingReports.size > 128) {
      const oldest = this.waitingReports.entries().next().value;
      if (oldest) { const evicted = this.detached.get(oldest[0]); this.finishDetached(oldest[0], evicted?.ambiguous ? "idle" : oldest[1].status, evicted?.ambiguous ? "Tracking lost. Outcome unknown." : oldest[1].result); }
    }
  }
  private onSubagentReport(event: Extract<V2Event, { type: "session.inbox.enqueued" }>) {
    if (event.data.item.type !== "synthetic") return;
    const { text, metadata } = event.data.item.payload;
    if (metadata?.source !== "subagent" || typeof metadata.childID !== "string") return;
    const candidates = [...this.detached.values()].filter((child) => child.childId === metadata.childID && this.waitingReports.has(child.id));
    const matched = candidates.filter((child) => !child.ambiguous && (typeof metadata.assistantMessageID === "string" ? [...child.texts.keys()].some((key) => key.startsWith(`${metadata.assistantMessageID}:`)) : this.waitingReports.get(child.id)?.result === text));
    if (matched.length === 1) { const child = matched[0]!; const waiting = this.waitingReports.get(child.id)!; this.finishDetached(child.id, waiting.status, waiting.result ?? text); }
    else if (!matched.length && candidates.length === 1 && !candidates[0]!.ambiguous && this.waitingReports.get(candidates[0]!.id)?.result === null && ["completed", "failed", "cancelled"].includes(String(metadata.state))) {
      const child = candidates[0]!; const waiting = this.waitingReports.get(child.id)!; this.finishDetached(child.id, waiting.status, text);
    } else if (!candidates.length) {
      const running = [...this.detached.values()].filter((child) => child.childId === metadata.childID && !this.waitingReports.has(child.id)).map((child) => child.tool);
      for (const tool of this.active?.tools.values() ?? []) if (tool.childId === metadata.childID && tool.background) running.push(tool);
      if (running.length === 1) running[0]!.earlyReport = text;
    }
  }
  private async route(event: V2Event, replay = false): Promise<void> {
    const sessionID = eventSession(event);
    if (event.type === "session.deleted" && sessionID === this.engineRef) { this.broken("OpenCode 2 native session was deleted"); return; }
    if (this.active && !sessionID && (event.type === "session.execution.started" || event.type === "session.execution.succeeded" || event.type === "session.execution.interrupted" || event.type === "session.execution.failed")) { this.broken("OpenCode 2 execution event could not be routed"); return; }
    if (event.type === "session.created" && event.data.parentID && (event.data.parentID === this.engineRef || this.children.has(event.data.parentID))) this.children.add(event.data.sessionID);
    if (!this.active && sessionID === this.engineRef && (event.type === "session.tool.progress" || event.type === "session.tool.success") && typeof event.data.metadata?.sessionID === "string") {
      const wake = this.wakes.at(-1);
      if (wake?.events.some((prior) => prior.type === "session.tool.input.started" && prior.data.id === event.data.id && prior.data.name === "subagent")) this.children.add(event.data.metadata.sessionID);
    }
    const owned = sessionID === this.engineRef || (sessionID !== undefined && this.children.has(sessionID));
    if (!owned) return;
    if (this.recoveredRequestEvents && (event.type === "permission.asked" || event.type === "permission.replied" || event.type === "form.created" || event.type === "form.replied" || event.type === "form.cancelled")) {
      const bytes = Buffer.byteLength(JSON.stringify(event));
      if (this.recoveredRequestEvents.length >= 4096 || this.requestRecoveryBytes + bytes > 4 * 1024 * 1024) { this.broken("OpenCode 2 request recovery buffer exceeded its limit"); return; }
      this.requestRecoveryBytes += bytes;
      this.recoveredRequestEvents.push({ event, generation: this.streamGeneration }); return;
    }
    if (this.discardingWake && sessionID === this.engineRef) {
      if (event.type === "session.execution.succeeded" || event.type === "session.execution.failed" || event.type === "session.execution.interrupted") { this.discardingWake = false; return; }
      if (event.type !== "permission.asked" && event.type !== "permission.replied" && event.type !== "form.created" && event.type !== "form.replied" && event.type !== "form.cancelled") return;
    }
    if (sessionID && sessionID !== this.engineRef) {
      if (event.type === "session.execution.started") this.runningChildren.add(sessionID);
      else if (event.type === "session.execution.succeeded" || event.type === "session.execution.failed" || event.type === "session.execution.interrupted") this.runningChildren.delete(sessionID);
      const children = [...this.detached.values()].filter((child) => child.childId === sessionID);
      const activeChildren = this.active ? [...this.active.tools.entries()].filter(([, tool]) => tool.name === "subagent" && tool.childId === sessionID) : [];
      if (children.length + activeChildren.length > 1) { for (const child of children) child.ambiguous = true; for (const [, tool] of activeChildren) tool.ambiguous = true; }
      if (children.length && (event.type === "session.text.delta" || event.type === "session.text.ended" || event.type === "session.execution.succeeded" || event.type === "session.execution.failed" || event.type === "session.execution.interrupted")) {
        for (const child of children) {
        if (!child.ambiguous && (event.type === "session.text.delta" || event.type === "session.text.ended")) {
          const key = `${event.data.assistantMessageID}:${event.data.ordinal}`;
          const value = event.type === "session.text.delta" ? (child.texts.get(key) ?? "") + event.data.delta : event.data.text;
          if (value.length > 1024 * 1024 || child.texts.size > 4096) { this.broken("OpenCode 2 detached child output exceeded its limit"); return; }
          child.texts.set(key, value);
        }
        if (event.type === "session.execution.succeeded" || event.type === "session.execution.failed" || event.type === "session.execution.interrupted") {
          const status = event.type === "session.execution.succeeded" ? "completed" : event.type === "session.execution.failed" ? "failed" : "interrupted";
          if (status === "failed" && !child.ambiguous) this.finishDetached(child.id, status);
          else this.waitForReport(child, status === "failed" ? "interrupted" : status);
        }
        }
        if (this.active && (event.type === "session.execution.succeeded" || event.type === "session.execution.failed" || event.type === "session.execution.interrupted")) {
          for (const [id, tool] of activeChildren) if (tool.background) {
            const child: Detached = { childId: sessionID, turnId: this.active.id, id, tool, texts: tool.texts ?? new Map(), ambiguous: true };
            this.detached.set(id, child); this.waitForReport(child, event.type === "session.execution.succeeded" ? "completed" : "interrupted");
            this.active.tools.delete(id); this.active.completedTools.add(id);
          }
        }
        return;
      }
    }
    if (sessionID === this.engineRef && event.type === "session.inbox.enqueued") this.onSubagentReport(event);
    if (sessionID === this.engineRef && this.awaitingCancelledForm) {
      if (event.type === "form.cancelled") this.cancelledRequestIds.delete(event.data.id);
      else if (event.type === "permission.replied" && event.data.reply === "reject") this.cancelledRequestIds.delete(event.data.requestID);
      if (event.type === "session.execution.succeeded" || event.type === "session.execution.interrupted" || event.type === "session.execution.failed") {
        if (!this.cancelledRequestIds.size) { this.awaitingCancelledForm = false; this.cancelledFormTimer?.abort(); }
        return;
      }
    }
    const turn = this.active;
    if (!turn) {
      if (sessionID === this.engineRef && event.type === "session.inbox.enqueued" && event.data.item.type === "user" && !event.data.inboxID.startsWith("msg_t3_turn_") && !event.data.inboxID.startsWith("msg_t3_steer_")) {
        if (this.externalPrompts.size >= 4096 && !this.externalPrompts.has(event.data.inboxID)) { this.broken("OpenCode 2 external prompt limit exceeded"); return; }
        this.externalPrompts.set(event.data.inboxID, event.data.item.payload.text);
      }
      if (event.type === "permission.asked") return this.openPermission(undefined, event.data);
      if (event.type === "form.created") return this.openForm(undefined, event.data.form);
      if (event.type === "permission.replied" || event.type === "form.replied" || event.type === "form.cancelled") {
        const key = event.type === "permission.replied" ? event.data.requestID : event.data.id;
        this.sessionRequests.delete(key); if (this.requests.delete(key)) this.host.emit({ type: "request_closed", key }); return;
      }
      let wake = this.wakes.at(-1);
      if (event.type === "session.inbox.cancelled" || (event.type === "session.inbox.delivered" && !wake?.running)) this.externalPrompts.delete(event.data.inboxID);
      if (sessionID === this.engineRef && event.type === "session.execution.started" && !wake?.running) {
        wake = { key: randomUUID(), events: [], bytes: 0, running: true }; this.wakes.push(wake);
        this.offerWake(wake);
      }
      if (wake?.running) {
        const bytes = Buffer.byteLength(JSON.stringify(event));
        if (wake.events.length >= 4096 || wake.bytes + bytes > 4 * 1024 * 1024) { this.broken("OpenCode 2 continuation event buffer exceeded its limit"); return; }
        wake.events.push(event); wake.bytes += bytes;
        if (sessionID === this.engineRef && (event.type === "session.execution.succeeded" || event.type === "session.execution.interrupted" || event.type === "session.execution.failed")) wake.running = false;
      }
      return;
    }
    if ((!turn.admitted || turn.draining) && !replay) {
      const bytes = Buffer.byteLength(JSON.stringify(event));
      if (turn.queue.length >= 4096 || turn.queueBytes + bytes > 4 * 1024 * 1024) { this.broken("OpenCode 2 admission event buffer exceeded its limit"); return; }
      turn.queueBytes += bytes; turn.queue.push(event); return;
    }
    if (event.type === "permission.asked") return this.openPermission(turn, event.data);
    if (event.type === "form.created") return this.openForm(turn, event.data.form);
    if (event.type === "permission.replied" || event.type === "form.replied" || event.type === "form.cancelled") {
      const key = event.type === "permission.replied" ? event.data.requestID : event.data.id;
      this.sessionRequests.delete(key); if (this.requests.delete(key)) this.host.emit({ type: "request_closed", key }); return;
    }
    if (sessionID !== this.engineRef) {
      if (event.type === "session.text.delta" || event.type === "session.text.ended") {
        const matches = [...turn.tools.values()].filter((tool) => tool.name === "subagent" && tool.childId === sessionID);
        if (matches.length === 1) {
          const tool = matches[0];
          if (tool) {
            const texts = tool.texts ??= new Map(); const key = `${event.data.assistantMessageID}:${event.data.ordinal}`;
            const value = event.type === "session.text.delta" ? (texts.get(key) ?? "") + event.data.delta : event.data.text;
            if (value.length > 1024 * 1024 || texts.size >= 4096 && !texts.has(key)) { this.broken("OpenCode 2 child output exceeded its limit"); return; }
            texts.set(key, value);
          }
        }
      }
      if (event.type === "session.execution.succeeded" || event.type === "session.execution.failed" || event.type === "session.execution.interrupted") {
        const entries = [...turn.tools.entries()].filter(([, tool]) => tool.name === "subagent" && tool.childId === sessionID);
        for (const [id, tool] of entries) {
          const status = event.type === "session.execution.succeeded" ? "completed" : event.type === "session.execution.failed" ? "failed" : "interrupted";
          if (tool.background) {
            const child: Detached = { childId: sessionID!, turnId: turn.id, id, tool, texts: tool.texts ?? new Map(), ...(tool.ambiguous ? { ambiguous: true } : {}) }; this.detached.set(id, child);
            if (status === "failed" && !child.ambiguous) this.finishDetached(id, status); else this.waitForReport(child, status === "failed" ? "interrupted" : status);
            turn.tools.delete(id); turn.completedTools.add(id);
          } else if (!tool.ambiguous) this.host.emit({ type: "subagent_update", turnId: turn.id, subagentId: id, status, title: typeof tool.input.description === "string" ? tool.input.description : null, progress: null });
        }
      }
      return;
    }
    if (event.type === "session.inbox.enqueued" && event.data.item.type === "user" && event.data.inboxID !== turn.promptId && !turn.steers.has(event.data.inboxID) && !turn.settled.has(event.data.inboxID)) {
      this.broken("OpenCode 2 started unowned work outside a GOAT turn"); return;
    }
    if (event.type === "session.inbox.delivered" || event.type === "session.inbox.cancelled") {
      if (event.type === "session.inbox.delivered" && event.data.inboxID === turn.promptId) turn.takingWake = false;
      const external = this.externalPrompts.get(event.data.inboxID);
      if (external !== undefined) {
        this.externalPrompts.delete(event.data.inboxID);
        if (event.type === "session.inbox.delivered") {
          const id = event.data.inboxID;
          const base = { id, nativeId: id, turnId: turn.id, driver: "opencode", now: this.host.now() };
          this.host.emit({ type: "item_completed", turnId: turn.id, item: item(base, "user_message", { createdBy: "user", creationSource: "provider", messageId: id, inputIntent: "turn_start", text: external, attachments: [] }), locator: { turnId: turn.id, itemId: id } });
        }
      }
      const steer = turn.steers.get(event.data.inboxID); if (!steer || steer.outcome) return;
      steer.outcome = event.type === "session.inbox.delivered" ? "completed" : "cancelled";
      if (steer.outcome === "completed" && turn.held && !turn.running) turn.awaitingStart = true;
      this.emitSteer(turn, event.data.inboxID);
      if (event.type === "session.inbox.cancelled") this.settleIfReady(turn);
      return;
    }
    if (event.type === "session.execution.started") {
      if (turn.takingWake && !turn.priorWakeEvents?.has(event.id)) { if (turn.wakeStarted) turn.takingWake = false; else turn.wakeStarted = true; }
      if (this.recovering && turn.held?.type === "failed") { this.broken("OpenCode 2 execution failed during stream recovery"); return; }
      turn.running = true; turn.awaitingStart = false; delete turn.held; turn.settlement?.abort(); delete turn.settlement; return;
    }
    if (event.type === "session.execution.succeeded" || event.type === "session.execution.interrupted" || event.type === "session.execution.failed") {
      if (turn.priorWakeTerminals?.delete(event.id)) {
        if (event.type === "session.execution.failed") { const id = `${turn.id}:prior-wake:${event.id}`; const base = { id, nativeId: event.id, turnId: turn.id, driver: "opencode", now: this.host.now() }; this.host.emit({ type: "item_completed", turnId: turn.id, item: errorItem(base, "OpenCode background execution failed", "provider_error"), locator: { turnId: turn.id, itemId: id } }); }
        return;
      }
      if (turn.takingWake) {
        turn.takingWake = false; turn.running = false;
        if (event.type === "session.execution.failed") { const id = `${turn.id}:prior-wake:${event.id}`; const base = { id, nativeId: event.id, turnId: turn.id, driver: "opencode", now: this.host.now() }; this.host.emit({ type: "item_completed", turnId: turn.id, item: errorItem(base, "OpenCode background execution failed", "provider_error"), locator: { turnId: turn.id, itemId: id } }); }
        return;
      }
      turn.running = false;
      let outcome: TurnOutcome = event.type === "session.execution.failed" ? { type: "failed", reason: "OpenCode 2 turn failed" } : event.type === "session.execution.interrupted" || turn.interrupted ? { type: "interrupted" } : { type: "done" };
      if (event.type === "session.execution.failed") {
        // OpenCode's error text is classified only, never shown (failures.ts; v1 v2/adapter.ts:1814-1824).
        const error = event.data.error;
        const category = failureCategory({ status: error?.status, type: error?.type, text: [error?.message, error?.response?.body].filter((part) => typeof part === "string").join("\n") });
        if (category !== undefined) {
          const failure = safeFailure("OpenCode", category);
          if (failure.auth) this.host.emit({ type: "auth_required", turnId: turn.id, url: null, message: failure.message });
          const id = `${turn.id}:failure:${event.id}`; const base = { id, nativeId: event.id, turnId: turn.id, driver: "opencode", now: this.host.now() };
          this.host.emit({ type: "item_completed", turnId: turn.id, item: errorItem(base, failure.message, failure.kind), locator: { turnId: turn.id, itemId: id } });
          outcome = { type: "failed", reason: failure.message };
        }
      }
      if (outcome.type === "failed") { this.finish(turn, outcome); return; }
      if (turn.steers.size || turn.awaitingStart) { turn.held = outcome; this.scheduleSettlement(turn); return; }
      this.finish(turn, outcome); return;
    }
    if (event.type === "session.tool.input.started") {
      if (turn.completedTools.has(event.data.id)) return;
      if (event.data.name !== "question") {
        turn.tools.set(event.data.id, { name: event.data.name, messageId: event.data.assistantMessageID, input: {}, startedAt: this.host.now() });
        if (event.data.name === "subagent") this.host.emit({ type: "subagent_update", turnId: turn.id, subagentId: event.data.id, status: "running", title: null, progress: null });
      }
      return;
    }
    if (event.type === "session.tool.called") { if (turn.completedTools.has(event.data.id)) return; const tool = turn.tools.get(event.data.id); if (tool) tool.input = event.data.input; return; }
    if (event.type === "session.tool.progress") { if (turn.completedTools.has(event.data.id)) return; const tool = turn.tools.get(event.data.id); if (tool && typeof event.data.metadata.sessionID === "string") { tool.childId = event.data.metadata.sessionID; this.children.add(tool.childId); } return; }
    if (event.type === "session.tool.success" || event.type === "session.tool.failed") {
      if (turn.completedTools.has(event.data.id)) return;
      const tool = turn.tools.get(event.data.id); if (!tool) { this.broken("OpenCode 2 tool event has no matching start"); return; }
      const child = typeof event.data.metadata?.sessionID === "string" ? event.data.metadata.sessionID : tool.childId;
      if (child) { this.children.add(child); tool.childId = child; }
      if (tool.name === "subagent" && event.type === "session.tool.success" && event.data.metadata?.status === "running") tool.background = true;
      const projected = projectToolCompletion(event, { turnId: turn.id, sessionId: this.engineRef, assistantMessageId: tool.messageId, toolId: event.data.id, name: tool.name, input: tool.input, now: this.host.now(), startedAt: tool.startedAt, todoPlanId: `${this.engineRef}:todo`, ...(tool.name === "subagent" ? { subagent: { id: event.data.id, instanceId: this.params.modelSelection.instanceId, childThreadId: null } } : {}) });
      if (!projected) { this.broken("OpenCode 2 tool result could not be projected"); return; }
      for (const value of projected) this.host.emit(value);
      if (tool.background) return;
      if (tool.name === "subagent") this.host.emit({ type: "subagent_update", turnId: turn.id, subagentId: event.data.id, status: event.type === "session.tool.success" ? "completed" : event.data.error.type === "aborted" ? "interrupted" : "failed", title: typeof tool.input.description === "string" ? tool.input.description : null, progress: null });
      turn.completedTools.add(event.data.id); turn.tools.delete(event.data.id); return;
    }
    try { turn.projection.handle(event); }
    catch { this.broken("OpenCode 2 event content conflicted with recovered history"); }
  }
  private async openPermission(turn: Turn | undefined, request: PermissionRequest) {
    if (this.requests.has(request.id)) return;
    this.requests.set(request.id, { type: "permission", value: request });
    const tool = request.source ? turn?.tools.get(request.source.id) : undefined;
    const kind = permissionKind(request.action, tool?.name);
    const goatServer = this.params.mcp ? goatMcpServerName(this.params.threadId) : undefined;
    const formatted = formatOpenCode2Approval(request, tool, goatServer);
    const body = { requestId: request.id, requestKind: kind, prompt: formatted.prompt, ...(formatted.reason === undefined ? {} : { reason: formatted.reason }) };
    if (!turn) {
      this.sessionRequests.add(request.id);
      const base = { id: request.id, nativeId: request.id, turnId: "", driver: "opencode", now: this.host.now(), status: "waiting" as const, completedAt: null };
      this.host.emit({ type: "session_request_opened", key: request.id, itemId: request.id, kind: "approval", summary: formatted.summary, item: { ...item(base, "approval_request", body), providerTurnId: null } }); return;
    }
    const base = { id: request.id, nativeId: request.id, turnId: turn.id, driver: "opencode", now: this.host.now(), status: "waiting" as const, completedAt: null };
    this.host.emit({ type: "request_opened", turnId: turn.id, key: request.id, itemId: request.id, kind: "approval", summary: formatted.summary, item: item(base, "approval_request", body) });
  }
  private async openForm(turn: Turn | undefined, form: FormInfo) {
    if (this.requests.has(form.id)) return;
    const mapped = formQuestions(form);
    if ("unsupported" in mapped) {
      try { await bounded(10_000, this.shutdownSignal.signal, (signal) => this.runtime.client.session.form.cancel({ sessionID: form.sessionID, formID: form.id }, { signal })); }
      catch { this.broken("OpenCode 2 unsupported form could not be cancelled"); return; }
      if (form.sessionID === this.engineRef) this.waitForCancelledForm("form", [form.id]);
      if (turn) this.finish(turn, { type: "failed", reason: `OpenCode asked for ${mapped.unsupported}, which cannot be shown` }); else this.broken(`OpenCode asked for ${mapped.unsupported}, which cannot be shown`); return;
    }
    this.requests.set(form.id, { type: "form", value: form });
    if (!turn) {
      this.sessionRequests.add(form.id);
      const base = { id: form.id, nativeId: form.id, turnId: `${this.engineRef}:session`, driver: "opencode", now: this.host.now(), status: "waiting" as const, completedAt: null };
      this.host.emit({ type: "session_request_opened", key: form.id, itemId: form.id, kind: "question", summary: "OpenCode question", item: { ...item(base, "user_input_request", { requestId: form.id, questions: mapped.questions }), providerTurnId: null } }); return;
    }
    const base = { id: form.id, nativeId: form.id, turnId: turn.id, driver: "opencode", now: this.host.now(), status: "waiting" as const, completedAt: null };
    this.host.emit({ type: "request_opened", turnId: turn.id, key: form.id, itemId: form.id, kind: "question", summary: "OpenCode question", item: item(base, "user_input_request", { requestId: form.id, questions: mapped.questions }) });
  }
  private async ensureMcp() {
    if (this.mcpAdded) return;
    const goatName = goatMcpServerName(this.params.threadId);
    const goatNameLower = goatName.toLowerCase();
    const cuaNameLower = cuaMcpServerName(this.params.threadId).toLowerCase();
    const isReservedExternalMcpName = (name: string) => {
      if (isReservedOpenCodeMcpName(name)) return true;
      const lower = name.toLowerCase();
      return lower === goatNameLower || lower === cuaNameLower;
    };
    const isExternalServer = Boolean(externalServerUrl(this.params));
    let addedAny = false;
    if (isExternalServer) {
      if ((this.params.externalMcpServers ?? []).some((ext) => !isReservedExternalMcpName(ext.providerName))) {
        this.host.log("warn", "Skipping external MCP servers on external OpenCode 2 server");
      }
    } else {
      for (const ext of this.params.externalMcpServers ?? []) {
        if (isReservedExternalMcpName(ext.providerName)) {
          this.host.log("warn", `Skipping reserved or invalid OpenCode 2 external MCP server ${JSON.stringify(ext.providerName)}`);
          continue;
        }
        if (this.externalMcpOwned.has(ext.providerName)) continue;
        try {
          await bounded(10_000, this.shutdownSignal.signal, (signal) =>
            this.runtime.client.mcp.add(
              {
                server: ext.providerName,
                location: { directory: this.params.cwd },
                config: externalOpenCodeMcpConfig(ext),
              },
              { signal },
            ),
          );
          this.externalMcpOwned.add(ext.providerName);
          addedAny = true;
        } catch (error) {
          if (this.closed || this.shutdownSignal.signal.aborted) return;
          const detail = error instanceof Error ? error.message : String(error);
          this.host.log("warn", `OpenCode 2 could not add external MCP server "${ext.providerName}": ${detail}`);
        }
      }
    }
    if (this.params.mcp) {
      // Built-in GOAT MCP server is added LAST so it always wins and remains fatal on failure.
      await bounded(10_000, this.shutdownSignal.signal, (signal) =>
        this.runtime.client.mcp.add(
          {
            server: goatName,
            location: { directory: this.params.cwd },
            config: goatRemoteMcpConfig(this.params.mcp!.url, `Bearer ${this.params.mcp!.bearerToken}`),
          },
          { signal },
        ),
      );
      this.mcpOwned = true;
      addedAny = true;
    }
    this.mcpAdded = true;
    if (addedAny) this.mcpFresh = true;
  }
  async setConfig(settings: TurnSettings) {
    if (this.closed) throw new HelperError("transport", "OpenCode 2 session is closed");
    if (settings.modelSelection.instanceId !== this.params.modelSelection.instanceId) throw new HelperError("bad_request", "OpenCode model belongs to a different instance");
    const model = this.selection(settings); if (!model) throw new HelperError("bad_request", "OpenCode model must use provider/model format");
    const names = this.params.mcp ? { goat: goatMcpServerName(this.params.threadId), cua: null } : null;
    const grants = settings.runtimeMode === "full-access" ? [] : this.grants.get(this.engineRef) ?? [];
    const permissions = sessionRules({ runtimeMode: settings.runtimeMode, interactionMode: settings.interactionMode }, [], grants, names, false);
    try {
      if (settings.runtimeMode !== this.settings.runtimeMode || (settings.interactionMode ?? "default") !== (this.settings.interactionMode ?? "default")) await bounded(10_000, this.shutdownSignal.signal, (signal) => this.runtime.client.session.update({ sessionID: this.engineRef, permissions }, { signal }));
      if (this.closed) throw new HelperError("transport", "OpenCode 2 session is closed");
      if (!sameModel(model, this.nativeModel)) { await bounded(10_000, this.shutdownSignal.signal, (signal) => this.runtime.client.session.switchModel({ sessionID: this.engineRef, model }, { signal })); this.nativeModel = model; }
    } catch (error) { if (error instanceof HelperError) throw error; throw new HelperError("transport", "OpenCode 2 configuration update failed"); }
    this.settings = settings;
  }
  async startContinuation(key: string, inputs: ReadonlyArray<EngineInput>, settings: TurnSettings) {
    if (this.closed || this.active || this.starting || this.uncertain || this.recovering) return { status: "declined" as const, reason: "OpenCode 2 session is not ready for a continuation" };
    this.starting = true;
    try {
    while (this.requestRecoveryDone && !this.closed) await this.requestRecoveryDone.promise;
    if (this.closed || this.active || this.uncertain || this.recovering) return { status: "declined" as const, reason: "OpenCode 2 session is not ready for a continuation" };
    const index = this.wakes.findIndex((wake) => wake.key === key);
    if (index < 0) return { status: "declined" as const, reason: "continuation no longer available" };
    if (inputs.some((input) => input.attachments.length || input.text !== "OpenCode background work")) return { status: "declined" as const, reason: "OpenCode 2 continuation received an unexpected input" };
    const selected = this.selection(settings);
    if (!selected || !sameModel(selected, this.nativeModel) || settings.runtimeMode !== this.settings.runtimeMode || (settings.interactionMode ?? "default") !== (this.settings.interactionMode ?? "default")) return { status: "declined" as const, reason: "OpenCode 2 continuation settings differ from the running execution" };
    const prior = this.wakes.splice(0, index);
    const wake = this.wakes.shift()!;
    const id = `${this.engineRef}:attempt:${randomUUID()}`;
    const queue = [...prior.flatMap((entry) => entry.events), ...wake.events];
    const priorWakeTerminals = new Set(prior.flatMap((entry) => entry.events.filter((event) => eventSession(event) === this.engineRef && (event.type === "session.execution.succeeded" || event.type === "session.execution.interrupted" || event.type === "session.execution.failed")).map((event) => event.id)));
    const turn: Turn = { id, promptId: "", admitted: true, draining: true, queue, queueBytes: prior.reduce((sum, entry) => sum + entry.bytes, wake.bytes), priorWakeTerminals, steers: new Map(), settled: new Set(), running: false, awaitingStart: false, interrupted: false, stopping: false, admissionCancelled: Promise.withResolvers<void>(), finished: Promise.withResolvers<void>(), projection: new OpenCode2Projection(this.host, id), tools: new Map(), completedTools: new Set() };
    this.active = turn;
    setImmediate(() => { void (async () => { for (const dropped of prior) this.host.emit({ type: "continuation_withdrawn", key: dropped.key }); while (this.active === turn && turn.queue.length) { const event = turn.queue.shift()!; turn.queueBytes -= Buffer.byteLength(JSON.stringify(event)); await this.route(event, true); } if (this.active === turn) turn.draining = false; })().catch(() => this.broken("OpenCode 2 continuation event processing failed")); });
    return { status: "accepted" as const, turnId: id };
    } finally { this.starting = false; }
  }
  /** Writes the server's "goat" instructions entry after any earlier write of it has settled, so the last call's value lands last. */
  private writeGoatEntry(value: string, signal: AbortSignal): Promise<void> {
    const write = this.entryWrite.then(() => {
      if (signal.aborted) throw new Error("OpenCode 2 instructions write cancelled");
      const aborted = new Promise<never>((_, reject) => signal.addEventListener("abort", () => reject(new Error("OpenCode 2 instructions write cancelled")), { once: true }));
      return Promise.race([this.runtime.client.session.instructions.entry.put({ sessionID: this.engineRef, key: "goat", value }, { signal }), aborted]);
    }).then(() => undefined);
    this.entryWrite = write.catch(() => undefined);
    return write;
  }
  /**
   * P0-01.8 (GOAT 1 #3973): the server keeps GOAT's instructions in the session's "goat" entry and
   * its own background work reads them, so memory going off rewrites that entry at once (bounded,
   * 10 s) with the instructions built without memory, or "" when there are none. Later turns write
   * the replacement too. GOAT 1 clears its memory entry only inside a turn
   * (packages/provider-opencode/src/server/v2/adapter.ts:3287-3306).
   */
  async withdrawMemory(instructions: Instructions | null) {
    this.instructions = instructions;
    if (this.closed) throw new HelperError("transport", "OpenCode 2 session is closed");
    const controller = new AbortController(); const stop = () => controller.abort();
    this.shutdownSignal.signal.addEventListener("abort", stop, { once: true });
    try {
      await Promise.race([
        this.writeGoatEntry(instructions?.appendSystemPrompt ?? "", controller.signal).catch(() => { throw new HelperError("transport", "OpenCode 2 could not replace GOAT's instructions"); }),
        this.timer(10_000, controller.signal).then(() => { throw new HelperError("transport", "OpenCode 2 did not replace GOAT's instructions within 10 s"); }),
      ]);
    } finally { this.shutdownSignal.signal.removeEventListener("abort", stop); controller.abort(); }
  }
  async startTurn(inputs: ReadonlyArray<EngineInput>, settings: TurnSettings) {
    if (this.closed || this.active || this.starting || this.uncertain || this.recovering || this.discardingWake || this.awaitingCancelledForm) return { status: "declined" as const, reason: "OpenCode 2 session is not ready for a new turn" };
    this.starting = true;
    try {
      while (this.requestRecoveryDone && !this.closed) await this.requestRecoveryDone.promise;
      if (this.closed || this.active || this.uncertain || this.recovering || this.discardingWake) return { status: "declined" as const, reason: "OpenCode 2 session is not ready for a new turn" };
      let active: Awaited<ReturnType<typeof this.runtime.client.session.active>>;
      try { active = await bounded(5_000, this.shutdownSignal.signal, (signal) => this.runtime.client.session.active({ signal })); } catch { return { status: "declined" as const, reason: "OpenCode 2 active work could not be checked" }; }
      if (this.closed) return { status: "declined" as const, reason: "OpenCode 2 session is closed" };
      if (this.engineRef in active && !this.wakes.at(-1)?.running) return { status: "refused_unowned" as const, reason: "OpenCode 2 session has unowned active work" };
      try {
        for (const inboxID of this.stranded) { try { await bounded(5_000, this.shutdownSignal.signal, (signal) => this.runtime.client.session.inbox.cancel({ sessionID: this.engineRef, inboxID }, { signal })); } catch { throw new HelperError("start_failed", "OpenCode 2 could not cancel an uncertain earlier steer"); } this.stranded.delete(inboxID); }
        await this.setConfig(settings);
        if (this.closed) return { status: "declined" as const, reason: "OpenCode 2 session is closed" };
        try { await this.ensureMcp(); } catch { throw new HelperError("start_failed", "OpenCode 2 could not connect the GOAT MCP server"); }
        if (this.closed) return { status: "declined" as const, reason: "OpenCode 2 session is closed" };
        const goat = this.instructions?.appendSystemPrompt;
        if (goat) await bounded(10_000, this.shutdownSignal.signal, (signal) => this.writeGoatEntry(goat, signal));
        if (this.mcpFresh && olderThan226(this.runtime.version)) await this.timer(250, this.shutdownSignal.signal);
        this.mcpFresh = false;
        const prompt = await buildOpenCode2Prompt(inputs, this.first ? this.instructions?.firstMessagePreamble : null);
        if (!prompt.text && !prompt.files.length) return { status: "declined" as const, reason: "OpenCode 2 requires text or an attachment" };
        if (this.closed) return { status: "declined" as const, reason: "OpenCode 2 session is closed" };
        const id = `${this.engineRef}:attempt:${randomUUID()}`;
        const promptId = `msg_t3_turn_${this.engineRef}:${randomUUID()}`;
        const turn: Turn = { id, promptId, admitted: false, draining: true, queue: [], queueBytes: 0, steers: new Map(), settled: new Set(), running: false, awaitingStart: false, interrupted: false, stopping: false, admissionCancelled: Promise.withResolvers<void>(), finished: Promise.withResolvers<void>(), projection: new OpenCode2Projection(this.host, id), tools: new Map(), completedTools: new Set() };
        const takenWakes = this.wakes.at(-1)?.running ? this.wakes.splice(0) : [];
        const runningWake = takenWakes.at(-1);
        const priorWakes = takenWakes.slice(0, -1);
        if (runningWake) {
          turn.queue = takenWakes.flatMap((wake) => wake.events); turn.queueBytes = takenWakes.reduce((sum, wake) => sum + wake.bytes, 0);
          turn.takenWakeKeys = takenWakes.map((wake) => wake.key); turn.takingWake = true;
          turn.priorWakeEvents = new Set(priorWakes.flatMap((wake) => wake.events.map((event) => event.id)));
          turn.priorWakeTerminals = new Set(priorWakes.flatMap((wake) => wake.events.filter((event) => eventSession(event) === this.engineRef && (event.type === "session.execution.succeeded" || event.type === "session.execution.interrupted" || event.type === "session.execution.failed")).map((event) => event.id)));
        }
        const takenEventCount = turn.queue.length;
        this.active = turn;
        const submission = new AbortController();
        const compact = inputs.every((input) => input.attachments.length === 0) && inputs.map((input) => input.text).filter(Boolean).join("\n").trim() === "/compact";
        try { const sent = await Promise.race([bounded(30_000, AbortSignal.any([this.shutdownSignal.signal, submission.signal]), (signal) => compact
          ? this.runtime.client.session.compact({ sessionID: this.engineRef, id: promptId }, { signal }).then(() => undefined)
          : this.runtime.client.session.prompt({ sessionID: this.engineRef, id: promptId, text: prompt.text, ...(prompt.files.length ? { files: prompt.files } : {}) }, { signal }).then(() => undefined)).then(() => true), turn.admissionCancelled.promise.then(() => false)]); if (!sent) return { status: "unknown" as const, reason: "OpenCode 2 session ended during admission" }; }
        catch (error) {
          if (this.active === turn) this.active = undefined;
          if (runningWake && !this.closed) {
            let current = runningWake; const added: typeof takenWakes = []; const recoveredRequests: V2Event[] = [];
            for (const event of turn.queue.slice(takenEventCount)) {
              if (event.type === "permission.asked" || event.type === "permission.replied" || event.type === "form.created" || event.type === "form.replied" || event.type === "form.cancelled") { recoveredRequests.push(event); continue; }
              if (event.type === "session.inbox.enqueued" && eventSession(event) === this.engineRef && event.data.item.type === "user" && !event.data.inboxID.startsWith("msg_t3_turn_") && !event.data.inboxID.startsWith("msg_t3_steer_")) {
                if (this.externalPrompts.size >= 4096 && !this.externalPrompts.has(event.data.inboxID)) { this.wakes.push(...takenWakes); this.broken("OpenCode 2 external prompt limit exceeded"); return { status: "unknown" as const, reason: "OpenCode 2 could not recover background input" }; }
                this.externalPrompts.set(event.data.inboxID, event.data.item.payload.text); continue;
              }
              if (event.type === "session.inbox.cancelled" && this.externalPrompts.delete(event.data.inboxID)) continue;
              if (event.type === "session.inbox.delivered" && !current.running && this.externalPrompts.delete(event.data.inboxID)) continue;
              const root = eventSession(event) === this.engineRef;
              if (root && event.type === "session.execution.started" && !current.running) { current = { key: randomUUID(), events: [], bytes: 0, running: true }; added.push(current); }
              current.events.push(event); current.bytes += Buffer.byteLength(JSON.stringify(event));
              if (root && (event.type === "session.execution.succeeded" || event.type === "session.execution.failed" || event.type === "session.execution.interrupted")) current.running = false;
            }
            this.wakes.push(...takenWakes, ...added);
            if (recoveredRequests.length && rejected(error)) this.recoverRequests(recoveredRequests);
            if (rejected(error)) for (const wake of added) this.offerWake(wake, true);
          }
          delete turn.takenWakeKeys;
          if (!rejected(error)) { this.uncertain = true; if (runningWake && !this.closed) this.broken("OpenCode 2 background work could not be recovered after uncertain prompt admission"); }
          return rejected(error) ? { status: "declined" as const, reason: "OpenCode 2 declined the prompt" } : { status: "unknown" as const, reason: "OpenCode 2 prompt admission is unknown" };
        }
        finally { submission.abort(); }
        if (this.closed || this.active !== turn) return { status: "unknown" as const, reason: "OpenCode 2 session ended during admission" };
        turn.admitted = true; if (!compact) this.first = false;
        setImmediate(() => { void (async () => { if (turn.takenWakeKeys) { for (const key of turn.takenWakeKeys) this.host.emit({ type: "continuation_withdrawn", key }); delete turn.takenWakeKeys; } while (this.active === turn && turn.queue.length) { const event = turn.queue.shift()!; turn.queueBytes -= Buffer.byteLength(JSON.stringify(event)); await this.route(event, true); } if (this.active === turn) turn.draining = false; })().catch(() => this.broken("OpenCode 2 event processing failed")); });
        return { status: "accepted" as const, turnId: id };
      } catch (error) { if (this.closed) return { status: "declined" as const, reason: "OpenCode 2 session is closed" }; if (error instanceof HelperError) return { status: "declined" as const, reason: error.message }; return { status: "declined" as const, reason: "OpenCode 2 turn could not be prepared" }; }
    } finally { this.starting = false; }
  }
  async steer(turnId: string, inputs: ReadonlyArray<EngineInput>) {
    const turn = this.active; if (!turn || turn.id !== turnId || !turn.admitted || turn.interrupted || this.closed || this.recovering) return { status: "declined" as const, reason: "OpenCode 2 turn is not available for steering" };
    const id = `msg_t3_steer_${this.engineRef}:${randomUUID()}`; const steer: Steer = { inputIds: inputs.map((input) => input.inputId), accepted: false, ready: false, sent: false, invalidated: Promise.withResolvers<void>() }; turn.steers.set(id, steer);
    try {
      const prompt = await buildOpenCode2Prompt(inputs); if (!prompt.text && !prompt.files.length) { turn.steers.delete(id); setImmediate(() => this.settleIfReady(turn)); return { status: "declined" as const, reason: "OpenCode 2 requires text or an attachment" }; }
      if (this.closed || this.active !== turn || turn.steers.get(id) !== steer) return { status: "declined" as const, reason: "OpenCode 2 session ended before steering" };
      steer.sent = true;
      const submission = new AbortController(); let sent: boolean;
      try { sent = await Promise.race([bounded(30_000, AbortSignal.any([this.shutdownSignal.signal, submission.signal]), (signal) => this.runtime.client.session.prompt({ sessionID: this.engineRef, id, text: prompt.text, ...(prompt.files.length ? { files: prompt.files } : {}), delivery: "steer" }, { signal })).then(() => true), steer.invalidated.promise.then(() => false)]); }
      finally { submission.abort(); }
      if (!sent) return { status: "unknown" as const, reason: "OpenCode 2 steering admission is unknown" };
      if (this.closed || this.active !== turn || turn.steers.get(id) !== steer) return { status: "unknown" as const, reason: "OpenCode 2 steering admission is unknown" };
      steer.accepted = true; setImmediate(() => {
        if (this.active !== turn) return;
        steer.ready = true; this.emitSteer(turn, id);
        if (turn.held && turn.held.type !== "done") { const outcome = turn.held; delete turn.held; this.finish(turn, outcome); }
        else this.settleIfReady(turn);
      });
      return { status: "accepted" as const };
    } catch (error) {
      turn.steers.delete(id); if (steer.sent && !steer.outcome && !rejected(error)) this.stranded.add(id); setImmediate(() => this.settleIfReady(turn));
      return rejected(error) ? { status: "declined" as const, reason: "OpenCode 2 declined steering" } : { status: "unknown" as const, reason: "OpenCode 2 steering admission is unknown" };
    }
  }
  async interrupt(turnId: string) {
    const turn = this.active; if (!turn || turn.id !== turnId) return;
    if (turn.stopping) throw new HelperError("bad_request", "OpenCode 2 interrupt is already pending");
    turn.stopping = true;
    let stoppingChild = false;
    try {
      const stopChildren = async () => {
        if (!this.children.size) return;
        stoppingChild = true;
        for (let pass = 0; pass < 3; pass++) {
          const active = await bounded(5_000, this.shutdownSignal.signal, (signal) => this.runtime.client.session.active({ signal }));
          const children = [...this.children].filter((id) => id in active);
          if (!children.length) { stoppingChild = false; return; }
          for (const sessionID of children) {
            const result = await bounded(10_000, this.shutdownSignal.signal, (signal) => this.runtime.client.session.interrupt({ sessionID }, { signal }));
            await bounded(10_000, this.shutdownSignal.signal, async (signal) => {
              for (;;) {
                const current = await this.runtime.client.session.active({ signal });
                if (!(sessionID in current)) { this.runningChildren.delete(sessionID); return; }
                if (!result.interrupted) throw new Error("child still running");
                await this.timer(250, signal);
              }
            });
          }
        }
        const remaining = await bounded(5_000, this.shutdownSignal.signal, (signal) => this.runtime.client.session.active({ signal }));
        if ([...this.children].some((id) => id in remaining)) throw new Error("new child work could not be stopped");
        stoppingChild = false;
      };
      await stopChildren();
      const result = await bounded(10_000, this.shutdownSignal.signal, (signal) => this.runtime.client.session.interrupt({ sessionID: this.engineRef }, { signal }));
      if (!result.interrupted) throw new HelperError("transport", "OpenCode 2 interrupt was not confirmed");
      await stopChildren();
      turn.interrupted = true;
    } catch (error) {
      if (stoppingChild && !this.closed) this.broken("OpenCode 2 could not stop native child work");
      if (error instanceof HelperError) throw error;
      throw new HelperError("transport", "OpenCode 2 interrupt failed");
    } finally {
      turn.stopping = false;
      if (this.active === turn && turn.held) {
        const outcome = turn.held.type === "failed" || !turn.interrupted ? turn.held : { type: "interrupted" as const };
        delete turn.held; this.finish(turn, outcome);
      }
    }
  }
  async answerRequest(key: string, answer: RequestAnswer) {
    const request = this.requests.get(key); if (!request) throw new HelperError("bad_request", "No open OpenCode request");
    if (request.answering) throw new HelperError("bad_request", "OpenCode request is already being answered");
    const sessionRequest = this.sessionRequests.has(key);
    request.answering = true;
    try {
      if (request.type === "form") { const reply = formReply(request.value, answer); if (reply.type === "cancel") await bounded(10_000, this.shutdownSignal.signal, (signal) => this.runtime.client.session.form.cancel(reply, { signal })); else await bounded(10_000, this.shutdownSignal.signal, (signal) => this.runtime.client.session.form.reply(reply, { signal })); }
      else { const grants = this.grants.get(request.value.sessionID) ?? []; const result = permissionReply(request.value, answer.outcome, grants); if (result.grants.length !== grants.length) { const names = this.params.mcp ? { goat: goatMcpServerName(this.params.threadId), cua: null } : null; const applied = this.settings.runtimeMode === "full-access" ? [] : result.grants; await bounded(10_000, this.shutdownSignal.signal, (signal) => this.runtime.client.session.update({ sessionID: request.value.sessionID, permissions: sessionRules({ runtimeMode: this.settings.runtimeMode, interactionMode: this.settings.interactionMode }, [], applied, names, false) }, { signal })); this.grants.set(request.value.sessionID, result.grants); } await bounded(10_000, this.shutdownSignal.signal, (signal) => this.runtime.client.permission.reply(result.reply, { signal })); }
    } catch (error) {
      // v1 adapter.ts:4015-4030 and adapterUtilities.ts:76-80 treat a missing form as settled.
      if (sessionRequest && request.type === "form" && typeof error === "object" && error !== null && "_tag" in error && error._tag === "FormNotFoundError" && "id" in error && error.id === key) {
        this.sessionRequests.delete(key); if (this.requests.get(key) === request && this.requests.delete(key)) this.host.emit({ type: "request_closed", key }); return;
      }
      if (error instanceof HelperError) throw error; throw new HelperError("transport", "OpenCode 2 request response failed");
    }
    finally { delete request.answering; }
    this.sessionRequests.delete(key); if (this.requests.delete(key)) this.host.emit({ type: "request_closed", key });
  }
  async shutdown() {
    if (this.closed) { if (this.closing) await this.closing; return; } this.closed = true; this.shutdownSignal.abort();
    if (this.active?.takenWakeKeys) { for (const key of this.active.takenWakeKeys) this.host.emit({ type: "continuation_withdrawn", key }); delete this.active.takenWakeKeys; }
    for (const wake of this.wakes.splice(0)) this.host.emit({ type: "continuation_withdrawn", key: wake.key });
    for (const id of this.detached.keys()) this.finishDetached(id, "interrupted");
    const turn = this.active;
    if (turn?.admitted) { turn.stopping = false; this.finish(turn, { type: "interrupted" }); if (this.active === turn) await turn.finished.promise; }
    else if (turn) { turn.admissionCancelled.resolve(); this.active = undefined; }
    try { if (turn) await bounded(5_000, undefined, (signal) => this.runtime.client.session.interrupt({ sessionID: this.engineRef }, { signal })); } catch { this.host.log("warn", "OpenCode 2 could not confirm shutdown interruption"); }
    try {
      if (this.mcpOwned) {
        try {
          await bounded(5_000, undefined, (signal) =>
            this.runtime.client.mcp.remove({ server: goatMcpServerName(this.params.threadId), location: { directory: this.params.cwd } }, { signal }),
          );
        } catch {
          this.host.log("warn", "OpenCode 2 could not remove its MCP registration");
        }
      }
      for (const server of this.externalMcpOwned) {
        try {
          await bounded(5_000, undefined, (signal) =>
            this.runtime.client.mcp.remove({ server, location: { directory: this.params.cwd } }, { signal }),
          );
        } catch {
          this.host.log("warn", `OpenCode 2 could not remove external MCP registration "${server}"`);
        }
      }
    } finally { await this.closeRuntime(); }
  }
}
