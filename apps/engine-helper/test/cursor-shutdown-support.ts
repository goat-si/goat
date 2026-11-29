import assert from "node:assert/strict";
import { test } from "node:test";
import { createServer, type ServerResponse } from "node:http";
import { fileURLToPath } from "node:url";

// One Cursor session per helper process: each shutdown race lives in its own file (own process).
export async function catalogServer(hold: boolean) {
  const held: ServerResponse[] = [];
  let reached!: () => void;
  const modelsRequested = new Promise<void>((resolve) => { reached = resolve; });
  const server = createServer((req, res) => {
    res.setHeader("content-type", "application/json");
    if (req.url === "/v1/models") { reached(); if (hold) { held.push(res); return; } res.end(JSON.stringify({ items: [] })); return; }
    res.end(JSON.stringify({ apiKeyName: "" }));
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  assert.ok(address && typeof address !== "string");
  return {
    url: "http://127.0.0.1:" + address.port, modelsRequested,
    release: () => { for (const res of held) if (!res.writableEnded) res.end(JSON.stringify({ items: [] })); },
    close: async () => { for (const res of held) if (!res.writableEnded) res.end("{}"); server.closeAllConnections(); await new Promise<void>((resolve) => server.close(() => resolve())); },
  };
}

export async function openSession(backend: string, resume: string | null) {
  const fake = fileURLToPath(new URL("./fakes/cursor-sdk.ts", import.meta.url));
  process.env.GOAT2_ENGINE_HELPER_SDK_CURSOR = fake;
  process.env.GOAT_TEST_NO_MCP = "1";
  const { cursorEngine } = await import("../src/engines/cursor/index.ts");
  const fakeModule = await import(fake);
  const events: unknown[] = [];
  const host = { emit: (event: unknown) => events.push(event), fail: () => {}, log: () => {}, now: () => "2026-01-01T00:00:00Z" };
  const modelSelection = { instanceId: "cursor", model: "test-model" };
  const session = await cursorEngine.start({ protocol: 1, engine: "cursor", threadId: "t", cwd: "/tmp", resume, modelSelection, runtimeMode: "full-access", mcp: null, instructions: null,
    launch: { env: { CURSOR_BACKEND_URL: backend, CURSOR_API_KEY: "fake-key" } } } as never, host as never);
  const startTurn = (text: string) => session.startTurn([{ inputId: "i", text, attachments: [] }], { modelSelection, runtimeMode: "full-access" } as never);
  return { session, startTurn, events, fake: fakeModule, assert, test };
}
