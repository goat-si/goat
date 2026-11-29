// Semantic trace for terminal frame scenarios (terminal_frame_bounds) on v1. The driver
// (ParityTerminalScenarios.integration.test.ts) decodes each frame's payload with the schema of the v1
// RPC that carries it (packages/contracts/src/rpc.ts:1805-1833 @ 916b5ccc1b2) and, when it decodes,
// calls the terminal manager; this file names what refused it in the parity vocabulary
// (`terminal.refused.code`, goat2-parity trace.rs TerminalRefusal).

/** The v1 RPC and the payload a terminal step sends, `data` repeated and `malformed` fields replaced. */
export function terminalPayload(step: any, threadId: string, workspace: string): { method: string; payload: Record<string, unknown> } {
  let method: string;
  let payload: Record<string, unknown>;
  if (step.do === "terminal_input") {
    method = "terminal.write";
    payload = { threadId, terminalId: step.terminal, data: String(step.data).repeat(step.repeat ?? 1) };
  } else if (step.do === "terminal_resize") {
    method = "terminal.resize";
    payload = { threadId, terminalId: step.terminal, cols: step.cols, rows: step.rows };
  } else if (step.do === "terminal_subscribe") {
    method = "terminal.attach";
    payload = { threadId, terminalId: step.terminal, cols: step.cols, rows: step.rows };
  } else if (step.do === "terminal_open") {
    // v1 needs a client-chosen terminal id and a folder; GOAT 2's open has neither (the core picks the
    // id, the folder defaults to the thread's), so the driver uses the step id and the run's workspace.
    method = "terminal.open";
    payload = { threadId, terminalId: step.id, cwd: step.cwd === undefined ? workspace : workspace + "/" + step.cwd, cols: step.cols, rows: step.rows };
  } else {
    throw new Error("not a terminal step: " + JSON.stringify(step.do));
  }
  for (const [field, value] of Object.entries(step.malformed ?? {})) {
    if (!(field in payload)) throw new Error("step " + step.id + ": the payload has no field " + field);
    payload[field] = value;
  }
  return { method, payload };
}

/**
 * What a failed payload decode refused, from the first issue of v1's SchemaError (effect 4 issue
 * tree: Composite and Pointer nodes down to an InvalidType or a Filter naming its check). A value of
 * the wrong type (for an optional field: an AnyOf that no member of the union took), or a size that
 * is no integer, is a frame v1 cannot read (`bad_frame`); a failed length or range check is the
 * bound it names.
 */
export function v1DecodeRefusal(issue: any): string {
  const path: unknown[] = [];
  let node = issue;
  while (node !== undefined) {
    if (node._tag === "Pointer") {
      path.push(...node.path);
      node = node.issue;
    } else if (Array.isArray(node.issues) && node.issues.length > 0) {
      node = node.issues[0];
    } else break;
  }
  const field = String(path[0] ?? "");
  if (node?._tag === "InvalidType" || (node?._tag === "AnyOf" && node.issues?.length === 0)) return "bad_frame";
  if (node?._tag !== "Filter") return "other";
  const check = String(node.filter?.annotations?.representation?.id ?? "");
  if (field === "data") {
    if (check === "effect/schema/isMinLength") return "input_empty";
    if (check === "effect/schema/isMaxLength") return "input_too_long";
  }
  if (field === "cols" || field === "rows") {
    if (check === "effect/schema/isInt") return "bad_frame";
    if (check === "effect/schema/isGreaterThanOrEqualTo" || check === "effect/schema/isLessThanOrEqualTo") return "grid_out_of_range";
  }
  return "other";
}

/** What a terminal manager failure refused, by its error tag (packages/contracts/src/terminal.ts). */
export function v1ManagerRefusal(tag: string): string {
  if (tag === "TerminalSessionLookupError") return "unknown_terminal";
  if (tag === "TerminalCwdNotFoundError") return "cwd_not_found";
  return "other";
}

/** The terminal a terminal manager failure names: its own `terminalId` field, when it has one. */
export function v1ManagerTerminal(error: any): string | undefined {
  return typeof error?.terminalId === "string" ? error.terminalId : undefined;
}

/** The observed trace: refusals in step order, each naming the terminal of the call it answers. */
export function traceFromV1Terminal(input: {
  scenario: any;
  refusals: ReadonlyArray<{ thread: string; step: string; code: string; terminal?: string }>;
  failure?: string;
}) {
  const events = input.refusals.map((r, i) => ({
    seq: i + 1,
    kind: "terminal.refused",
    thread: r.thread,
    step: r.step,
    code: r.code,
    ...(r.terminal === undefined ? {} : { terminal: r.terminal }),
  }));
  return {
    v: 1,
    target: "v1",
    scenario: input.scenario.name,
    outcome: input.failure === undefined ? { outcome: "ok" } : { outcome: "error", reason: input.failure },
    events,
    streams: {},
    incomplete: false,
  };
}
