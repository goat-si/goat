import assert from "node:assert/strict";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

const TEST_DIR = dirname(fileURLToPath(import.meta.url));
import { createServer } from "../src/server.ts";
import { PROTOCOL_VERSION, type GenerateTextParams } from "../src/protocol.ts";
import { fakeEngine } from "../src/engines/fake.ts";
import { cursorEngine } from "../src/engines/cursor/index.ts";
import { opencodeEngine } from "../src/engines/opencode/index.ts";
import { generateOpenCode2TextWithRuntime } from "../src/engines/opencode2/textGeneration.ts";
import { museEngine } from "../src/engines/muse/index.ts";
import { extractJsonObject, parseJsonReply } from "../src/textGeneration.ts";
import * as fakeOpenCode from "./fakes/opencode-sdk.ts";
import * as fakeOpenCode2Runtime from "./fakes/opencode2-runtime.ts";
import * as fakeMuse from "./fakes/muse-sdk.ts";
import { scriptedRuntime } from "./fakes/opencode2-session.ts";

const SCHEMA = {
  type: "object",
  properties: { title: { type: "string" }, needsRefinement: { type: "boolean" } },
  required: ["title", "needsRefinement"],
  additionalProperties: false,
};

const silentHost = {
  emit() {},
  log() {},
  fail() {},
  now: () => "2026-11-30T00:00:00.000Z",
};

function makeParams(
  engine: GenerateTextParams["engine"],
  overrides: Partial<GenerateTextParams> = {},
): GenerateTextParams {
  return {
    protocol: PROTOCOL_VERSION,
    engine,
    model: "test-model",
    reasoningEffort: "low",
    prompt: "Generate a title.",
    outputSchema: SCHEMA,
    cwd: "/tmp",
    timeoutMs: 10_000,
    launch: null,
    instanceId: engine,
    credentialPath: null,
    ...overrides,
  };
}

test("extractJsonObject and parseJsonReply handle prose/fences and never leak raw text on error", () => {
  assert.equal(extractJsonObject('Here it is:\n```json\n{"title":"A {b}","ok":true}\n```'), '{"title":"A {b}","ok":true}');
  assert.deepEqual(parseJsonReply('prefix {"title":"Hello","needsRefinement":false} suffix', "Test"), {
    title: "Hello",
    needsRefinement: false,
  });
  assert.throws(
    () => parseJsonReply("SECRET_MODEL_OUTPUT_12345", "Test"),
    (err: Error) => {
      assert.equal(err.message, "Test returned invalid structured output.");
      assert.ok(!err.message.includes("SECRET_MODEL_OUTPUT_12345"));
      return true;
    },
  );
});

