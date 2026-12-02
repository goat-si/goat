import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import type { EngineHost } from "../src/engine.ts";
import type { EngineEvent, ExternalMcpServer, InitializeParams, LogLevel } from "../src/protocol.ts";
import { createSafeHost, MIN_REDACTABLE_SECRET_LEN, redactableExternalMcpSecrets } from "../src/redact.ts";
import { safeHost as openCodeSafeHost } from "../src/engines/opencode/redact.ts";
import { museEngine } from "../src/engines/muse/index.ts";
import {
  clampPercent,
  isRecord,
  MAX_USAGE_BODY_BYTES,
  readBoundedJson,
  unavailableUsageSnapshot,
} from "../src/usageLimitsCommon.ts";
import { readCursorUsageLimits } from "../src/engines/cursor/usageLimits.ts";
import { readOpenCodeGoUsageLimits } from "../src/engines/opencode/usageLimits.ts";
import { readOpenCode2ServerUsageLimits } from "../src/engines/opencode2/usageLimits.ts";
import * as museFixture from "./fakes/muse-sdk.ts";

const museFixturePath = fileURLToPath(new URL("./fakes/muse-sdk.ts", import.meta.url));

function makeHarness() {
  const events: EngineEvent[] = [];
  const logs: Array<{ level: LogLevel; message: string }> = [];
  const failures: string[] = [];
  const host: EngineHost = {
    emit: (event) => events.push(event),
    log: (level, message) => logs.push({ level, message }),
    fail: (reason) => failures.push(reason),
    now: () => "2026-11-30T00:00:00.000Z",
  };
  return { host, events, logs, failures };
}

function makeInitParams(overrides: Partial<InitializeParams> = {}): InitializeParams {
  return {
    protocol: 1,
    engine: "opencode",
    threadId: "thread-1",
    cwd: "/tmp",
    resume: null,
    modelSelection: { instanceId: "opencode", model: "test/model" },
    runtimeMode: "full-access",
    mcp: { url: "http://127.0.0.1:9/mcp", bearerToken: "mcp-bearer-secret-01" },
    instructions: null,
    launch: { env: {} },
    ...overrides,
  };
}

test("createSafeHost sorts secrets longest-first to prevent substring poisoning", () => {
  const h = makeHarness();
  const safe = createSafeHost(h.host, {
    env: {},
    extraSecrets: ["secret-prefix", "secret-prefix-extended-9999"],
  });

  safe.emit({
    type: "text_delta",
    turnId: "t1",
    itemId: "i1",
    text: "value=secret-prefix-extended-9999 and short=secret-prefix",
  });
  safe.emit({ type: "turn_finished", turnId: "t1", outcome: { type: "done" } });

  const joined = h.events
    .filter((e): e is Extract<EngineEvent, { type: "text_delta" }> => e.type === "text_delta")
    .map((e) => e.text)
    .join("");
  assert.equal(joined, "value=[redacted] and short=[redacted]");
  assert.doesNotMatch(joined, /extended-9999/);
});

test("createSafeHost enforces safe >= 8 min length for generic env/extra secrets while always redacting mcp.bearerToken", () => {
  const h = makeHarness();
  const safe = createSafeHost(h.host, {
    env: {
      SHORT_TOKEN: "a",
      TINY_API_KEY: "1",
      SEVEN_SECRET: "1234567",
      REAL_API_KEY: "real-secret-key-8888",
    },
    params: makeInitParams({
      mcp: { url: "http://127.0.0.1:9/mcp", bearerToken: "dummy" },
      launch: { env: { LAUNCH_SHORT_TOKEN: "e", LAUNCH_LONG_SECRET: "launch-secret-7777" } },
    }),
    extraSecrets: ["x", "short77"],
  });

  safe.emit({
    type: "text_delta",
    turnId: "t1",
    itemId: "i1",
    text: "banana 1 1234567 x short77 dummy real-secret-key-8888 launch-secret-7777",
  });
  safe.emit({ type: "turn_finished", turnId: "t1", outcome: { type: "done" } });

  const joined = h.events
    .filter((e): e is Extract<EngineEvent, { type: "text_delta" }> => e.type === "text_delta")
    .map((e) => e.text)
    .join("");
  assert.equal(joined, "banana 1 1234567 x short77 [redacted] [redacted] [redacted]");
  assert.equal(MIN_REDACTABLE_SECRET_LEN, 8);
});

