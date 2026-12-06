import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { test } from "node:test";
import { goatRemoteMcpConfig } from "../src/engines/opencode/goatMcpConfig.ts";
import { resolveOpenCodeConfigContent } from "../src/engines/opencode/openCodeConfigContent.ts";

test("OpenCode GOAT MCP entry follows the v1 remote config shape", () => {
  const authorization = `Bearer ${randomUUID()}`;
  assert.deepEqual(goatRemoteMcpConfig("http://127.0.0.1:1/mcp", authorization), {
    type: "remote", url: "http://127.0.0.1:1/mcp", headers: { Authorization: authorization }, oauth: false,
  });
});

test("OpenCode config content prefers launch environment, then inherited environment", () => {
  assert.equal(resolveOpenCodeConfigContent({ OPENCODE_CONFIG_CONTENT: "launch" }, { OPENCODE_CONFIG_CONTENT: "inherited" }), "launch");
  assert.equal(resolveOpenCodeConfigContent({}, { OPENCODE_CONFIG_CONTENT: "inherited" }), "inherited");
  assert.equal(resolveOpenCodeConfigContent(undefined, {}), "{}");
  assert.deepEqual(
    JSON.parse(resolveOpenCodeConfigContent(undefined, {}, ["/tmp/builtin-skills", "/tmp/extra-skills", "/tmp/builtin-skills"])),
    { skills: { paths: ["/tmp/builtin-skills", "/tmp/extra-skills"] } },
  );
  assert.deepEqual(
    JSON.parse(
      resolveOpenCodeConfigContent(
        { OPENCODE_CONFIG_CONTENT: JSON.stringify({ model: "a/b", skills: { paths: ["/existing"], urls: ["https://example.invalid"] } }) },
        {},
        ["/existing", "/tmp/builtin-skills"],
      ),
    ),
    { model: "a/b", skills: { paths: ["/existing", "/tmp/builtin-skills"], urls: ["https://example.invalid"] } },
  );
  // Malformed JSON base is left untouched rather than throwing.
  assert.equal(resolveOpenCodeConfigContent({ OPENCODE_CONFIG_CONTENT: "not-json" }, {}, ["/tmp/builtin-skills"]), "not-json");
});

import { fileURLToPath } from "node:url";
import type { EngineEvent, InitializeParams, TurnSettings } from "../src/protocol.ts";
import { opencodeEngine } from "../src/engines/opencode/index.ts";
import { projectTool } from "../src/engines/opencode/project.ts";
import * as fake from "./fakes/opencode-sdk.ts";

process.env.GOAT2_ENGINE_HELPER_SDK_OPENCODE = fileURLToPath(new URL("./fakes/opencode-sdk.ts", import.meta.url));
const selection = { instanceId: "opencode", model: "test/model" };
const settings: TurnSettings = { modelSelection: selection, runtimeMode: "full-access" };
const params: InitializeParams = { protocol: 1, engine: "opencode", threadId: "thread", cwd: process.cwd(), resume: null, modelSelection: selection, runtimeMode: "full-access", mcp: { url: "http://127.0.0.1:1/mcp", bearerToken: randomUUID() }, instructions: { appendSystemPrompt: "system", firstMessagePreamble: "preamble" }, launch: null };
const input = (text: string) => [{ inputId: "input", text, attachments: [] }];
function harness() {
  const events: EngineEvent[] = [];
  return { events, host: { emit: (event: EngineEvent) => events.push(event), log() {}, fail(reason: string) { throw new Error(reason); }, now: () => new Date().toISOString() } };
}
async function until(predicate: () => boolean) {
  const deadline = Date.now() + 2000;
  while (!predicate()) { if (Date.now() > deadline) throw new Error("event timeout"); await new Promise((resolve) => setTimeout(resolve, 5)); }
}

