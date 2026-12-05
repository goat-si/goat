import assert from "node:assert/strict";
import { createServer, type IncomingMessage, type ServerResponse } from "node:http";
import type { AddressInfo } from "node:net";
import { test } from "node:test";
import type { EngineEvent, GenerateTextParams, InitializeParams, ProbeParams } from "../src/protocol.ts";
import { opencodeEngine } from "../src/engines/opencode/index.ts";
import { basicAuthHeader } from "../src/engines/opencode/runtime.ts";
import { startOpenCode2Runtime } from "../src/engines/opencode2/runtime.ts";

const MISSING_BINARY = {
  binary: "/definitely-missing-opencode-binary",
  args: ["--must-not-run"],
  env: {
    GOAT2_ENGINE_HELPER_SDK_OPENCODE: "",
    GOAT2_ENGINE_HELPER_SDK_OPENCODE2: "",
    OPENCODE_SERVER_PASSWORD: "inherited-v1-must-not-be-used",
    OPENCODE_PASSWORD: "inherited-v2-must-not-be-used",
  },
};

function makeHarness() {
  const events: EngineEvent[] = [];
  const logs: Array<{ level: string; message: string }> = [];
  const fails: string[] = [];
  return {
    events,
    logs,
    fails,
    host: {
      emit: (event: EngineEvent) => events.push(event),
      log: (level: string, message: string) => logs.push({ level, message }),
      fail: (reason: string) => fails.push(reason),
      now: () => "2026-11-30T12:00:00.000Z",
    },
  };
}

async function readBody(req: IncomingMessage): Promise<string> {
  const chunks: Buffer[] = [];
  for await (const chunk of req) chunks.push(Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk));
  return Buffer.concat(chunks).toString("utf8");
}

async function listen(handler: (req: IncomingMessage, res: ServerResponse) => void) {
  const server = createServer(handler);
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address() as AddressInfo;
  return {
    url: `http://127.0.0.1:${port}`,
    close: () =>
      new Promise<void>((resolve) => {
        server.closeAllConnections();
        server.close(() => resolve());
      }),
  };
}