test("createSafeHost strips case-insensitive Bearer tokens including across chunk boundaries", () => {
  const h = makeHarness();
  const safe = createSafeHost(h.host, { env: {} });

  safe.emit({ type: "text_delta", turnId: "t1", itemId: "i1", text: "Header: Bear" });
  safe.emit({ type: "text_delta", turnId: "t1", itemId: "i1", text: "er unconfigured_jwt_12345 " });
  safe.emit({ type: "text_delta", turnId: "t1", itemId: "i1", text: 'json={"auth":"bearer lower_tok_678"} ' });
  safe.emit({ type: "text_delta", turnId: "t1", itemId: "i1", text: "BEARER upper_tok_999" });
  safe.emit({ type: "turn_finished", turnId: "t1", outcome: { type: "done" } });

  const joined = h.events
    .filter((e): e is Extract<EngineEvent, { type: "text_delta" }> => e.type === "text_delta")
    .map((e) => e.text)
    .join("");
  assert.equal(joined, 'Header: Bearer [redacted] json={"auth":"Bearer [redacted]"} Bearer [redacted]');
  assert.doesNotMatch(joined, /unconfigured_jwt_12345|lower_tok_678|upper_tok_999/);
});

test("createSafeHost redacts oversized >256-char streaming Bearer JWTs across chunks in O(1) memory without leaking tail bytes", () => {
  const jwtHeader = "eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCIsImtpZCI6ImtleS0yMDI2In0";
  const jwtPayload = `eyJzdWIiOiJ1c2VyLTEyMzQ1Njc4OTAiLCJzY29wZSI6ImFkbWluOnJlYWQ6d3JpdGUiLCJleHAiOjE5OTk5OTk5OTksInBhZCI6Ii${"A".repeat(260)}In0`;
  const jwtSignature = `SIG_${"S".repeat(180)}_TAIL_LEAK_MARKER`;
  const jwt = `${jwtHeader}.${jwtPayload}.${jwtSignature}`;
  assert.ok(jwt.length > 500, `expected >500-char JWT, got ${jwt.length}`);

  // Case 1: orderedSecrets = [] (keep = 0), space-delimited AND quote-delimited JSON
  {
    const h = makeHarness();
    const safe = createSafeHost(h.host, { env: {} });
    const full = `Authorization: Bearer ${jwt} resumed-after-space {"auth":"Bearer ${jwt}"} resumed-after-quote`;
    for (let i = 0; i < full.length; i += 47) {
      safe.emit({ type: "text_delta", turnId: "t1", itemId: "i1", text: full.slice(i, i + 47) });
    }
    safe.emit({ type: "turn_finished", turnId: "t1", outcome: { type: "done" } });

    const joined = h.events
      .filter((e): e is Extract<EngineEvent, { type: "text_delta" }> => e.type === "text_delta")
      .map((e) => e.text)
      .join("");
    assert.equal(
      joined,
      'Authorization: Bearer [redacted] resumed-after-space {"auth":"Bearer [redacted]"} resumed-after-quote',
    );
    assert.doesNotMatch(joined, /TAIL_LEAK_MARKER|eyJhbGci|eyJzdWI|SIG_/);
  }

  // Case 2: keep > 0 (43-char secret password), JWT followed by split password secret + normal text
  {
    const password43 = "super-secret-password-of-43-characters-1234";
    assert.equal(password43.length, 43);
    const h = makeHarness();
    const safe = createSafeHost(h.host, { env: {}, extraSecrets: [password43] });
    const full = `Header: Bearer ${jwt} next=${password43} done!`;
    for (let i = 0; i < full.length; i += 37) {
      safe.emit({ type: "text_delta", turnId: "t2", itemId: "i2", text: full.slice(i, i + 37) });
    }
    safe.emit({ type: "turn_finished", turnId: "t2", outcome: { type: "done" } });

    const joined = h.events
      .filter((e): e is Extract<EngineEvent, { type: "text_delta" }> => e.type === "text_delta")
      .map((e) => e.text)
      .join("");
    assert.equal(joined, "Header: Bearer [redacted] next=[redacted] done!");
    assert.doesNotMatch(joined, new RegExp(`TAIL_LEAK_MARKER|SIG_|${password43}`));
  }

  // Case 3: oversized Bearer JWT running directly into turn_finished with no trailing delimiter
  {
    const h = makeHarness();
    const safe = createSafeHost(h.host, { env: {} });
    const full = `Token: Bearer ${jwt}`;
    for (let i = 0; i < full.length; i += 53) {
      safe.emit({ type: "text_delta", turnId: "t3", itemId: "i3", text: full.slice(i, i + 53) });
    }
    safe.emit({ type: "turn_finished", turnId: "t3", outcome: { type: "done" } });

    const joined = h.events
      .filter((e): e is Extract<EngineEvent, { type: "text_delta" }> => e.type === "text_delta")
      .map((e) => e.text)
      .join("");
    assert.equal(joined, "Token: Bearer [redacted]");
    assert.doesNotMatch(joined, /TAIL_LEAK_MARKER|SIG_/);
  }
});

