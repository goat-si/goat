// discipline-allow: test-bloat-ratio The agent of the real-host GOAT Apps suite. What it exercises is the MCP server of crates/goat2-host.
// An ACP agent for the GOAT Apps suite. A prompt names the GOAT tools it calls, as base64 JSON, and it answers with what the host
// said. The calls take the way of any agent: over the MCP server and the token that the host gave this session.
import { randomUUID } from "node:crypto";
import { createInterface } from "node:readline";
import { callGoatTool, promptText } from "../../../../scripts/lib/mobile-e2e/replay-acp-agent.ts";

type Servers = Parameters<typeof callGoatTool>[0];
const MODEL = "replay-dev";
const sessions = new Map<string, Servers>();
const write = (message: object) => process.stdout.write(JSON.stringify({ jsonrpc: "2.0", ...message }) + "\n");
const models = { currentModelId: MODEL, availableModels: [{ modelId: MODEL, name: "Tool calls (dev)" }] };
const modes = { currentModeId: "code", availableModes: [{ id: "code", name: "Code" }] };

async function run(sessionId: string, text: string) {
  const say = (words: string) => write({ method: "session/update", params: { sessionId, update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text: words } } } });
  const asked = [...text.matchAll(/E2E_CALLS ([A-Za-z0-9+/=]+) END/g)].at(-1)?.[1];
  if (!asked) return say("Nothing to call.");
  const { calls } = JSON.parse(Buffer.from(asked, "base64").toString("utf8")) as { calls: Array<{ path: string; args?: unknown; beside?: true }> };
  const sent: Promise<void>[] = [];
  for (const [n, call] of calls.entries()) {
    if (!call.beside) await Promise.all(sent.splice(0));
    sent.push(callGoatTool(sessions.get(sessionId) ?? [], "goat_call", { path: call.path, args: call.args ?? {} })
      .then(result => ({ ok: true, text: JSON.stringify(result) }), (error: unknown) => ({ ok: false, text: String(error) }))
      .then(answer => { say("E2E_ANSWER " + Buffer.from(JSON.stringify({ id: randomUUID(), n, path: call.path, ...answer })).toString("base64") + " END\n"); }));
  }
  await Promise.all(sent);
}

createInterface({ input: process.stdin }).on("line", line => {
  const { id, method, params = {} } = JSON.parse(line) as { id?: unknown; method?: string; params?: Record<string, any> };
  if (method === undefined) return;
  const sessionId = String(params.sessionId ?? "e2e-" + process.pid + "-" + (sessions.size + 1));
  if (method.startsWith("session/") && params.mcpServers) sessions.set(sessionId, params.mcpServers);
  if (method === "initialize") {
    write({ id, result: {
      protocolVersion: 1, authMethods: [], agentInfo: { name: "goat2-tool-calls", version: "1.0.0" },
      agentCapabilities: { loadSession: true, promptCapabilities: { embeddedContext: true }, mcpCapabilities: { http: false }, sessionCapabilities: { resume: {} } },
    } });
  } else if (method === "session/prompt") {
    run(sessionId, promptText(params)).then(() => write({ id, result: { stopReason: "end_turn" } }), (error: unknown) => write({ id, error: { code: -32603, message: String(error) } }));
  } else if (method === "session/new") write({ id, result: { sessionId, models, modes } });
  else if (id !== undefined) write({ id, result: method.startsWith("session/") ? { models, modes } : {} });
}).on("close", () => process.exit(0));