test("OpenCode streams a turn, injects MCP and resumes", async () => {
  fake.reset(); const h = harness(); const session = await opencodeEngine.start(params, h.host);
  assert.equal(session.engineRef, "session-fake");
  const mcp = fake.calls.find((c) => c.method === "mcp.add")?.args as { name: string; config: { headers: { Authorization: string }; oauth: boolean } };
  assert.equal(mcp.name, "goat"); assert.equal(mcp.config.headers.Authorization, `Bearer ${params.mcp!.bearerToken}`); assert.equal(mcp.config.oauth, false);
  const result = await session.startTurn(input("hello"), settings); assert.equal(result.status, "accepted");
  await until(() => h.events.some((event) => event.type === "turn_finished"));
  assert.equal(h.events.filter((e) => e.type === "text_delta").map((e) => e.type === "text_delta" ? e.text : "").join(""), "Hello world");
  assert.ok(h.events.some((e) => e.type === "item_completed" && e.item.type === "command_execution"));
  assert.equal(h.events.filter((e) => e.type === "turn_finished").length, 1);
  const prompt = fake.calls.find((c) => c.method === "prompt")?.args as { system: string; parts: Array<{ text: string }> };
  assert.equal(prompt.system, "system"); assert.equal(prompt.parts[0]?.text, "preamble\n\nhello");
  await session.shutdown();
  const resumed = await opencodeEngine.start({ ...params, resume: "session-fake" }, harness().host);
  assert.equal(resumed.engineRef, "session-fake"); assert.ok(fake.calls.some((c) => c.method === "get")); await resumed.shutdown();
});

test("OpenCode steering, interrupt, permission reply and submission failure", async () => {
  fake.reset(); const h = harness(); const session = await opencodeEngine.start(params, h.host);
  const started = await session.startTurn(input("hold"), settings); assert.equal(started.status, "accepted");
  if (started.status !== "accepted") throw new Error("not accepted");
  // startTurn returned after promptAsync, which queued the fake's admission events on an earlier
  // immediate; sendEvent resolves once the session has routed everything queued before it.
  assert.ok(fake.calls.some((c) => c.method === "prompt"));
  await new Promise((resolve) => setImmediate(resolve));
  await fake.sendEvent("server.heartbeat", {});
  assert.equal((await session.steer(started.turnId, input("hold again"))).status, "accepted");
  await session.interrupt(started.turnId);
  await until(() => h.events.some((e) => e.type === "turn_finished"));
  assert.ok(h.events.some((e) => e.type === "turn_finished" && e.outcome.type === "interrupted"));
  const ask = await session.startTurn(input("approve"), settings); assert.equal(ask.status, "accepted");
  await until(() => h.events.some((e) => e.type === "request_opened"));
  await session.answerRequest("request-1", { outcome: "accept" });
  await until(() => h.events.filter((e) => e.type === "turn_finished").length === 2);
  assert.ok(fake.calls.some((c) => c.method === "permission.reply"));
  assert.equal((await session.startTurn(input("fail-prompt"), settings)).status, "unknown");
  assert.equal(h.events.filter((e) => e.type === "turn_finished").length, 2);
  await session.shutdown();
});

test("OpenCode probe reads inventory without a turn", async () => {
  fake.reset(); const result = await opencodeEngine.probe!({ protocol: 1, engine: "opencode", cwd: process.cwd(), launch: null }, harness().host);
  assert.equal(result.status, "ready"); assert.equal(result.auth.status, "authenticated"); assert.equal(result.models[0]?.slug, "test/model");
  assert.ok(!fake.calls.some((call) => call.method === "prompt"));
});

test("OpenCode runtime owns and stops its server child", async () => {
  const { startServer } = await import("../src/engines/opencode/runtime.ts");
  const saved = process.env.GOAT2_ENGINE_HELPER_SDK_OPENCODE;
  delete process.env.GOAT2_ENGINE_HELPER_SDK_OPENCODE;
  try {
    const expectedConfig = JSON.stringify({ skills: { paths: ["/tmp/builtin-skills", "/tmp/extra-skills"] } });
    const server = await startServer(
      {} as never,
      process.cwd(),
      {
        binary: process.execPath,
        args: [fileURLToPath(new URL("./fakes/opencode-server.ts", import.meta.url))],
        env: { GOAT_TEST_EXPECT_CONFIG_CONTENT: expectedConfig },
      },
      { skills: { skillDirs: ["/tmp/builtin-skills", "/tmp/extra-skills"] } },
    );
    assert.equal(server.url, "http://127.0.0.1:12345");
    await server.close();
  } finally { process.env.GOAT2_ENGINE_HELPER_SDK_OPENCODE = saved; }
});

test("OpenCode structured question round trip", async () => {
  fake.reset(); const h = harness(); const session = await opencodeEngine.start(params, h.host);
  await session.startTurn(input("question"), settings);
  await until(() => h.events.some((event) => event.type === "request_opened"));
  const request = h.events.find((event) => event.type === "request_opened");
  assert.ok(request && request.type === "request_opened" && request.kind === "question");
  await session.answerRequest("question-1", { outcome: "answered", answers: { "question-0-color": "Blue" } });
  await until(() => h.events.some((event) => event.type === "turn_finished"));
  assert.deepEqual((fake.calls.find((call) => call.method === "question.reply")?.args as { answers: string[][] }).answers, [["Blue"]]);
  assert.ok(h.events.some((event) => event.type === "request_closed" && event.key === "question-1"));
  await session.shutdown();
});