test("OpenCode v1 external server mode: probe, auth, session redaction, and non-destructive shutdown", async () => {
  const password = "v1-ext-secret-password-8899";
  const expectedAuth = basicAuthHeader(password);
  const basicToken = Buffer.from(`opencode:${password}`, "utf8").toString("base64");
  const seenAuth: Array<string | undefined> = [];
  const seenPaths: string[] = [];
  const sseStreams = new Set<ServerResponse>();
  let sseAborted = 0;

  const mock = await listen(async (req, res) => {
    const url = new URL(req.url ?? "/", "http://127.0.0.1");
    seenPaths.push(`${req.method} ${url.pathname}`);
    seenAuth.push(req.headers.authorization);
    if (req.headers.authorization !== expectedAuth) {
      res.writeHead(401, { "content-type": "application/json" }).end(JSON.stringify({ error: "unauthorized" }));
      return;
    }
    if (url.pathname === "/api/info") {
      // OpenCode 1.x returns HTML for v2's /api/info, causing selector to probe /global/health.
      res.writeHead(200, { "content-type": "text/html" }).end("<html>opencode 1.x</html>");
      return;
    }
    if (url.pathname === "/global/health") {
      res.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify({ healthy: true, version: "1.18.32" }));
      return;
    }
    if (url.pathname === "/provider") {
      res.writeHead(200, { "content-type": "application/json" }).end(
        JSON.stringify({
          all: [
            {
              id: "openai",
              name: "OpenAI",
              models: {
                "gpt-5": { id: "gpt-5", name: "GPT-5", variants: {} },
              },
            },
          ],
          connected: ["openai"],
          default: { openai: "gpt-5" },
        }),
      );
      return;
    }
    if (url.pathname === "/event") {
      res.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-cache" });
      res.flushHeaders();
      sseStreams.add(res);
      req.on("close", () => {
        sseStreams.delete(res);
        sseAborted += 1;
      });
      res.write(`data: ${JSON.stringify({ type: "server.connected", properties: {} })}\n\n`);
      return;
    }
    if (req.method === "POST" && url.pathname === "/session") {
      await readBody(req);
      res.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify({ id: "ses-ext-v1" }));
      return;
    }
    if (req.method === "GET" && url.pathname === "/session/status") {
      res.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify({}));
      return;
    }
    if (req.method === "POST" && url.pathname === "/session/ses-ext-v1/prompt_async") {
      const body = JSON.parse(await readBody(req)) as { messageID?: string };
      const msgId = body.messageID ?? "msg-u1";
      res.writeHead(204).end();
      const send = (payload: unknown) => {
        for (const stream of sseStreams) stream.write(`data: ${JSON.stringify(payload)}\n\n`);
      };
      setTimeout(() => {
        send({
          type: "message.updated",
          properties: {
            sessionID: "ses-ext-v1",
            info: { id: msgId, sessionID: "ses-ext-v1", role: "user", time: {} },
          },
        });
        send({
          type: "message.updated",
          properties: {
            sessionID: "ses-ext-v1",
            info: { id: "msg-a1", sessionID: "ses-ext-v1", role: "assistant", parentID: msgId, time: {} },
          },
        });
        send({
          type: "message.part.updated",
          properties: {
            sessionID: "ses-ext-v1",
            part: {
              id: "part-1",
              sessionID: "ses-ext-v1",
              messageID: "msg-a1",
              type: "text",
              text: `Leak raw=${password} basic=${basicToken}`,
            },
          },
        });
        send({
          type: "message.part.delta",
          properties: {
            sessionID: "ses-ext-v1",
            messageID: "msg-a1",
            partID: "part-1",
            field: "text",
            delta: ` tail=${password}`,
          },
        });
        send({
          type: "message.updated",
          properties: {
            sessionID: "ses-ext-v1",
            info: { id: "msg-a1", sessionID: "ses-ext-v1", role: "assistant", parentID: msgId, time: { completed: 2 } },
          },
        });
        send({ type: "session.idle", properties: { sessionID: "ses-ext-v1" } });
      }, 20);
      return;
    }
    if (req.method === "GET" && url.pathname === "/session/ses-ext-v1/message") {
      res.writeHead(200, { "content-type": "application/json" }).end(
        JSON.stringify([
          {
            info: { id: "msg-a1", sessionID: "ses-ext-v1", role: "assistant" },
            parts: [
              {
                id: "part-1",
                sessionID: "ses-ext-v1",
                messageID: "msg-a1",
                type: "text",
                text: `Leak raw=${password} basic=${basicToken}`,
              },
            ],
          },
        ]),
      );
      return;
    }
    if (req.method === "GET" && url.pathname === "/session/ses-ext-v1/todo") {
      res.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify([]));
      return;
    }
    if (req.method === "POST" && url.pathname === "/session/ses-ext-v1/message") {
      await readBody(req);
      res.writeHead(200, { "content-type": "application/json" }).end(
        JSON.stringify({
          info: { id: "msg-gen-1", sessionID: "ses-ext-v1", role: "assistant" },
          parts: [{ type: "text", text: '{"title":"External v1"}' }],
        }),
      );
      return;
    }
    if (req.method === "DELETE" && url.pathname === "/session/ses-ext-v1") {
      res.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify(true));
      return;
    }
    res.writeHead(404).end();
  });

  try {
    // 1. Probe succeeds without local binary and sends Basic auth header.
    const probeParams: ProbeParams = {
      protocol: 1,
      engine: "opencode",
      cwd: process.cwd(),
      launch: MISSING_BINARY,
      serverUrl: mock.url,
      serverPassword: password,
    };
    const probe = await opencodeEngine.probe!(probeParams, makeHarness().host);
    assert.equal(probe.installed, true);
    assert.equal(probe.version, "1.18.32");
    assert.equal(probe.status, "ready");
    assert.equal(probe.auth.status, "authenticated");
    assert.equal(probe.models[0]?.slug, "openai/gpt-5");
    assert.ok(seenAuth.length >= 2);
    assert.ok(seenAuth.every((header) => header === expectedAuth));

    // 2. Wrong password returns unauthenticated error without leaking password.
    const badProbe = await opencodeEngine.probe!(
      { ...probeParams, serverPassword: "wrong-secret-password-999" },
      makeHarness().host,
    );
    assert.equal(badProbe.installed, true);
    assert.equal(badProbe.status, "error");
    assert.equal(badProbe.auth.status, "unauthenticated");
    assert.ok(!badProbe.message?.includes("wrong-secret-password-999"));

    // 3. Session connects to external server, redacts both raw password & Basic token, and shutdown leaves server alive.
    const h = makeHarness();
    const initParams: InitializeParams = {
      protocol: 1,
      engine: "opencode",
      threadId: "thr-ext-v1",
      cwd: process.cwd(),
      resume: null,
      modelSelection: { instanceId: "opencode", model: "openai/gpt-5" },
      runtimeMode: "full-access",
      mcp: null,
      instructions: null,
      launch: MISSING_BINARY,
      serverUrl: mock.url,
      serverPassword: password,
    };
    const session = await opencodeEngine.start(initParams, h.host);
    assert.equal(session.engineRef, "ses-ext-v1");
    const started = await session.startTurn(
      [{ inputId: "in-1", text: "hi", attachments: [] }],
      { modelSelection: initParams.modelSelection, runtimeMode: "full-access" },
    );
    assert.equal(started.status, "accepted");
    const deadline = Date.now() + 3_000;
    while (!h.events.some((e) => e.type === "turn_finished")) {
      if (Date.now() > deadline) throw new Error("v1 external turn timeout");
      await new Promise((r) => setTimeout(r, 10));
    }
    const serialized = JSON.stringify(h.events);
    assert.ok(!serialized.includes(password), `raw password leaked: ${serialized}`);
    assert.ok(!serialized.includes(basicToken), `Basic auth token leaked: ${serialized}`);
    assert.ok(serialized.includes("[redacted]"), `expected redaction marker: ${serialized}`);

    await session.shutdown();
    // External server must still be alive and responsive after session shutdown.
    const stillUp = await fetch(`${mock.url}/global/health`, { headers: { Authorization: expectedAuth } });
    assert.equal(stillUp.status, 200);
    assert.ok(sseAborted >= 0);

    // 4. generateText works in external v1 mode.
    const genParams: GenerateTextParams = {
      protocol: 1,
      engine: "opencode",
      model: "openai/gpt-5",
      reasoningEffort: null,
      prompt: "Return JSON",
      outputSchema: { type: "object" },
      cwd: process.cwd(),
      timeoutMs: 10_000,
      launch: MISSING_BINARY,
      serverUrl: mock.url,
      serverPassword: password,
    };
    const generated = await opencodeEngine.generateText!(genParams, makeHarness().host, new AbortController().signal);
    assert.deepEqual(generated.value, { title: "External v1" });
    assert.ok(!seenPaths.some((p) => p.includes("shutdown")));
  } finally {
    await mock.close();
  }
});