test("createSafeHost scrubs sensitive object keys at any depth while preserving boolean schema flags", () => {
  const h = makeHarness();
  const safe = createSafeHost(h.host, { env: {} });

  safe.emit({
    type: "item_completed",
    turnId: "t1",
    locator: null,
    item: {
      id: "tool-1",
      turnId: "t1",
      providerTurnId: "t1",
      driver: "opencode",
      origin: "provider_native",
      nativeItemRef: { driver: "opencode", id: "tool-1", strength: "strong" },
      status: "completed",
      startedAt: "2026-11-30T00:00:00.000Z",
      completedAt: "2026-11-30T00:00:00.000Z",
      type: "dynamic_tool",
      toolName: "http_call",
      input: {
        authorization: "Basic dXNlcjpwYXNz",
        "x-api-key": "xak-1",
        x_api_key: "xak-2",
        api_key: "short",
        apikey: "ak-1",
        password: "pw",
        passwd: "pw2",
        client_secret: "cs-1",
        secret: "sec",
        token: "tok",
        "set-cookie": "sid=set1",
        cookie: "sid=abc123",
        schemaField: { secret: true, required: false },
        usageMetrics: { usedTokens: 120, inputTokens: 80, outputTokens: 40 },
        nested: {
          access_token: "at-1",
          bearer_token: "bt-1",
          session_token: "st-1",
          auth_token: "aut-1",
          csrf_token: "ct-1",
          xsrf_token: "xt-1",
          safeField: "visible",
        },
      },
      output: null,
    } as unknown as Extract<EngineEvent, { type: "item_completed" }>["item"],
  });

  const completed = h.events[0];
  assert.equal(completed?.type, "item_completed");
  const input = (completed as { item: { input: Record<string, unknown> } }).item.input;
  assert.deepEqual(input, {
    authorization: "[redacted]",
    "x-api-key": "[redacted]",
    x_api_key: "[redacted]",
    api_key: "[redacted]",
    apikey: "[redacted]",
    password: "[redacted]",
    passwd: "[redacted]",
    client_secret: "[redacted]",
    secret: "[redacted]",
    token: "[redacted]",
    "set-cookie": "[redacted]",
    cookie: "[redacted]",
    schemaField: { secret: true, required: false },
    usageMetrics: { usedTokens: 120, inputTokens: 80, outputTokens: 40 },
    nested: {
      access_token: "[redacted]",
      bearer_token: "[redacted]",
      session_token: "[redacted]",
      auth_token: "[redacted]",
      csrf_token: "[redacted]",
      xsrf_token: "[redacted]",
      safeField: "visible",
    },
  });
});

