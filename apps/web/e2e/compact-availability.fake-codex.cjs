#!/usr/bin/env node
// A local JSON-RPC app-server for the DF3 browser proof. Only synthetic test inputs are recorded.
const fs = require("node:fs");
const readline = require("node:readline");
const template = JSON.parse(fs.readFileSync(process.env.DF3_CODEX_TEMPLATE, "utf8"));
const entries = template.entries;
const response = (id) => structuredClone(entries.find((e) => e.type === "emit_inbound" && e.frame.id === id).frame.result);
const event = (method, predicate = () => true) => structuredClone(entries.find((e) => e.type === "emit_inbound" && e.frame.method === method && predicate(e.frame)).frame);
const record = (value) => fs.appendFileSync(process.env.DF3_CODEX_RECORD, JSON.stringify(value) + "\n");
const send = (value) => process.stdout.write(JSON.stringify(value) + "\n");
record({ method: "ready", pid: process.pid });
process.on("exit", () => record({ method: "exit", pid: process.pid }));
const threadId = `df3-engine-${process.pid}`;
let turnNumber = 0;

readline.createInterface({ input: process.stdin }).on("line", (raw) => {
  const frame = JSON.parse(raw);
  const method = frame.method;
  if (method === "initialized") return;
  if (method === "initialize") return send({ id: frame.id, result: response(1) });
  if (method === "account/read") return send({ id: frame.id, result: { account: { type: "apiKey" }, requiresOpenaiAuth: true } });
  if (method === "model/list") return send({ id: frame.id, result: { data: [{ id: "gpt-6-luna", model: "gpt-6-luna", displayName: "gpt-6-luna", description: "", hidden: false, isDefault: true, defaultReasoningEffort: "medium", supportedReasoningEfforts: [{ reasoningEffort: "medium", description: "" }] }] } });
  if (method === "thread/start" || method === "thread/resume") {
    const result = response(2);
    const id = method === "thread/resume" ? frame.params.threadId : threadId;
    result.thread.id = id;
    result.thread.sessionId = id;
    result.thread.cwd = frame.params.cwd ?? process.cwd();
    result.cwd = result.thread.cwd;
    record({ method, threadId: id });
    return send({ id: frame.id, result });
  }
  if (method === "thread/fork") return send({ id: frame.id, error: { code: -32601, message: "unsupported" } });
  if (method === "config/read") return send({ id: frame.id, result: { config: {}, origins: {} } });
  if (method === "thread/compact/start") {
    record({ method, threadId: frame.params.threadId });
    send({ id: frame.id, result: {} });
    const turn = { id: `compact-${process.pid}-${++turnNumber}`, items: [], status: "inProgress", error: null };
    send({ method: "turn/started", params: { threadId: frame.params.threadId, turn } });
    const finish = () => send({ method: "turn/completed", params: { threadId: frame.params.threadId, turn: { ...turn, status: "completed" } } });
    if (process.env.COMPACT_NATIVE_HOLD && fs.existsSync(process.env.COMPACT_NATIVE_HOLD)) {
      record({ method: "native-held", pid: process.pid });
      const timer = setInterval(() => {
        if (fs.existsSync(process.env.COMPACT_NATIVE_RELEASE)) { clearInterval(timer); finish(); }
      }, 50);
    } else finish();
    return;
  }
  if (method === "turn/start") {
    const id = frame.params.threadId;
    const text = (frame.params.input ?? []).filter((x) => x.type === "text").map((x) => x.text).join("\n");
    record({ method, threadId: id, text });
    const turnId = `df3-turn-${process.pid}-${++turnNumber}`;
    const result = response(4);
    result.turn.id = turnId;
    send({ id: frame.id, result });
    const started = event("turn/started");
    started.params.threadId = id;
    started.params.turn.id = turnId;
    send(started);
    const completed = event("item/completed", (f) => f.params.item.type === "agentMessage");
    const answer = text.includes("DF3_FOLLOWUP") ? (text.includes("DF3_FIRST_QUESTION") ? "DF3_CONTEXT_KEPT" : "DF3_CONTEXT_MISSING") : text.includes("DF3_FIRST_QUESTION") ? "DF3_FIRST_ANSWER" : "DF3_SECOND_ANSWER";
    completed.params.threadId = id;
    completed.params.turnId = turnId;
    completed.params.item.id = `df3-answer-${process.pid}-${turnNumber}`;
    completed.params.item.text = answer;
    const finish = () => {
    send(completed);
    const finished = event("turn/completed");
    finished.params.threadId = id;
    finished.params.turn.id = turnId;
    finished.params.turn.items = [completed.params.item];
    send(finished);
    };
    if (text.includes("COMPACT_HOLD")) {
      record({ method: "held", pid: process.pid });
      const timer = setInterval(() => {
        if (fs.existsSync(process.env.COMPACT_RELEASE)) { clearInterval(timer); finish(); }
      }, 50);
    } else finish();
    return;
  }
  if (frame.id !== undefined) send({ id: frame.id, error: { code: -32601, message: `unsupported method ${method}` } });
});
