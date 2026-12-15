#!/usr/bin/env node
// A local Codex app-server fixture. The host still runs the real Codex engine and owns all state.
import * as fs from "node:fs";
import * as readline from "node:readline";
import * as path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../..");
const recording = JSON.parse(fs.readFileSync(path.join(root, "crates/goat2-engine-codex/tests/fixtures/codex-0.167.0/basic.json"), "utf8"));
const thread = recording.entries.find((e: any) => e.frame?.result?.thread)?.frame.result;
const threadId = thread.thread.id;
// By default this is the usage-limit scenario. Only the isolated persistence
// scenario advertises the capability and keeps turns open for real controls.
const persistent = process.argv.includes("--persistence");
let sequence = 0;
let activeId: string | undefined;
const send = (frame: unknown) => process.stdout.write(JSON.stringify(frame) + "\n");
const model = { id: "gpt-6-luna", model: "gpt-6-luna", displayName: "GPT-6 Luna", description: "", hidden: false, isDefault: true, defaultReasoningEffort: "medium", supportedReasoningEfforts: [{ reasoningEffort: "medium", description: "" }] };
if (persistent) model.supportedReasoningEfforts.push({ reasoningEffort: "persistent", description: "" });
if (process.argv.includes("--version")) {
  process.stdout.write("codex-cli 0.167.0\n");
} else {
  const input = readline.createInterface({ input: process.stdin });
  input.on("line", (line) => {
    const f = JSON.parse(line);
    const reply = (result: unknown) => send({ id: f.id, result });
    switch (f.method) {
      case "initialize": reply({ userAgent: "T3 Code/0.167.0 (Mac OS 26.1.0; arm64) vscode/0.0.0", codexHome: "/scratch", platformFamily: "unix", platformOs: "macos" }); break;
      case "initialized": break;
      case "account/read": reply({ account: { type: "apiKey" }, requiresOpenaiAuth: true }); break;
      case "config/read": reply({ config: {}, origins: {} }); break;
      case "model/list": reply({ data: [model], nextCursor: null }); break;
      case "account/rateLimits/read": reply({ rateLimits: { limitId: null, limitName: null, primary: null, secondary: null } }); break;
      case "skills/list": reply({ data: [] }); break;
      case "thread/start":
      case "thread/resume": reply(thread); break;
      case "thread/turns/list": reply({ data: [], nextCursor: null }); break;
      case "thread/goal/get":
        // The real engine requires a confirmed absence of an active goal before pause.
        if (persistent) reply({ goal: null });
        else send({ id: f.id, error: { code: -32601, message: "Method not found" } });
        break;
      case "thread/backgroundTerminals/list": reply({ data: [], nextCursor: null }); break;
      case "turn/start": {
        if (persistent && (activeId || f.params?.effort !== "persistent")) {
          send({ id: f.id, error: { code: -32602, message: "Expected a new persistent turn" } });
          break;
        }
        const id = persistent ? "mobile-e2e-turn-" + ++sequence : "mobile-e2e-usage-limit-turn";
        const turn = { id, clientTurnId: f.params?.clientTurnId, items: [], status: "inProgress", error: null };
        reply({ turn });
        send({ method: "turn/started", params: { threadId, turn } });
        if (persistent) {
          activeId = id;
          break;
        }
        send({ method: "turn/completed", params: { threadId, turn: { ...turn, status: "failed", error: { message: "exceeded retry limit, last status: 429 Too Many Requests", codexErrorInfo: "usageLimitExceeded" } } } });
        break;
      }
      case "turn/interrupt": {
        if (!activeId || f.params?.turnId !== activeId) {
          send({ id: f.id, error: { code: -32602, message: "No matching active turn" } });
          break;
        }
        const turn = { id: activeId, items: [], status: "interrupted", error: null };
        activeId = undefined;
        reply({});
        send({ method: "turn/completed", params: { threadId, turn } });
        break;
      }
      default: if (f.id !== undefined) send({ id: f.id, error: { code: -32601, message: "Method not found" } });
    }
  });
}