test("createSafeHost and opencode safeHost extract externalMcpServers secrets centrally and redact emit, log, and fail", () => {
  const externalMcpServers: ExternalMcpServer[] = [
    {
      name: "fs",
      providerName: "fs_goat",
      transport: "stdio",
      command: "npx",
      args: [],
      env: {
        DEBUG: "1",
        NODE_ENV: "production",
        GITHUB_TOKEN: "ghp_external_stdio_secret_1234",
      },
    },
    {
      name: "linear",
      providerName: "linear_goat",
      transport: "http",
      url: "https://mcp.linear.app/sse",
      headers: {
        "X-Flag": "1",
        Authorization: "Bearer lin_external_http_secret_5678",
        "X-Custom-Key": "custom-http-header-secret-9012",
      },
    },
  ];
  assert.deepEqual(redactableExternalMcpSecrets(externalMcpServers), [
    "ghp_external_stdio_secret_1234",
    "Bearer lin_external_http_secret_5678",
    "custom-http-header-secret-9012",
  ]);

  const h = makeHarness();
  const safe = openCodeSafeHost(h.host, makeInitParams({ externalMcpServers }));

  safe.emit({
    type: "text_delta",
    turnId: "t1",
    itemId: "i1",
    text: "stdio=ghp_external_stdio_secret_1234 bare=lin_external_http_secret_5678 hdr=custom-http-header-secret-9012 env=production",
  });
  // Window holdback retains at least the tail (keep >= 36 from Bearer header secret) until exited flushes it.
  const preExitText = h.events
    .filter((e): e is Extract<EngineEvent, { type: "text_delta" }> => e.type === "text_delta")
    .map((e) => e.text)
    .join("");
  assert.doesNotMatch(preExitText, /env=production/);
  assert.doesNotMatch(
    preExitText,
    /ghp_external_stdio_secret_1234|lin_external_http_secret_5678|custom-http-header-secret-9012/,
  );

  // Flush on exited (not just turn_finished)
  safe.emit({ type: "exited", reason: "crashed with ghp_external_stdio_secret_1234" });
  safe.log("warn", "leaked custom-http-header-secret-9012 and Bearer ephemeral_log_tok");
  safe.fail("fatal lin_external_http_secret_5678 and Bearer ephemeral_fail_tok");

  const exitedIndex = h.events.findIndex((e) => e.type === "exited");
  assert.ok(exitedIndex > 0, "buffered text_delta chunks must flush before exited");
  assert.equal(exitedIndex, h.events.length - 1, "exited must follow all flushed text_delta chunks");
  const joinedDelta = h.events
    .slice(0, exitedIndex)
    .filter((e): e is Extract<EngineEvent, { type: "text_delta" }> => e.type === "text_delta")
    .map((e) => e.text)
    .join("");
  assert.equal(joinedDelta, "stdio=[redacted] bare=[redacted] hdr=[redacted] env=production");
  assert.doesNotMatch(
    joinedDelta,
    /ghp_external_stdio_secret_1234|lin_external_http_secret_5678|custom-http-header-secret-9012/,
  );

  assert.deepEqual(h.events[exitedIndex], { type: "exited", reason: "crashed with [redacted]" });
  assert.deepEqual(h.logs, [
    { level: "warn", message: "leaked [redacted] and Bearer [redacted]" },
  ]);
  assert.deepEqual(h.failures, ["fatal [redacted] and Bearer [redacted]"]);
});

