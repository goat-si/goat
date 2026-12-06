// A deterministic in-process MSP fixture; no CLI, credentials, or network.
export const calls: Array<{ method: string; params: any; options?: any }> = [];
export const launches: any[] = [];
export let closes = 0;
export let sendNotification: (method: string, params: any) => void = () => {};
export let decideFails = false;
/** approval/decide then resolves the approval and throws (Muse settled it but the reply failed). */
export function failDecide(value: boolean) { decideFails = value; }
/** Replaces approval/decide: may emit notifications, resolve later, or throw. */
export let decideHook: ((params: any, emit: (method: string, params: any) => void) => Promise<void>) | undefined;
export function onDecide(hook: typeof decideHook) { decideHook = hook; }
/** Replaces turn/steer: may emit notifications, resolve later, or return a custom response. */
export let steerHook: ((params: any, emit: (method: string, params: any) => void) => Promise<any>) | undefined;
export function onSteer(hook: typeof steerHook) { steerHook = hook; }
export function reset() { calls.length = 0; launches.length = 0; closes = 0; decideFails = false; decideHook = undefined; steerHook = undefined; }
export function spawnMspConnection(options: any) {
  launches.push(options);
  calls.push(options);
  let sequence = 0;
  let notification: (event: any) => void = () => {};
  let resolveClosed: () => void = () => {};
  const closed = new Promise<void>((resolve) => { resolveClosed = resolve; });
  const exited = new Promise<never>(() => {});
  let active: { sessionId: string; turnId: string; input: string } | undefined;
  const emit = (method: string, params: any) => notification({ method, params });
  sendNotification = emit;
  const complete = () => {
    if (!active) return;
    const { sessionId, turnId } = active;
    emit("item/started", { sessionId, turnId, item: { itemId: "message", turnId, kind: "agentMessage", revision: 1, status: "inProgress" } });
    emit("item/delta", { sessionId, turnId, itemId: "message", delta: "hello" });
    emit("item/completed", { sessionId, turnId, item: { itemId: "message", turnId, kind: "agentMessage", revision: 2, status: "completed", text: "hello" } });
    for (const [itemId, kind, tool, field, delta] of [["reason", "reasoning", undefined, "summary.0", "think"], ["cmd", "toolCall", "shell", "output", "file"]]) {
      const base = { itemId, turnId, kind, ...(tool ? { tool, args: '{"command":"ls"}' } : {}), revision: 1, status: "inProgress" };
      emit("item/started", { sessionId, turnId, item: base });
      emit("item/delta", { sessionId, turnId, itemId, field, delta });
      emit("item/completed", { sessionId, turnId, item: { ...base, revision: 2, status: "completed", ...(kind === "reasoning" ? { summary: [delta] } : { visibleOutput: delta }) } });
    }
    emit("item/completed", { sessionId, turnId, item: { itemId: "tool", turnId, kind: "toolCall", tool: "goat_call", args: '{"path":"thread.read"}', revision: 1, status: "completed", result: { summary: "Read thread" } } });
    emit("turn/completed", { sessionId, turnId, terminal: "completed" });
    active = undefined;
  };
  const connection = {
    closed,
    mintCommandId: () => `native-${++sequence}`,
    onNotification: (handler: typeof notification) => { notification = handler; },
    onProtocolError: (_handler: unknown) => {},
    onServerRequest: (_handler: unknown) => {},
    async request(method: string, params: any) {
      calls.push({ method, params });
      if (method === "model/list") return { providerId: "meta", models: [{ providerId: "meta", modelId: "muse-example", displayLabel: "Muse Example", isDefault: true, variants: ["low", "high"], defaultReasoningEffort: "high" }] };
      throw new Error("unexpected request");
    },
    async command(method: string, params: any, opts: any) {
      calls.push({ method, params, options: opts });
      if (method === "session/start" || method === "session/resume") return { session: { sessionId: params.sessionId ?? "muse-gen-session", modelId: params.modelId } };
      if (method === "session/setApprovalMode" || method === "session/setModel") return {};
      if (method === "turn/start") {
        const display = params.displayText ?? params.input?.[0]?.text ?? "";
        if (display === "start-fail") throw Object.assign(new Error("untrusted failure text"), { kind: "commandRejected" });
        if (display === "start-unknown") throw new Error("untrusted transport detail");
        if (display === "start-stall") return new Promise(() => {});
        const turnId = opts.commandId;
        active = { sessionId: params.sessionId, turnId, input: display };
        if (display === "hold" || display.includes("text-hang")) return { turnId };
        if (params.displayText === undefined) {
          if (display.includes("text-approval")) {
            setImmediate(() => emit("approval/requested", { sessionId: params.sessionId, turnId, approvalId: "a1", currentRequirementId: { approvalId: "a1", sourceIndex: 0 }, availableChoices: [{ choiceId: "no", decision: "denied" }] }));
          } else if (display.includes("text-quota")) {
            setImmediate(() => emit("turn/completed", { sessionId: params.sessionId, turnId, terminal: "failed", error: { kind: "modelError", message: "quota exceeded", quota: { resetAt: "later" } } }));
          } else if (display.includes("text-garbage")) {
            setImmediate(() => {
              emit("item/completed", { sessionId: params.sessionId, turnId, item: { itemId: "m1", turnId, kind: "agentMessage", revision: 1, status: "completed", text: "not json" } });
              emit("turn/completed", { sessionId: params.sessionId, turnId, terminal: "completed" });
            });
          } else {
            setImmediate(() => {
              emit("item/completed", { sessionId: params.sessionId, turnId, item: { itemId: "m1", turnId, kind: "agentMessage", revision: 1, status: "completed", text: '{"title":"Muse Title","needsRefinement":false}' } });
              emit("turn/completed", { sessionId: params.sessionId, turnId, terminal: "completed" });
            });
          }
          return { turnId };
        }
        if (params.displayText === "approval") setImmediate(() => emit("approval/requested", { sessionId: params.sessionId, turnId, approvalId: "a1", currentRequirementId: { approvalId: "a1", sourceIndex: 0 }, subject: { kind: "shell", command: "list files" }, availableChoices: [{ choiceId: "yes", label: "Allow", decision: "approved", scope: "once" }, { choiceId: "no", label: "Deny", decision: "denied", scope: "once" }] }));
        else if (params.displayText === "question") setImmediate(() => emit("userInput/requested", { sessionId: params.sessionId, turnId, userInputId: "q1", questions: [{ id: "q", header: "Choice", question: "Choose", options: [{ label: "blue" }], selection: { mode: "single" } }] }));
        else if (params.displayText === "child-update") setImmediate(() => {
          const child = (method: string, sourceIndex: number, command: string) => emit(method, { sessionId: params.sessionId, turnId: "child", subagentOrigin: { subagentId: "child" }, approvalId: "c-up", currentRequirementId: { approvalId: "c-up", sourceIndex }, subject: { kind: "shell", command }, availableChoices: [{ choiceId: "yes", decision: "approved", scope: "once" }, { choiceId: "no", decision: "denied", scope: "once" }] });
          child("approval/requested", 0, "ls");
          child("approval/updated", 1, "rm -rf build");
        });
        else if (params.displayText === "turn-fail") setImmediate(() => emit("turn/completed", { sessionId: params.sessionId, turnId, terminal: "failed", error: { message: "auth required" } }));
        else if (String(params.displayText).startsWith("turn-fail:")) setImmediate(() => emit("turn/completed", { sessionId: params.sessionId, turnId, terminal: "failed", error: { message: String(params.displayText).slice("turn-fail:".length) } }));
        else {
          complete(); // deliberately before the command response
          if (params.displayText === "background") setImmediate(() => setImmediate(() => {
            emit("approval/requested", { sessionId: params.sessionId, turnId: "child", subagentOrigin: { subagentId: "child" }, approvalId: "background-approval", subject: { kind: "shell", command: "ls" }, availableChoices: [{ choiceId: "yes", decision: "approved", scope: "once" }] });
            emit("turn/started", { sessionId: params.sessionId, turnId: "background-wake" });
            emit("item/completed", { sessionId: params.sessionId, turnId: "background-wake", item: { itemId: "wake-message", turnId: "background-wake", kind: "agentMessage", revision: 1, status: "completed", text: "wake reply" } });
            emit("turn/completed", { sessionId: params.sessionId, turnId: "background-wake", terminal: "completed" });
          }));
        }
        return { turnId };
      }
      if (method === "turn/steer") {
        if (steerHook) return steerHook(params, emit);
        return { turnId: params.expectedTurnId };
      }
      if (method === "turn/interrupt") { emit("turn/completed", { sessionId: params.sessionId, turnId: params.turnId, terminal: "cancelled" }); active = undefined; return {}; }
      if (method === "approval/decide" && decideHook) { await decideHook(params, emit); return {}; }
      if (method === "approval/decide") { emit("approval/resolved", { sessionId: params.sessionId, turnId: active?.turnId, approvalId: params.approvalId }); if (decideFails) throw new Error("decide reply lost"); setImmediate(complete); return {}; }
      if (method === "userInput/answer") { emit("userInput/settled", { sessionId: params.sessionId, turnId: active?.turnId, userInputId: params.userInputId }); setImmediate(complete); return {}; }
      if (method === "userInput/cancel") { emit("userInput/settled", { sessionId: params.sessionId, turnId: active?.turnId, userInputId: params.userInputId }); return {}; }
      throw new Error("unexpected command");
    },
  };
  return {
    async initialize(params: any) {
      calls.push(params);
      if (process.env.GOAT2_MUSE_FAKE_FAIL === "1") throw new Error("fixture failure");
      if (process.env.GOAT2_MUSE_FAKE_FAIL === "auth") throw new Error("auth required: token sk-SECRET123 expired");
      return { initializeResult: { schema: { version: 1 }, grantedCapabilities: ["sessionMcp"] }, connection, exited };
    },
    async close() { closes++; resolveClosed(); },
  };
}
