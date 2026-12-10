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
const turnId = "mobile-e2e-usage-limit-turn";
const send = (frame: unknown) => process.stdout.write(JSON.stringify(frame) + "\n");
const model = { id: "gpt-6-luna", model: "gpt-6-luna", displayName: "GPT-6 Luna", description: "", hidden: false, isDefault: true, defaultReasoningEffort: "medium", supportedReasoningEfforts: [{ reasoningEffort: "medium", description: "" }] };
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
      case "thread/start": reply(thread); break;
      case "thread/goal/get": send({ id: f.id, error: { code: -32601, message: "Method not found" } }); break;
      case "thread/backgroundTerminals/list": reply({ data: [], nextCursor: null }); break;
      case "turn/start": {
        const turn = { id: turnId, items: [], status: "inProgress", error: null };
        reply({ turn });
        send({ method: "turn/started", params: { threadId, turn } });
        send({ method: "turn/completed", params: { threadId, turn: { ...turn, status: "failed", error: { message: "exceeded retry limit, last status: 429 Too Many Requests", codexErrorInfo: "usageLimitExceeded" } } } });
        break;
      }
      default: if (f.id !== undefined) send({ id: f.id, error: { code: -32601, message: "Method not found" } });
    }
  });
}