test("createSafeHost flushes pending delta tails on exited and on fail", () => {
  const h1 = makeHarness();
  const safe1 = createSafeHost(h1.host, {
    env: {},
    extraSecrets: ["very-long-secret-token-123456"],
  });
  safe1.emit({ type: "text_delta", turnId: "t1", itemId: "i1", text: "tail-before-exited" });
  assert.equal(h1.events.length, 0, "tail is buffered while shorter than secret");
  safe1.emit({ type: "exited", reason: "process died with very-long-secret-token-123456" });
  assert.deepEqual(h1.events, [
    { type: "text_delta", turnId: "t1", itemId: "i1", text: "tail-before-exited" },
    { type: "exited", reason: "process died with [redacted]" },
  ]);

  const h2 = makeHarness();
  const safe2 = createSafeHost(h2.host, {
    env: {},
    extraSecrets: ["very-long-secret-token-123456"],
  });
  safe2.emit({ type: "content_delta", turnId: "t1", itemId: "i2", streamKind: "reasoning_text", text: "tail-before-fail" });
  assert.equal(h2.events.length, 0);
  safe2.fail("fatal very-long-secret-token-123456");
  assert.deepEqual(h2.events, [
    { type: "content_delta", turnId: "t1", itemId: "i2", streamKind: "reasoning_text", text: "tail-before-fail" },
  ]);
  assert.deepEqual(h2.failures, ["fatal [redacted]"]);
});

test("createSafeHost prefix holdback streams non-matching deltas intact and flushes prefix tails on flushItem", () => {
  // Reproduces the clean-env helper_muse failure where bearerToken="fake" (keep=3) split "think" into "th"+"ink".
  const h = makeHarness();
  const safe = createSafeHost(h.host, {
    params: { mcp: { url: "http://127.0.0.1:9/mcp", bearerToken: "fake" } },
    env: {},
    deltaHoldback: "prefix",
  });
  safe.emit({ type: "content_delta", turnId: "t1", itemId: "t1:r1", streamKind: "reasoning_text", text: "think" });
  assert.deepEqual(h.events, [
    { type: "content_delta", turnId: "t1", itemId: "t1:r1", streamKind: "reasoning_text", text: "think" },
  ]);

  // A genuine prefix of a secret is still held back across chunks and redacted when completed.
  safe.emit({ type: "content_delta", turnId: "t1", itemId: "t1:r2", streamKind: "reasoning_text", text: "tok fa" });
  assert.deepEqual(h.events[1], {
    type: "content_delta",
    turnId: "t1",
    itemId: "t1:r2",
    streamKind: "reasoning_text",
    text: "tok ",
  });
  safe.emit({ type: "content_delta", turnId: "t1", itemId: "t1:r2", streamKind: "reasoning_text", text: "ke!" });
  assert.deepEqual(h.events[2], {
    type: "content_delta",
    turnId: "t1",
    itemId: "t1:r2",
    streamKind: "reasoning_text",
    text: "[redacted]!",
  });

  // If a reasoning item ends on a benign prefix ("fa"), flushItem flushes it immediately before turn_finished.
  safe.emit({ type: "content_delta", turnId: "t1", itemId: "t1:r3", streamKind: "reasoning_text", text: "end fa" });
  assert.deepEqual(h.events[3], {
    type: "content_delta",
    turnId: "t1",
    itemId: "t1:r3",
    streamKind: "reasoning_text",
    text: "end ",
  });
  safe.flushItem("t1:r3");
  assert.deepEqual(h.events[4], {
    type: "content_delta",
    turnId: "t1",
    itemId: "t1:r3",
    streamKind: "reasoning_text",
    text: "fa",
  });
});