test("Cursor generateText returns JSON, handles sandbox fallback, rejects tools, and classifies refusals/timeouts", async () => {
  const previous = process.env.GOAT2_ENGINE_HELPER_SDK_CURSOR;
  const previousKey = process.env.CURSOR_API_KEY;
  process.env.GOAT2_ENGINE_HELPER_SDK_CURSOR = resolve(TEST_DIR, "fakes/cursor-sdk.ts");
  try {
    // Missing key -> refused
    delete process.env.CURSOR_API_KEY;
    await assert.rejects(
      () => cursorEngine.generateText!(makeParams("cursor"), silentHost, new AbortController().signal),
      (err: { code?: string }) => err.code === "refused",
    );

    // Normal JSON
    const ok = await cursorEngine.generateText!(
      makeParams("cursor", { prompt: "text-json", launch: { env: { CURSOR_API_KEY: "k-test" } } }),
      silentHost,
      new AbortController().signal,
    );
    assert.deepEqual(ok.value, { title: "Cursor Title", needsRefinement: false });

    // Fenced JSON
    const fenced = await cursorEngine.generateText!(
      makeParams("cursor", { prompt: "text-fenced", launch: { env: { CURSOR_API_KEY: "k-test" } } }),
      silentHost,
      new AbortController().signal,
    );
    assert.deepEqual(fenced.value, { title: "Fenced Cursor", needsRefinement: true });

    // Sandbox fallback
    const fallback = await cursorEngine.generateText!(
      makeParams("cursor", {
        prompt: "text-json",
        launch: { env: { CURSOR_API_KEY: "k-test", GOAT_TEST_SANDBOX_UNSUPPORTED: "1" } },
      }),
      silentHost,
      new AbortController().signal,
    );
    assert.deepEqual(fallback.value, { title: "Cursor Title", needsRefinement: false });

    // Tool attempt rejected
    await assert.rejects(
      () =>
        cursorEngine.generateText!(
          makeParams("cursor", { prompt: "text-tool", launch: { env: { CURSOR_API_KEY: "k-test" } } }),
          silentHost,
          new AbortController().signal,
        ),
      /attempted tools/,
    );

    // Usage limit -> refused
    await assert.rejects(
      () =>
        cursorEngine.generateText!(
          makeParams("cursor", { prompt: "text-usage-limit", launch: { env: { CURSOR_API_KEY: "k-test" } } }),
          silentHost,
          new AbortController().signal,
        ),
      (err: { code?: string }) => err.code === "refused",
    );

    // Timeout
    await assert.rejects(
      () =>
        cursorEngine.generateText!(
          makeParams("cursor", { prompt: "text-hang", timeoutMs: 100, launch: { env: { CURSOR_API_KEY: "k-test" } } }),
          silentHost,
          new AbortController().signal,
        ),
      /timed out/,
    );
  } finally {
    if (previous === undefined) delete process.env.GOAT2_ENGINE_HELPER_SDK_CURSOR;
    else process.env.GOAT2_ENGINE_HELPER_SDK_CURSOR = previous;
    if (previousKey === undefined) delete process.env.CURSOR_API_KEY;
    else process.env.CURSOR_API_KEY = previousKey;
  }
});

