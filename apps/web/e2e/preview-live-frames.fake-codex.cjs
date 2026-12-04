#!/usr/bin/env node
// Local JSON-RPC fake codex app-server for the N8 live preview frames real-host Playwright proof.
const fs = require("node:fs");
const readline = require("node:readline");

const template = JSON.parse(fs.readFileSync(process.env.N8_CODEX_TEMPLATE, "utf8"));
const entries = template.entries;
const response = (id) => structuredClone(entries.find((e) => e.type === "emit_inbound" && e.frame.id === id).frame.result);
const event = (method, predicate = () => true) => structuredClone(entries.find((e) => e.type === "emit_inbound" && e.frame.method === method && predicate(e.frame)).frame);
const record = (value) => fs.appendFileSync(process.env.N8_CODEX_RECORD, JSON.stringify(value) + "\n");
const send = (value) => process.stdout.write(JSON.stringify(value) + "\n");

record({ method: "ready", pid: process.pid });
process.on("exit", () => record({ method: "exit", pid: process.pid }));

const threadId = `n8-engine-${process.pid}`;
let turnNumber = 0;

readline.createInterface({ input: process.stdin }).on("line", (raw) => {
  const frame = JSON.parse(raw);
  const method = frame.method;
  if (method === "initialized") return;
  if (method === "initialize") return send({ id: frame.id, result: response(1) });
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
  if (method === "config/read") return send({ id: frame.id, result: { config: {}, origins: {} } });
  if (method === "turn/start") {
    const id = frame.params.threadId;
    const turnId = `n8-turn-${process.pid}-${++turnNumber}`;
    const result = response(4);
    result.turn.id = turnId;
    send({ id: frame.id, result });
    const started = event("turn/started");
    started.params.threadId = id;
    started.params.turn.id = turnId;
    send(started);
    // Emit a running goat_screen_run call and hold the turn open so Agents on screen stays active.
    send({
      method: "item/started",
      params: {
        threadId: id,
        turnId,
        item: {
          type: "dynamicToolCall",
          id: `n8-screen-${process.pid}-${turnNumber}`,
          tool: "goat_screen_run",
          arguments: { title: "Notes", code: "await screen.app({ name: 'Notes' })" },
          status: "inProgress",
        },
      },
    });
    record({ method: "turn/start", threadId: id, turnId });
    return;
  }
  if (method === "turn/interrupt") {
    if (frame.id !== undefined) send({ id: frame.id, result: {} });
    const finished = event("turn/completed");
    finished.params.threadId = frame.params.threadId;
    finished.params.turn.id = frame.params.turnId;
    finished.params.turn.status = "interrupted";
    finished.params.turn.items = [];
    send(finished);
    return;
  }
  if (frame.id !== undefined) send({ id: frame.id, error: { code: -32601, message: `unsupported method ${method}` } });
});