test("Muse redacts host.log, host.fail, externalMcpServers secrets, and Bearer tokens end-to-end", async () => {
  museFixture.reset();
  const previousSdk = process.env.GOAT2_ENGINE_HELPER_SDK_MUSE;
  process.env.GOAT2_ENGINE_HELPER_SDK_MUSE = museFixturePath;
  try {
    const h = makeHarness();
    const envSecret = "muse-env-secret-998877";
    const extSecret = "muse-ext-mcp-secret-665544";
    const session = await museEngine.start(
      {
        protocol: 1,
        engine: "muse",
        threadId: "t-muse-sec",
        cwd: "/tmp",
        resume: null,
        modelSelection: { instanceId: "muse", model: "muse-example" },
        runtimeMode: "full-access",
        mcp: { url: "http://127.0.0.1:9/mcp", bearerToken: "dummy" },
        instructions: null,
        launch: { binary: process.execPath, args: [], env: { MUSE_API_KEY: envSecret, TINY_TOKEN: "a" } },
        externalMcpServers: [
          {
            name: "ext",
            providerName: "ext_goat",
            transport: "stdio",
            command: "node",
            args: [],
            env: { EXT_API_KEY: extSecret },
          },
        ],
      },
      h.host,
    );

    // 1. Trigger host.log via stale/unknown request key containing secrets + Bearer token
    await session.answerRequest(`stale:${envSecret}:${extSecret}:Bearer inline_tok_123`, { outcome: "accept" });
    assert.equal(h.logs.length, 1);
    assert.doesNotMatch(h.logs[0]!.message, new RegExp(`${envSecret}|${extSecret}|inline_tok_123`));
    assert.match(h.logs[0]!.message, /\[redacted\]/);
    h.events.length = 0;

    // 2. Verify streamed Muse deltas redact externalMcpServers secret and Bearer tokens without corrupting 1-char env vars
    const turn = await session.startTurn([{ inputId: "i", text: "hold", attachments: [] }], {
      modelSelection: { instanceId: "muse", model: "muse-example" },
      runtimeMode: "full-access",
    });
    assert.equal(turn.status, "accepted");
    if (turn.status !== "accepted") throw new Error("expected accepted turn");
    await new Promise((resolve) => setImmediate(resolve));
    const base = { sessionId: session.engineRef, turnId: turn.turnId };
    museFixture.sendNotification("item/started", {
      ...base,
      item: { itemId: "m1", turnId: turn.turnId, kind: "agentMessage", status: "inProgress", revision: 1 },
    });
    museFixture.sendNotification("item/delta", { ...base, itemId: "m1", delta: `banana ${extSecret.slice(0, 10)}` });
    museFixture.sendNotification("item/delta", {
      ...base,
      itemId: "m1",
      delta: `${extSecret.slice(10)} Bearer live_muse_tok_456`,
    });
    museFixture.sendNotification("item/completed", {
      ...base,
      item: {
        itemId: "m1",
        turnId: turn.turnId,
        kind: "agentMessage",
        status: "completed",
        revision: 2,
        text: `banana ${extSecret} Bearer live_muse_tok_456`,
      },
    });
    museFixture.sendNotification("turn/completed", { ...base, terminal: "completed" });

    const streamed = h.events
      .filter((e): e is Extract<EngineEvent, { type: "text_delta" }> => e.type === "text_delta")
      .map((e) => e.text)
      .join("");
    assert.equal(streamed, "banana [redacted] Bearer [redacted]");
    assert.doesNotMatch(JSON.stringify(h.events), new RegExp(`${extSecret}|live_muse_tok_456`));

    // 3. Verify Muse fatal failure path routes through redacted host.fail and flushes buffered deltas
    h.events.length = 0;
    const turn2 = await session.startTurn([{ inputId: "i2", text: "hold", attachments: [] }], {
      modelSelection: { instanceId: "muse", model: "muse-example" },
      runtimeMode: "full-access",
    });
    assert.equal(turn2.status, "accepted");
    if (turn2.status !== "accepted") throw new Error("expected second accepted turn");
    await new Promise((resolve) => setImmediate(resolve));
    museFixture.sendNotification("item/started", {
      sessionId: session.engineRef,
      turnId: turn2.turnId,
      item: { itemId: "m2", turnId: turn2.turnId, kind: "agentMessage", status: "inProgress", revision: 1 },
    });
    museFixture.sendNotification("item/delta", {
      sessionId: session.engineRef,
      turnId: turn2.turnId,
      itemId: "m2",
      delta: "partial-tail",
    });
    museFixture.sendNotification("view/gap", { sessionId: session.engineRef });
    assert.ok(h.events.some((e) => e.type === "text_delta" && e.text === "partial-tail"));
    assert.equal(h.failures.length, 1);

    await session.shutdown();
  } finally {
    if (previousSdk === undefined) delete process.env.GOAT2_ENGINE_HELPER_SDK_MUSE;
    else process.env.GOAT2_ENGINE_HELPER_SDK_MUSE = previousSdk;
  }
});