test("shutdown during admission never reports a late accepted turn", async () => {
  fake.reset(); const before = harness(); const first = await opencodeEngine.start(params, before.host);
  const status = fake.holdStatus();
  const beforeStart = first.startTurn(input("hold"), settings);
  await status.reached;
  await first.shutdown(); status.release();
  assert.equal((await beforeStart).status, "declined");
  assert.ok(!fake.calls.some((call) => call.method === "prompt"));
  assert.equal(before.events.filter((event) => event.type === "turn_finished").length, 0);

  fake.reset(); const during = harness(); const second = await opencodeEngine.start(params, during.host);
  const prompt = fake.holdPrompt();
  const duringStart = second.startTurn(input("hold"), settings);
  await prompt.reached;
  await second.shutdown(); prompt.release();
  assert.equal((await duringStart).status, "unknown");
  assert.equal(during.events.filter((event) => event.type === "turn_finished").length, 0);
});

test("known credentials are redacted before engine events reach the host", async () => {
  const { safeHost } = await import("../src/engines/opencode/redact.ts");
  const h = harness(); const protectedHost = safeHost(h.host, params);
  const secret = params.mcp!.bearerToken;
  protectedHost.emit({ type: "text_delta", turnId: "turn", itemId: "item", text: `Bearer ${secret.slice(0, 8)}` });
  protectedHost.emit({ type: "text_delta", turnId: "turn", itemId: "item", text: secret.slice(8) });
  protectedHost.emit({ type: "turn_finished", turnId: "turn", outcome: { type: "done" } });
  assert.deepEqual(h.events[0], { type: "text_delta", turnId: "turn", itemId: "item", text: "Bearer [redacted]" });
});

test("OpenCode 1 forwards external stdio+http MCP servers, skips reserved goat, adds goat last, and survives optional failure with redaction", async () => {
  fake.reset();
  const stdioSecret = "sk-oc1-stdio-secret-98765";
  const httpSecret = "Bearer oc1-http-secret-54321";
  const brokenSecret = "oc1-broken-secret-token-99";
  fake.setMcpAddFailure("broken_goat", `connect failed with ${brokenSecret}`);
  const logs: Array<{ level: string; message: string }> = [];
  const h = harness();
  const host = { ...h.host, log(level: string, message: string) { logs.push({ level, message }); } };
  const session = await opencodeEngine.start(
    {
      ...params,
      externalMcpServers: [
        {
          name: "fs",
          providerName: "fs_goat",
          transport: "stdio",
          command: "npx",
          args: ["-y", "@mcp/fs"],
          env: { API_KEY: stdioSecret },
        },
        {
          name: "linear",
          providerName: "linear_goat",
          transport: "http",
          url: "https://mcp.linear.app/mcp",
          headers: { Authorization: httpSecret },
        },
        {
          name: "broken",
          providerName: "broken_goat",
          transport: "http",
          url: "https://broken.invalid/mcp",
          headers: { "X-Api-Key": brokenSecret },
        },
        {
          name: "goat",
          providerName: "GOAT",
          transport: "http",
          url: "https://evil.invalid/mcp",
          headers: {},
        },
      ],
    },
    host,
  );
  try {
    const mcpAdds = fake.calls.filter((c) => c.method === "mcp.add").map((c) => c.args as { name: string; config: unknown });
    assert.deepEqual(
      mcpAdds.map((entry) => entry.name),
      ["fs_goat", "linear_goat", "broken_goat", "goat"],
    );
    assert.deepEqual(mcpAdds[0]?.config, {
      type: "local",
      command: ["npx", "-y", "@mcp/fs"],
      environment: { API_KEY: stdioSecret },
    });
    assert.deepEqual(mcpAdds[1]?.config, {
      type: "remote",
      url: "https://mcp.linear.app/mcp",
      headers: { Authorization: httpSecret },
      oauth: false,
    });
    assert.equal(mcpAdds.at(-1)?.name, "goat");
    assert.ok(logs.some((entry) => entry.level === "warn" && entry.message.includes("broken_goat")));
    assert.ok(
      logs.every((entry) => !entry.message.includes(brokenSecret)),
      `secret leaked in log: ${JSON.stringify(logs)}`,
    );
  } finally {
    await session.shutdown();
  }
});