test("OpenCode 1.x generateText disables tools, cleans up session, classifies auth refusal, and aborts on timeout", async () => {
  const previous = process.env.GOAT2_ENGINE_HELPER_SDK_OPENCODE;
  const previousV2 = process.env.GOAT2_ENGINE_HELPER_SDK_OPENCODE2;
  process.env.GOAT2_ENGINE_HELPER_SDK_OPENCODE = resolve(TEST_DIR, "fakes/opencode-sdk.ts");
  delete process.env.GOAT2_ENGINE_HELPER_SDK_OPENCODE2;
  try {
    fakeOpenCode.reset();
    const ok = await opencodeEngine.generateText!(
      makeParams("opencode", { model: "test/model", prompt: "Title please" }),
      silentHost,
      new AbortController().signal,
    );
    assert.deepEqual(ok.value, { title: "OpenCode 1 Title", needsRefinement: false });
    const createCall = fakeOpenCode.calls.find((c) => c.method === "create");
    assert.deepEqual((createCall?.args as { permission?: unknown })?.permission, [
      { permission: "*", pattern: "*", action: "deny" },
    ]);
    const promptCall = fakeOpenCode.calls.find((c) => c.method === "session.prompt");
    assert.deepEqual((promptCall?.args as { tools?: unknown })?.tools, { "*": false });
    assert.ok(fakeOpenCode.calls.some((c) => c.method === "session.delete"), "session deleted");

    // Bad model format
    await assert.rejects(
      () =>
        opencodeEngine.generateText!(
          makeParams("opencode", { model: "no-slash" }),
          silentHost,
          new AbortController().signal,
        ),
      (err: { code?: string }) => err.code === "bad_request",
    );

    // Auth failure -> refused without leaking raw error text
    fakeOpenCode.reset();
    await assert.rejects(
      () =>
        opencodeEngine.generateText!(
          makeParams("opencode", { model: "test/model", prompt: "text-auth-error" }),
          silentHost,
          new AbortController().signal,
        ),
      (err: { code?: string; message?: string }) =>
        err.code === "refused" &&
        typeof err.message === "string" &&
        /sign-in required/i.test(err.message) &&
        !err.message.includes("SECRET_OC1_AUTH"),
    );

    // 429 rate limit -> refused via shared failures.ts without leaking raw text
    fakeOpenCode.reset();
    await assert.rejects(
      () =>
        opencodeEngine.generateText!(
          makeParams("opencode", { model: "test/model", prompt: "text-rate-limit" }),
          silentHost,
          new AbortController().signal,
        ),
      (err: { code?: string; message?: string }) =>
        err.code === "refused" &&
        typeof err.message === "string" &&
        /usage limit/i.test(err.message) &&
        !err.message.includes("SECRET_OC1_429"),
    );

    // 402 billing -> transport via shared failures.ts without leaking raw text
    fakeOpenCode.reset();
    await assert.rejects(
      () =>
        opencodeEngine.generateText!(
          makeParams("opencode", { model: "test/model", prompt: "text-billing-error" }),
          silentHost,
          new AbortController().signal,
        ),
      (err: { code?: string; message?: string }) =>
        err.code === "transport" &&
        typeof err.message === "string" &&
        /billing or credits/i.test(err.message) &&
        !err.message.includes("SECRET_OC1_402"),
    );

    // Tool part rejected
    fakeOpenCode.reset();
    await assert.rejects(
      () =>
        opencodeEngine.generateText!(
          makeParams("opencode", { model: "test/model", prompt: "text-tool" }),
          silentHost,
          new AbortController().signal,
        ),
      /attempted a tool/,
    );

    // Timeout aborts session
    fakeOpenCode.reset();
    const gate = fakeOpenCode.holdPrompt(false);
    const pending = opencodeEngine.generateText!(
      makeParams("opencode", { model: "test/model", prompt: "slow", timeoutMs: 120 }),
      silentHost,
      new AbortController().signal,
    );
    await gate.reached;
    await assert.rejects(() => pending, /timed out/);
    assert.ok(fakeOpenCode.calls.some((c) => c.method === "abort"), "aborted on timeout");
    gate.release();
  } finally {
    if (previous === undefined) delete process.env.GOAT2_ENGINE_HELPER_SDK_OPENCODE;
    else process.env.GOAT2_ENGINE_HELPER_SDK_OPENCODE = previous;
    if (previousV2 !== undefined) process.env.GOAT2_ENGINE_HELPER_SDK_OPENCODE2 = previousV2;
  }
});

test("OpenCode 2 generateText collects text events, rejects permissions, and interrupts/closes on timeout", async () => {
  const s = scriptedRuntime();
  const promptGate = s.holdPrompt();
  const pending = generateOpenCode2TextWithRuntime(
    s.runtime,
    makeParams("opencode", { model: "openai/gpt-5", prompt: "Title please" }),
    "/tmp/oc2-test",
    new AbortController().signal,
  );
  await promptGate.reached;
  s.emit("permission.asked", { sessionID: "session-v2", id: "perm-1" });
  s.emit("session.text.ended", {
    sessionID: "session-v2",
    assistantMessageID: "a1",
    ordinal: 0,
    text: '{"title":"OpenCode 2 Title","needsRefinement":false}',
  });
  s.emit("session.execution.succeeded", { sessionID: "session-v2" });
  promptGate.release();
  const ok = await pending;
  assert.deepEqual(ok.value, { title: "OpenCode 2 Title", needsRefinement: false });
  assert.ok(
    s.calls.some(
      (c) => c.method === "permission.reply" && (c.input as { decision?: string }).decision === "reject",
    ),
    "permission rejected",
  );
  assert.ok(s.calls.some((c) => c.method === "close"), "runtime closed");

  // Timeout interrupts and closes
  const slow = scriptedRuntime();
  const slowGate = slow.holdPrompt();
  const timedOut = generateOpenCode2TextWithRuntime(
    slow.runtime,
    makeParams("opencode", { model: "openai/gpt-5", prompt: "slow", timeoutMs: 100 }),
    "/tmp/oc2-test",
    new AbortController().signal,
  );
  await slowGate.reached;
  await assert.rejects(() => timedOut, /timed out/);
  slowGate.release();
  assert.ok(slow.calls.some((c) => c.method === "session.interrupt"));
  assert.ok(slow.calls.some((c) => c.method === "close"));
});