test("usageLimitsCommon helpers enforce clamping, record guards, unavailable snapshots, and 1 MiB cap", async () => {
  assert.equal(clampPercent(-10), 0);
  assert.equal(clampPercent(0), 0);
  assert.equal(clampPercent(42.5), 42.5);
  assert.equal(clampPercent(150), 100);
  assert.equal(clampPercent(Number.NaN), 0);
  assert.equal(clampPercent(Number.POSITIVE_INFINITY), 0);

  assert.equal(isRecord({ a: 1 }), true);
  assert.equal(isRecord(null), false);
  assert.equal(isRecord([]), false);
  assert.equal(isRecord("str"), false);

  assert.deepEqual(unavailableUsageSnapshot("inst-1", "2026-11-30T00:00:00.000Z"), {
    kind: "snapshot",
    usage: {
      providerInstanceId: "inst-1",
      checkedAt: "2026-11-30T00:00:00.000Z",
      windows: [],
      status: "unavailable",
    },
  });

  assert.equal(MAX_USAGE_BODY_BYTES, 1 * 1024 * 1024);

  // Valid JSON under limit
  assert.deepEqual(await readBoundedJson(new Response(JSON.stringify({ ok: true }))), { ok: true });

  // Oversized Content-Length header rejected immediately
  let cancelledHeaderStream = false;
  const headerOversizeStream = new ReadableStream({
    cancel() {
      cancelledHeaderStream = true;
    },
  });
  await assert.rejects(
    () =>
      readBoundedJson(
        new Response(headerOversizeStream, {
          headers: { "content-length": String(MAX_USAGE_BODY_BYTES + 1) },
        }),
      ),
    /size limit/i,
  );
  assert.equal(cancelledHeaderStream, true);

  // Oversized streamed body with NO Content-Length header rejected and cancelled
  let cancelledChunkedStream = false;
  const chunk = new Uint8Array(256 * 1024).fill(97); // 256 KiB of 'a'
  let emitted = 0;
  const chunkedOversizeStream = new ReadableStream<Uint8Array>({
    pull(controller) {
      if (emitted++ < 6) {
        controller.enqueue(chunk);
      } else {
        controller.close();
      }
    },
    cancel() {
      cancelledChunkedStream = true;
    },
  });
  await assert.rejects(() => readBoundedJson(new Response(chunkedOversizeStream)), /size limit/i);
  assert.equal(cancelledChunkedStream, true);

  // Oversized responses degrade gracefully to unavailableUsageSnapshot across all 3 HTTP usage readers
  const hugeJson = () =>
    new Response(`{"pad":"${"x".repeat(MAX_USAGE_BODY_BYTES + 16)}"}`, {
      status: 200,
      headers: { "content-type": "application/json" },
    });
  const checkedAt = "2026-11-30T00:00:00.000Z";

  const cursorRes = await readCursorUsageLimits({
    providerInstanceId: "cursor",
    checkedAt,
    allowServerLogins: true,
    environment: { CURSOR_AUTH_TOKEN: "tok-cursor-12345" },
    fetchFn: async () => hugeJson(),
  });
  assert.deepEqual(cursorRes, unavailableUsageSnapshot("cursor", checkedAt));

  const oc1Res = await readOpenCodeGoUsageLimits({
    providerInstanceId: "opencode",
    checkedAt,
    environment: { OPENCODE_AUTH_CONTENT: JSON.stringify({ "opencode-go": { type: "api", key: "k" } }) },
    fetchFn: async () => hugeJson(),
  });
  assert.deepEqual(oc1Res, unavailableUsageSnapshot("opencode", checkedAt));

  const oc2Res = await readOpenCode2ServerUsageLimits({
    providerInstanceId: "opencode",
    checkedAt,
    directory: "/tmp",
    fetchServer: async () => hugeJson(),
  });
  assert.deepEqual(oc2Res, unavailableUsageSnapshot("opencode", checkedAt));
});
