import type { OpenCode2Runtime } from "../../src/engines/opencode2/runtime.ts";
import type { V2Event } from "@opencode/client";

type Recorded = { method: string; input: unknown };
export function scriptedRuntime(version = "2.0.28") {
  const calls: Recorded[] = []; const queue: V2Event[] = []; let notify: (() => void) | undefined; let stopped = false; let streamLost = false; let sequence = 0;
  let history: unknown[] = []; let models: unknown[] = []; let active: Record<string, { type: "running" }> = {}; let reconnectFailures = 0; let nativeDirectory: string | undefined;
  const keepActive = new Set<string>();
  let nativeRequests: unknown[] = []; const nativeForms = new Map<string, unknown[]>();
  const nativeInbox = new Map<string, Array<{ id: string }>>();
  const parents = new Map<string, string>();
  let mcpFailure = false, activeFailure = false, cancelFailure = false, updateFailure = false, suppressCancellationEvents = false;
  const mcpServerFailures = new Map<string, string>();
  const failure = Promise.withResolvers<Error | undefined>();
  let promptGate: ReturnType<typeof Promise.withResolvers<void>> | undefined;
  let promptReached: ReturnType<typeof Promise.withResolvers<void>> | undefined;
  let activeGate: ReturnType<typeof Promise.withResolvers<void>> | undefined;
  let activeReached: ReturnType<typeof Promise.withResolvers<void>> | undefined;
  let updateGate: ReturnType<typeof Promise.withResolvers<void>> | undefined;
  let updateReached: ReturnType<typeof Promise.withResolvers<void>> | undefined;
  let interruptGate: ReturnType<typeof Promise.withResolvers<void>> | undefined;
  let interruptReached: ReturnType<typeof Promise.withResolvers<void>> | undefined;
  let interruptTarget: string | undefined;
  let failedInterrupt: string | undefined;
  let replyGate: ReturnType<typeof Promise.withResolvers<void>> | undefined;
  let replyReached: ReturnType<typeof Promise.withResolvers<void>> | undefined;
  let historyGate: ReturnType<typeof Promise.withResolvers<void>> | undefined;
  let historyReached: ReturnType<typeof Promise.withResolvers<void>> | undefined;
  let instructionsGate: ReturnType<typeof Promise.withResolvers<void>> | undefined;
  let instructionsError: unknown;
  let instructionsReached: ReturnType<typeof Promise.withResolvers<void>> | undefined;
  let promptError: Error | undefined;
  let formReplyError: unknown;
  const add = (method: string, input: unknown) => calls.push({ method, input });
  const emit = (type: string, data: Record<string, unknown>, extra: Record<string, unknown> = {}) => {
    queue.push({ id: `event-${++sequence}`, created: sequence, type, data, durable: { aggregateID: "session-v2", seq: sequence, version: type.startsWith("session.tool.") ? 2 : 1 }, ...extra } as unknown as V2Event); notify?.();
  };
  async function* events() { while (!stopped) { if (!queue.length && !streamLost) await new Promise<void>((resolve) => { notify = resolve; }); notify = undefined; if (streamLost) { streamLost = false; throw new Error("synthetic stream loss"); } while (queue.length) yield queue.shift()!; } }
  const client = {
    model: { async list() { add("model.list", {}); return { data: models, location: { directory: "/tmp" } }; } },
    permission: { request: { async list() { return { data: nativeRequests }; } }, async reply(input: { sessionID: string; requestID: string; decision: string }) { add("permission.reply", input); replyReached?.resolve(); if (replyGate) await replyGate.promise; if (!suppressCancellationEvents && input.decision === "reject") emit("permission.replied", { sessionID: input.sessionID, requestID: input.requestID, reply: "reject" }); } },
    mcp: {
      async add(input: { server?: string }) {
        add("mcp.add", input);
        const serverFailure = input?.server ? mcpServerFailures.get(input.server) : undefined;
        if (serverFailure !== undefined) throw new Error(serverFailure);
        if (mcpFailure) throw new Error("synthetic mcp failure");
      },
      async remove(input: unknown) { add("mcp.remove", input); },
    },
    session: {
      async create(input: unknown) { add("session.create", input); return { id: "session-v2" }; },
      async get(input: { sessionID: string }) { add("session.get", input); const parentID = parents.get(input.sessionID); return { id: input.sessionID, ...(parentID ? { parentID } : {}), ...(nativeDirectory ? { location: { directory: nativeDirectory } } : {}) }; },
      async move(input: unknown) { add("session.move", input); },
      async active() { add("session.active", {}); activeReached?.resolve(); if (activeGate) await activeGate.promise; if (activeFailure) throw new Error("synthetic active failure"); return active; },
      async update(input: unknown) { add("session.update", input); updateReached?.resolve(); if (updateGate) await updateGate.promise; if (updateFailure) throw new Error("synthetic-secret-token"); },
      async switchModel(input: unknown) { add("session.switchModel", input); },
      async prompt(input: { id: string; text: string; delivery?: string }) { add("session.prompt", input); promptReached?.resolve(); if (promptGate) await promptGate.promise; if (promptError) throw promptError; return { id: input.id, sessionID: "session-v2", type: "user" }; },
      async compact(input: unknown) { add("session.compact", input); return { id: "compact", sessionID: "session-v2", type: "compaction" }; },
      async interrupt(input: { sessionID: string }) { add("session.interrupt", input); if (!interruptTarget || interruptTarget === input.sessionID) { interruptReached?.resolve(); if (interruptGate) await interruptGate.promise; } if (input.sessionID === failedInterrupt) throw new Error("synthetic child failure"); if (!keepActive.has(input.sessionID)) delete active[input.sessionID]; return { interrupted: true }; },
      inbox: { async list(input: { sessionID: string }) { add("session.inbox.list", input); return nativeInbox.get(input.sessionID) ?? []; }, async cancel(input: unknown) { add("session.inbox.cancel", input); if (cancelFailure) throw new Error("synthetic cancellation failure"); } },
      form: { async list(input: { sessionID: string }) { add("session.form.list", input); return nativeForms.get(input.sessionID) ?? []; }, async cancel(input: { sessionID: string; formID: string }) { add("session.form.cancel", input); if (formReplyError) throw formReplyError; if (!suppressCancellationEvents) emit("form.cancelled", { sessionID: input.sessionID, id: input.formID }); }, async reply(input: unknown) { add("session.form.reply", input); if (formReplyError) throw formReplyError; } },
      instructions: { entry: { async put(input: unknown) { add("session.instructions.entry.put", input); instructionsReached?.resolve(); if (instructionsGate) await instructionsGate.promise; if (instructionsError) throw instructionsError; } } },
    },
    message: { async list(input: unknown) { add("message.list", input); historyReached?.resolve(); if (historyGate) await historyGate.promise; return { data: history, cursor: {} }; } },
  };
  const runtime = { client, version, events: { [Symbol.asyncIterator]: events }, failure: failure.promise, async reconnect() { add("reconnect", {}); if (reconnectFailures-- > 0) throw new Error("synthetic reconnect failure"); return { [Symbol.asyncIterator]: events }; }, async close() { add("close", {}); stopped = true; failure.resolve(undefined); notify?.(); } } as unknown as OpenCode2Runtime;
  return { runtime, calls, emit, failInstructions(error: unknown) { instructionsError = error; }, holdInstructions() { const gate = Promise.withResolvers<void>(); const reached = Promise.withResolvers<void>(); instructionsGate = gate; instructionsReached = reached; return { reached: reached.promise, release: () => { gate.resolve(); instructionsGate = undefined; instructionsReached = undefined; } }; }, suppressCancellationEvents() { suppressCancellationEvents = true; }, breakStream() { streamLost = true; notify?.(); }, crash() { failure.resolve(new Error("synthetic crash")); }, setHistory(value: unknown[]) { history = value; }, setParent(id: string, parent: string) { parents.set(id, parent); }, setRequests(value: unknown[]) { nativeRequests = value; }, setForms(id: string, value: unknown[]) { nativeForms.set(id, value); }, setInbox(id: string, value: Array<{ id: string }>) { nativeInbox.set(id, value); }, setModels(value: unknown[]) { models = value; }, setActive(value: typeof active) { active = value; }, keepActive(id: string) { keepActive.add(id); }, setNativeDirectory(value: string) { nativeDirectory = value; }, failReconnect(count: number) { reconnectFailures = count; }, failMcp(value: boolean) { mcpFailure = value; }, failMcpServer(name: string, message: string) { mcpServerFailures.set(name, message); }, failActive(value: boolean) { activeFailure = value; }, failCancel(value: boolean) { cancelFailure = value; }, failFormReply(error: unknown) { formReplyError = error; }, failUpdate(value: boolean) { updateFailure = value; }, failInterrupt(id: string) { failedInterrupt = id; }, failPrompt(error: Error | undefined) { promptError = error; }, holdHistory() { const gate = Promise.withResolvers<void>(); const reached = Promise.withResolvers<void>(); historyGate = gate; historyReached = reached; return { reached: reached.promise, release: () => { gate.resolve(); historyGate = undefined; } }; }, holdReply() { const gate = Promise.withResolvers<void>(); const reached = Promise.withResolvers<void>(); replyGate = gate; replyReached = reached; return { reached: reached.promise, release: () => { gate.resolve(); replyGate = undefined; } }; }, holdActive() { const gate = Promise.withResolvers<void>(); const reached = Promise.withResolvers<void>(); activeGate = gate; activeReached = reached; return { reached: reached.promise, release: () => { gate.resolve(); activeGate = undefined; } }; }, holdUpdate() { const gate = Promise.withResolvers<void>(); const reached = Promise.withResolvers<void>(); updateGate = gate; updateReached = reached; return { reached: reached.promise, release: () => { gate.resolve(); updateGate = undefined; } }; }, holdPrompt() { const gate = Promise.withResolvers<void>(); const reached = Promise.withResolvers<void>(); promptGate = gate; promptReached = reached; return { reached: reached.promise, release: () => { gate.resolve(); promptGate = undefined; } }; }, holdInterrupt(target?: string) { const gate = Promise.withResolvers<void>(); const reached = Promise.withResolvers<void>(); interruptGate = gate; interruptReached = reached; interruptTarget = target; return { reached: reached.promise, release: () => { gate.resolve(); interruptGate = undefined; interruptTarget = undefined; } }; } };
}