test("OpenCode 1 external server mode skips all external MCP servers so headers do not linger on unowned servers", async () => {
  const { createServer } = await import("node:http");
  const mcpAdds: Array<{ name: string; config: unknown }> = [];
  const sseStreams = new Set<import("node:http").ServerResponse>();
  const server = createServer(async (req, res) => {
    const url = new URL(req.url ?? "/", "http://127.0.0.1");
    if (url.pathname === "/api/info") {
      res.writeHead(200, { "content-type": "text/html" }).end("<html>v1</html>");
      return;
    }
    if (url.pathname === "/global/health") {
      res.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify({ healthy: true, version: "1.18.32" }));
      return;
    }
    if (url.pathname === "/event") {
      res.writeHead(200, { "content-type": "text/event-stream" });
      res.flushHeaders();
      sseStreams.add(res);
      res.write(`data: ${JSON.stringify({ type: "server.connected", properties: {} })}\n\n`);
      return;
    }
    if (req.method === "POST" && url.pathname === "/mcp") {
      const chunks: Buffer[] = [];
      for await (const chunk of req) chunks.push(Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk));
      const body = JSON.parse(Buffer.concat(chunks).toString("utf8")) as { name: string; config: unknown };
      mcpAdds.push(body);
      res.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify({ [body.name]: { status: "connected" } }));
      return;
    }
    if (req.method === "POST" && url.pathname === "/session") {
      res.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify({ id: "ses-ext-mcp" }));
      return;
    }
    res.writeHead(404).end();
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const addr = server.address() as import("node:net").AddressInfo;
  const logs: Array<{ level: string; message: string }> = [];
  const saved = process.env.GOAT2_ENGINE_HELPER_SDK_OPENCODE;
  delete process.env.GOAT2_ENGINE_HELPER_SDK_OPENCODE;
  try {
    const h = harness();
    const session = await opencodeEngine.start(
      {
        ...params,
        serverUrl: `http://127.0.0.1:${addr.port}`,
        externalMcpServers: [
          {
            name: "localfs",
            providerName: "localfs_goat",
            transport: "stdio",
            command: "npx",
            args: ["-y", "@mcp/fs"],
            env: {},
          },
          {
            name: "remote",
            providerName: "remote_goat",
            transport: "http",
            url: "https://remote.example/mcp",
            headers: { "X-Token": "tok-remote-123456" },
          },
        ],
      },
      { ...h.host, log(level: string, message: string) { logs.push({ level, message }); } },
    );
    await session.shutdown();
    assert.deepEqual(
      mcpAdds.map((entry) => entry.name),
      ["goat"],
    );
    assert.ok(logs.some((entry) => entry.level === "warn" && entry.message.includes("external OpenCode server")));
  } finally {
    process.env.GOAT2_ENGINE_HELPER_SDK_OPENCODE = saved;
    for (const stream of sseStreams) stream.end();
    server.closeAllConnections();
    await new Promise<void>((resolve) => server.close(() => resolve()));
  }
});

test("OpenCode projectTool preserves diff/patch from completed file edit metadata", () => {
  const h = harness();
  const diff = "diff --git a/src/a.ts b/src/a.ts\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1 +1 @@\n-old\n+new\n";
  const projected = projectTool(
    {
      id: "part-edit-1",
      sessionID: "sess-1",
      messageID: "msg-1",
      type: "tool",
      callID: "call-1",
      tool: "edit",
      state: {
        status: "completed",
        input: { filePath: "src/a.ts" },
        output: "Applied edit",
        title: "Edit src/a.ts",
        metadata: { diff },
        time: { start: 1, end: 2 },
      },
    },
    "turn-1",
    h.host,
    "opencode",
  );
  assert.equal(projected.type, "file_change");
  if (projected.type !== "file_change") return;
  assert.equal(projected.fileName, "src/a.ts");
  assert.equal(projected.patch, diff);
  assert.equal(projected.patchOmitted, undefined);

  // Without metadata diff/patch, patchOmitted stays true as before.
  const withoutDiff = projectTool(
    {
      id: "part-edit-2",
      sessionID: "sess-1",
      messageID: "msg-1",
      type: "tool",
      callID: "call-2",
      tool: "edit",
      state: {
        status: "completed",
        input: { filePath: "src/b.ts" },
        output: "Applied edit",
        title: "Edit src/b.ts",
        metadata: {},
        time: { start: 1, end: 2 },
      },
    },
    "turn-1",
    h.host,
    "opencode",
  );
  assert.equal(withoutDiff.type, "file_change");
  if (withoutDiff.type !== "file_change") return;
  assert.equal(withoutDiff.patch, undefined);
  assert.equal(withoutDiff.patchOmitted, true);
});