test("OpenCode 2 generateText rejects invalid model slugs without leaking a server and classifies 401/429 as refused", async () => {
  // 1. Invalid model slug via generateOpenCode2Text must fail before starting any server.
  const previousV2 = process.env.GOAT2_ENGINE_HELPER_SDK_OPENCODE2;
  process.env.GOAT2_ENGINE_HELPER_SDK_OPENCODE2 = resolve(TEST_DIR, "fakes/opencode2-runtime.ts");
  try {
    fakeOpenCode2Runtime.reset();
    await assert.rejects(
      () =>
        opencodeEngine.generateText!(
          makeParams("opencode", { model: "invalid-no-slash", prompt: "Title please" }),
          silentHost,
          new AbortController().signal,
        ),
      (err: { code?: string }) => err.code === "bad_request",
    );
    assert.equal(fakeOpenCode2Runtime.state.password, "", "must not start fake server for invalid model slug");
    assert.deepEqual(fakeOpenCode2Runtime.state.requests, []);
  } finally {
    if (previousV2 === undefined) delete process.env.GOAT2_ENGINE_HELPER_SDK_OPENCODE2;
    else process.env.GOAT2_ENGINE_HELPER_SDK_OPENCODE2 = previousV2;
  }

  // Direct call with a pre-started runtime must still close it on invalid model slug.
  const badSlugRuntime = scriptedRuntime();
  await assert.rejects(
    () =>
      generateOpenCode2TextWithRuntime(
        badSlugRuntime.runtime,
        makeParams("opencode", { model: "no-slash" }),
        "/tmp/oc2-test",
        new AbortController().signal,
      ),
    (err: { code?: string }) => err.code === "bad_request",
  );
  assert.ok(
    badSlugRuntime.calls.some((c) => c.method === "close"),
    "direct generateOpenCode2TextWithRuntime must close runtime on invalid model slug",
  );

  // 2. session.execution.failed 401 -> refused, without leaking raw error text.
  const auth = scriptedRuntime();
  const authGate = auth.holdPrompt();
  const authPending = generateOpenCode2TextWithRuntime(
    auth.runtime,
    makeParams("opencode", { model: "openai/gpt-5", prompt: "Title please" }),
    "/tmp/oc2-test",
    new AbortController().signal,
  );
  await authGate.reached;
  auth.emit("session.execution.failed", {
    sessionID: "session-v2",
    error: { status: 401, message: "SECRET_401_TOKEN" },
  });
  authGate.release();
  await assert.rejects(
    () => authPending,
    (err: { code?: string; message?: string }) =>
      err.code === "refused" && typeof err.message === "string" && !err.message.includes("SECRET_401_TOKEN"),
  );
  assert.ok(auth.calls.some((c) => c.method === "close"));

  // 3. session.execution.failed 429 -> refused, without leaking raw error text; also preserves `this` on session.remove.
  const quota = scriptedRuntime();
  let removedSessionId: string | undefined;
  const sessionObj = quota.runtime.client.session as typeof quota.runtime.client.session & {
    marker?: string;
    remove?: (input: { sessionID: string }) => Promise<void>;
  };
  sessionObj.marker = "bound-session";
  sessionObj.remove = async function (input: { sessionID: string }) {
    assert.equal(this.marker, "bound-session");
    removedSessionId = input.sessionID;
  };
  const quotaGate = quota.holdPrompt();
  const quotaPending = generateOpenCode2TextWithRuntime(
    quota.runtime,
    makeParams("opencode", { model: "openai/gpt-5", prompt: "Title please" }),
    "/tmp/oc2-test",
    new AbortController().signal,
  );
  await quotaGate.reached;
  quota.emit("session.execution.failed", {
    sessionID: "session-v2",
    error: { status: 429, message: "SECRET_429_QUOTA" },
  });
  quotaGate.release();
  await assert.rejects(
    () => quotaPending,
    (err: { code?: string; message?: string }) =>
      err.code === "refused" && typeof err.message === "string" && !err.message.includes("SECRET_429_QUOTA"),
  );
  assert.equal(removedSessionId, "session-v2");
  assert.ok(quota.calls.some((c) => c.method === "close"));
});