test("OpenCode v2 external server mode: probe, optional auth, session redaction, and non-destructive close", async () => {
  const password = "v2-ext-secret-password-7766";
  const expectedAuth = basicAuthHeader(password);
  const basicToken = Buffer.from(`opencode:${password}`, "utf8").toString("base64");
  let requireAuth = true;
  const seenAuth: Array<string | undefined> = [];
  const goatEntryWrites: string[] = [];
  const sseStreams = new Set<ServerResponse>();
  let eventSeq = 0;

  const sendV2Event = (type: string, data: unknown) => {
    eventSeq += 1;
    const frame = JSON.stringify({ id: `evt-${eventSeq}`, type, data });
    for (const stream of sseStreams) stream.write(`data: ${frame}\n\n`);
  };

  const mock = await listen(async (req, res) => {
    const url = new URL(req.url ?? "/", "http://127.0.0.1");
    seenAuth.push(req.headers.authorization);
    if (requireAuth && req.headers.authorization !== expectedAuth) {
      res.writeHead(401, { "content-type": "application/json" }).end(JSON.stringify({ error: "unauthorized" }));
      return;
    }
    if (url.pathname === "/api/info") {
      res.writeHead(200, { "content-type": "application/json" }).end(
        JSON.stringify({ version: "2.3.4", pid: 4242, urls: [], paths: { tmp: "/tmp" } }),
      );
      return;
    }
    if (url.pathname === "/api/event") {
      res.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-cache" });
      res.flushHeaders();
      sseStreams.add(res);
      req.on("close", () => sseStreams.delete(res));
      return;
    }
    if (url.pathname === "/api/model") {
      res.writeHead(200, { "content-type": "application/json" }).end(
        JSON.stringify({
          data: [
            {
              providerID: "anthropic",
              id: "claude-sonnet-4-6",
              name: "Claude Sonnet 4.6",
              variants: [],
              time: { released: 1_700_000_000_000 },
              cost: [{ input: 3, output: 15 }],
              status: "active",
            },
          ],
          cursor: {},
        }),
      );
      return;
    }
    if (url.pathname === "/api/provider") {
      res.writeHead(200, { "content-type": "application/json" }).end(
        JSON.stringify({
          data: [{ id: "anthropic", name: "Anthropic" }],
          cursor: {},
        }),
      );
      return;
    }
    if (url.pathname === "/api/experimental/usage") {
      res.writeHead(404).end();
      return;
    }
    if (req.method === "POST" && url.pathname === "/api/session") {
      await readBody(req);
      const now = Date.now();
      res.writeHead(200, { "content-type": "application/json" }).end(
        JSON.stringify({
          data: {
            id: "ses_ext_v2",
            projectID: "proj_ext",
            title: "External",
            cost: 0,
            tokens: { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } },
            time: { created: now, updated: now },
            location: { directory: process.cwd() },
            model: { providerID: "anthropic", modelID: "claude-sonnet-4-6" },
          },
        }),
      );
      return;
    }
    if (req.method === "GET" && url.pathname === "/api/session/active") {
      res.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify({ data: {} }));
      return;
    }
    if (
      (req.method === "POST" && url.pathname === "/api/session/ses_ext_v2/model") ||
      (req.method === "PATCH" && url.pathname === "/api/session/ses_ext_v2")
    ) {
      await readBody(req);
      res.writeHead(204).end();
      return;
    }
    if (req.method === "POST" && url.pathname === "/api/session/ses_ext_v2/prompt") {
      const body = JSON.parse(await readBody(req)) as { id?: string; text?: string };
      const msgId = body.id ?? "msg_u1";
      res.writeHead(200, { "content-type": "application/json" }).end(
        JSON.stringify({
          data: {
            id: msgId,
            sessionID: "ses_ext_v2",
            type: "user",
            delivery: "queue",
            payload: { text: body.text ?? "" },
            time: { created: Date.now() },
          },
        }),
      );
      const isGen = body.text === "Return JSON";
      const replyText = isGen
        ? '{"title":"External v2"}'
        : `Echo raw=${password} basic=${basicToken}`;
      setTimeout(() => {
        if (!isGen) {
          sendV2Event("session.user.message.created", {
            sessionID: "ses_ext_v2",
            message: {
              id: msgId,
              role: "user",
              text: body.text ?? "",
              parts: [],
              time: { created: Date.now() },
            },
          });
        }
        sendV2Event("session.execution.started", { sessionID: "ses_ext_v2" });
        sendV2Event("session.text.delta", {
          sessionID: "ses_ext_v2",
          assistantMessageID: "msg_asst_1",
          ordinal: 0,
          delta: replyText,
        });
        sendV2Event("session.text.ended", {
          sessionID: "ses_ext_v2",
          assistantMessageID: "msg_asst_1",
          ordinal: 0,
          text: replyText,
        });
        sendV2Event("session.execution.succeeded", { sessionID: "ses_ext_v2" });
      }, 15);
      return;
    }
    if (req.method === "POST" && url.pathname === "/api/session/ses_ext_v2/interrupt") {
      res.writeHead(204).end();
      return;
    }
    if (req.method === "DELETE" && url.pathname === "/api/session/ses_ext_v2") {
      res.writeHead(204).end();
      return;
    }
    if (req.method === "PUT" && url.pathname === "/api/experimental/session/ses_ext_v2/instructions/entries/goat") {
      goatEntryWrites.push((JSON.parse(await readBody(req)) as { value: string }).value);
      res.writeHead(204).end();
      return;
    }
    res.writeHead(404).end();
  });

  try {
    // 1. Probe discovers v2 via /api/info without any local binary and sends Basic auth.
    const probeParams: ProbeParams = {
      protocol: 1,
      engine: "opencode",
      cwd: process.cwd(),
      launch: MISSING_BINARY,
      serverUrl: mock.url,
      serverPassword: password,
    };
    const probe = await opencodeEngine.probe!(probeParams, makeHarness().host);
    assert.equal(probe.installed, true);
    assert.equal(probe.version, "2.3.4");
    assert.equal(probe.status, "ready");
    assert.equal(probe.auth.status, "authenticated");
    assert.equal(probe.models[0]?.slug, "anthropic/claude-sonnet-4-6");
    assert.ok(seenAuth.every((header) => header === expectedAuth));

    // 2. Wrong password returns unauthenticated error without leaking secret.
    const badProbe = await opencodeEngine.probe!(
      { ...probeParams, serverPassword: "bad-v2-password-12345" },
      makeHarness().host,
    );
    assert.equal(badProbe.installed, true);
    assert.equal(badProbe.status, "error");
    assert.equal(badProbe.auth.status, "unauthenticated");
    assert.ok(!badProbe.message?.includes("bad-v2-password-12345"));

    // 3. Session redacts both raw serverPassword and base64 Basic token; shutdown leaves server alive.
    const h = makeHarness();
    const initParams: InitializeParams = {
      protocol: 1,
      engine: "opencode",
      threadId: "thr-ext-v2",
      cwd: process.cwd(),
      resume: null,
      modelSelection: { instanceId: "opencode", model: "anthropic/claude-sonnet-4-6" },
      runtimeMode: "full-access",
      mcp: null,
      instructions: null,
      launch: MISSING_BINARY,
      serverUrl: mock.url,
      serverPassword: password,
    };
    const session = await opencodeEngine.start(initParams, h.host);
    assert.equal(session.engineRef, "ses_ext_v2");
    // P0-01.8 (review R1 P2-1): the session overwrites the external server's goat entry at start ("" without instructions).
    assert.deepEqual(goatEntryWrites, [""]);
    const started = await session.startTurn(
      [{ inputId: "in-2", text: "hello", attachments: [] }],
      { modelSelection: initParams.modelSelection, runtimeMode: "full-access" },
    );
    assert.equal(started.status, "accepted");
    const deadline = Date.now() + 3_000;
    while (!h.events.some((e) => e.type === "turn_finished")) {
      if (Date.now() > deadline) throw new Error("v2 external turn timeout");
      await new Promise((r) => setTimeout(r, 10));
    }
    const serialized = JSON.stringify(h.events);
    assert.ok(!serialized.includes(password), `raw password leaked: ${serialized}`);
    assert.ok(!serialized.includes(basicToken), `Basic auth token leaked: ${serialized}`);
    assert.ok(serialized.includes("[redacted]"), `expected redaction marker: ${serialized}`);

    await session.shutdown();
    const stillUp = await fetch(`${mock.url}/api/info`, { headers: { Authorization: expectedAuth } });
    assert.equal(stillUp.status, 200);

    // 4. generateText works against external v2 server.
    const generated = await opencodeEngine.generateText!(
      {
        protocol: 1,
        engine: "opencode",
        model: "anthropic/claude-sonnet-4-6",
        reasoningEffort: null,
        prompt: "Return JSON",
        outputSchema: { type: "object" },
        cwd: process.cwd(),
        timeoutMs: 10_000,
        launch: MISSING_BINARY,
        serverUrl: mock.url,
        serverPassword: password,
      },
      makeHarness().host,
      new AbortController().signal,
    );
    assert.deepEqual(generated.value, { title: "External v2" });

    // 5. External v2 server without serverPassword omits Authorization header and never inherits env password.
    requireAuth = false;
    seenAuth.length = 0;
    const noAuthRuntime = await startOpenCode2Runtime({
      cwd: process.cwd(),
      launch: MISSING_BINARY,
      serverUrl: mock.url,
    });
    assert.equal(noAuthRuntime.version, "2.3.4");
    assert.deepEqual(noAuthRuntime.redactionSecrets, []);
    assert.ok(seenAuth.every((header) => header === undefined), `expected no Authorization header, got ${JSON.stringify(seenAuth)}`);
    await noAuthRuntime.close();
  } finally {
    await mock.close();
  }
});