test("Muse generateText runs read-only with session logging, denies approvals, classifies quota, and closes on timeout", async () => {
  const previous = process.env.GOAT2_ENGINE_HELPER_SDK_MUSE;
  process.env.GOAT2_ENGINE_HELPER_SDK_MUSE = resolve(TEST_DIR, "fakes/muse-sdk.ts");
  try {
    fakeMuse.reset();
    const ok = await museEngine.generateText!(
      makeParams("muse", { model: "muse-example", prompt: "Title please" }),
      silentHost,
      new AbortController().signal,
    );
    assert.deepEqual(ok.value, { title: "Muse Title", needsRefinement: false });
    assert.deepEqual(fakeMuse.launches[0]?.args, ["serve", "--disable-shell", "--disable-write"]);
    assert.equal(fakeMuse.closes, 1);

    // Interactive approval denied & fails
    fakeMuse.reset();
    await assert.rejects(
      () =>
        museEngine.generateText!(
          makeParams("muse", { model: "muse-example", prompt: "text-approval" }),
          silentHost,
          new AbortController().signal,
        ),
      /interactive action/,
    );
    assert.equal(fakeMuse.closes, 1);

    // Quota -> refused
    fakeMuse.reset();
    await assert.rejects(
      () =>
        museEngine.generateText!(
          makeParams("muse", { model: "muse-example", prompt: "text-quota" }),
          silentHost,
          new AbortController().signal,
        ),
      (err: { code?: string }) => err.code === "refused",
    );

    // Timeout
    fakeMuse.reset();
    await assert.rejects(
      () =>
        museEngine.generateText!(
          makeParams("muse", { model: "muse-example", prompt: "text-hang", timeoutMs: 100 }),
          silentHost,
          new AbortController().signal,
        ),
      /timed out/,
    );
    assert.equal(fakeMuse.closes, 1);
  } finally {
    if (previous === undefined) delete process.env.GOAT2_ENGINE_HELPER_SDK_MUSE;
    else process.env.GOAT2_ENGINE_HELPER_SDK_MUSE = previous;
  }
});

test("server dispatches generate_text and aborts in-flight calls on shutdown", async () => {
  const out: Array<Record<string, unknown>> = [];
  let exited: number | undefined;
  const server = createServer({
    engines: {
      fake: async () => fakeEngine,
      cursor: async () => fakeEngine,
      opencode: async () => fakeEngine,
      muse: async () => fakeEngine,
    },
    write: (line, done) => {
      out.push(JSON.parse(line) as Record<string, unknown>);
      done?.();
    },
    exit: (code) => {
      exited = code;
    },
  });

  server.handleLine(
    JSON.stringify({ id: 1, method: "generate_text", params: makeParams("fake") }),
  );
  await new Promise((r) => setTimeout(r, 20));
  assert.deepEqual(out[0], {
    id: 1,
    result: { value: { title: "Fake Generated Title", needsRefinement: false } },
  });

  // Start a hanging generate_text, then send shutdown: must abort cleanly and exit 0.
  server.handleLine(
    JSON.stringify({
      id: 2,
      method: "generate_text",
      params: makeParams("fake", { launch: { env: { GOAT2_FAKE_TEXT_MODE: "hang" } } }),
    }),
  );
  await new Promise((r) => setTimeout(r, 20));
  server.handleLine(JSON.stringify({ id: 3, method: "shutdown", params: {} }));
  await new Promise((r) => setTimeout(r, 50));
  assert.equal(exited, 0);
});
