import { test } from "node:test";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { createMuseHost, museEnvironment, museServeArgs } from "../src/engines/muse/sdk.ts";
import * as fixture from "./fakes/muse-sdk.ts";

const fixturePath = fileURLToPath(new URL("./fakes/muse-sdk.ts", import.meta.url));

test("Muse SDK host configures and closes the handshake", async () => {
  fixture.reset();
  process.env.GOAT2_ENGINE_HELPER_SDK_MUSE = fixturePath;
  try {
    const { close } = await createMuseHost({ binary: "fixture", args: ["--flag"], cwd: "/tmp", env: { meta_api_key: "private", TEST: "value" }, fullAccess: true });
    assert.deepEqual(fixture.launches[0], { command: "fixture", args: ["--flag", "serve", "--trust-workspace", "--disable-sandbox"], cwd: "/tmp", env: { TEST: "value", MUSE_NO_AUTO_UPDATE: "1" }, shutdownTimeoutMs: 10000 });
    assert.deepEqual(fixture.calls[1], { clientInfo: { name: "t3_code", title: "T3 Code", version: "1" }, capabilities: { requestedCapabilities: ["sessionMcp"] } });
    await Promise.all([close(), close()]);
    assert.equal(fixture.closes, 1);
  } finally { delete process.env.GOAT2_ENGINE_HELPER_SDK_MUSE; }
});

test("failed handshake closes the child", async () => {
  fixture.reset();
  process.env.GOAT2_ENGINE_HELPER_SDK_MUSE = fixturePath;
  process.env.GOAT2_MUSE_FAKE_FAIL = "1";
  try {
    await assert.rejects(createMuseHost({ binary: "fixture" }), /fixture failure/);
    assert.equal(fixture.closes, 1);
  } finally {
    delete process.env.GOAT2_ENGINE_HELPER_SDK_MUSE;
    delete process.env.GOAT2_MUSE_FAKE_FAIL;
  }
});

test("Muse serve defaults and environment are safe", () => {
  assert.deepEqual(museServeArgs(false), ["serve", "--trust-workspace"]);
  assert.deepEqual(museEnvironment({ META_API_KEY: "private", HOME: "/tmp" }), { HOME: "/tmp", MUSE_NO_AUTO_UPDATE: "1" });
});

import { museEngine } from "../src/engines/muse/index.ts";
import type { EngineEvent, InitializeParams } from "../src/protocol.ts";
const init: InitializeParams = { protocol: 1, engine: "muse", threadId: "t", cwd: "/tmp", resume: null, modelSelection: { instanceId: "muse", model: "muse-example" }, runtimeMode: "full-access", mcp: { url: "http://127.0.0.1:9/mcp", bearerToken: "dummy" }, instructions: { appendSystemPrompt: "system text", firstMessagePreamble: "first text" }, launch: { binary: process.execPath, args: [], env: {} } };
const settings = { modelSelection: init.modelSelection, runtimeMode: init.runtimeMode };
const input = (text: string) => [{ inputId: "i", text, attachments: [] }];
function setup() {
  fixture.reset();
  process.env.GOAT2_ENGINE_HELPER_SDK_MUSE = fixturePath;
  const events: EngineEvent[] = [];
  // Waiters are checked on every emitted event; the timer only turns a missing event into a failure.
  const waiters = new Set<() => void>();
  const host = { emit: (event: EngineEvent) => { events.push(event); for (const check of [...waiters]) check(); }, fail: (reason: string) => { throw new Error(reason); }, log: () => {}, now: () => "2026-01-01T00:00:00Z" };
  const wait = (predicate: (event: EngineEvent) => boolean) => new Promise<EngineEvent>((resolve, reject) => {
    const timer = setTimeout(() => { waiters.delete(check); reject(new Error("Expected Muse event did not arrive")); }, 5_000);
    const check = () => { const found = events.find(predicate); if (found) { clearTimeout(timer); waiters.delete(check); resolve(found); } };
    waiters.add(check); check();
  });
  return { host, events, wait };
}

test("turn streams, projects tool, injects MCP and preamble once, and resumes", async () => {
  const h = setup();
  const session = await museEngine.start(init, h.host);
  const sessionCall = fixture.calls.find((c) => c.method === "session/start")!;
  assert.deepEqual(sessionCall.params.config.mcpServers.goat, { transport: "streamableHttp", mode: "optional", url: init.mcp!.url, headers: { Authorization: "Bearer dummy" } });
  const first = await session.startTurn(input("hello"), settings);
  assert.equal(first.status, "accepted");
  await h.wait((e) => e.type === "turn_finished");
  assert.equal(h.events.filter((e) => e.type === "turn_finished").length, 1);
  assert.equal(h.events.filter((e) => e.type === "text_delta").map((e) => e.type === "text_delta" ? e.text : "").join(""), "hello");
  assert.ok(h.events.some((e) => e.type === "item_completed" && e.item.type === "dynamic_tool" && e.item.toolName === "goat_call" && e.item.toolSummary === "Read thread"));
  const start = fixture.calls.find((c) => c.method === "turn/start")!;
  assert.equal(start.params.input[0].text, "system text\n\nfirst text");
  await session.shutdown();
  const resumed = await museEngine.start({ ...init, resume: session.engineRef }, h.host);
  const resumedFirst = await resumed.startTurn(input("hello"), settings);
  assert.equal(resumedFirst.status, "accepted");
  if (resumedFirst.status !== "accepted") throw new Error("not accepted");
  await h.wait((e) => e.type === "turn_finished" && e.turnId === resumedFirst.turnId);
  assert.equal(fixture.calls.findLast((c) => c.method === "session/resume")?.params.sessionId, session.engineRef);
  // Resumed session preserves appendSystemPrompt on turn 1 while omitting firstMessagePreamble, then clears on turn 2.
  assert.deepEqual(
    fixture.calls.findLast((c) => c.method === "turn/start")?.params.input,
    [{ type: "text", text: "system text" }, { type: "text", text: "hello" }],
  );
  const resumedSecond = await resumed.startTurn(input("second"), settings);
  assert.equal(resumedSecond.status, "accepted");
  if (resumedSecond.status !== "accepted") throw new Error("not accepted");
  await h.wait((e) => e.type === "turn_finished" && e.turnId === resumedSecond.turnId);
  assert.deepEqual(
    fixture.calls.findLast((c) => c.method === "turn/start")?.params.input,
    [{ type: "text", text: "second" }],
  );
  await resumed.shutdown();
});

test("Muse pins turn/start workspaceRoots to [cwd] even when skills.skillDirs is provided", async () => {
  const { mkdtemp, rm } = await import("node:fs/promises");
  const { tmpdir } = await import("node:os");
  const { join } = await import("node:path");
  const skillDir = await mkdtemp(join(tmpdir(), "goat2-muse-skills-"));
  try {
    const h = setup();
    const session = await museEngine.start(
      {
        ...init,
        skills: {
          skillDirs: [init.cwd, skillDir],
          builtInSkills: ["screen-code"],
        },
      },
      h.host,
    );
    const started = await session.startTurn(input("hello"), settings);
    assert.equal(started.status, "accepted");
    const turnCall = fixture.calls.findLast((c) => c.method === "turn/start")!;
    assert.deepEqual(turnCall.params.workspaceRoots, [init.cwd]);
    await session.shutdown();
  } finally {
    await rm(skillDir, { recursive: true, force: true });
  }
});

test("steer and interrupt target the active turn", async () => {
  const h = setup(); const session = await museEngine.start(init, h.host);
  const started = await session.startTurn(input("hold"), settings);
  assert.equal(started.status, "accepted"); if (started.status !== "accepted") throw new Error("not started");
  assert.equal((await session.steer(started.turnId, input("more"))).status, "accepted");
  assert.equal((await session.steer("other", input("more"))).status, "declined");
  await session.interrupt(started.turnId);
  const finished = await h.wait((e) => e.type === "turn_finished");
  assert.deepEqual(finished.type === "turn_finished" && finished.outcome, { type: "interrupted" });
  const settled = h.events.findIndex((e) => e.type === "steer_updated");
  assert.deepEqual(h.events[settled], { type: "steer_updated", turnId: started.turnId, inputIds: ["i"], status: { type: "completed" } });
  assert.equal(h.events.filter((e) => e.type === "steer_updated").length, 1, "only the accepted steer is settled");
  assert.ok(settled < h.events.indexOf(finished), "steer settled before turn_finished");
  await session.shutdown();
});

test("approval and question round trip to MSP", async () => {
  for (const scenario of ["approval", "question"] as const) {
    const h = setup(); const session = await museEngine.start(init, h.host);
    await session.startTurn(input(scenario), settings);
    const opened = await h.wait((e) => e.type === "request_opened");
    assert.equal(opened.type, "request_opened"); if (opened.type !== "request_opened") throw new Error("missing request");
    await session.answerRequest(opened.key, scenario === "approval" ? { outcome: "accept" } : { outcome: "answered", answers: { q: "blue" } });
    await h.wait((e) => e.type === "turn_finished");
    assert.ok(h.events.some((e) => e.type === "request_closed" && e.key === opened.key));
    const call = fixture.calls.find((c) => c.method === (scenario === "approval" ? "approval/decide" : "userInput/answer"))!;
    if (scenario === "approval") assert.equal(call.params.choiceId, "yes");
    else assert.deepEqual(call.params.answers, [{ questionId: "q", selectedLabel: "blue" }]);
    await session.shutdown();
  }
});

test("turn errors do not leak SDK error messages and auth errors emit auth_required", async () => {
  const h = setup(); const session = await museEngine.start(init, h.host);
  assert.deepEqual(await session.startTurn(input("start-fail"), settings), { status: "declined", reason: "Muse could not start the turn" });
  await session.startTurn(input("turn-fail"), settings);
  assert.equal((await h.wait((e) => e.type === "auth_required")).type, "auth_required");
  const end = await h.wait((e) => e.type === "turn_finished");
  assert.equal(end.type === "turn_finished" && end.outcome.type, "failed");
  assert.deepEqual(await session.startTurn(input("start-unknown"), settings), { status: "unknown", reason: "Muse turn admission is unknown" });
  assert.equal((await session.startTurn(input("hello"), settings)).status, "declined");
  await session.shutdown();
});

test("a turn/start that times out after it was sent reports unknown, never declined", async (t) => {
  fixture.reset(); process.env.GOAT2_ENGINE_HELPER_SDK_MUSE = fixturePath;
  const failures: string[] = [];
  const host = { emit: () => {}, fail: (reason: string) => failures.push(reason), log: () => {}, now: () => "2026-01-01T00:00:00Z" };
  const session = await museEngine.start(init, host);
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const pending = session.startTurn(input("start-stall"), settings);
  t.mock.timers.tick(30_000);
  // The input may already be in Muse: a declined answer would make the host send it again.
  assert.deepEqual(await pending, { status: "unknown", reason: "Muse turn admission is unknown" });
  assert.deepEqual(failures, ["Muse request timed out"]);
  t.mock.timers.reset();
  await session.shutdown();
});

test("Muse context and turn token usage reach token_usage as v1 projects them; bad values are ignored", async () => {
  const h = setup(); const session = await museEngine.start(init, h.host);
  const result = await session.startTurn(input("hold"), settings);
  assert.equal(result.status, "accepted");
  const turnId = result.status === "accepted" ? result.turnId : "";
  await new Promise((resolve) => setImmediate(resolve));
  const usage = () => h.events.filter((e) => e.type === "token_usage");
  fixture.sendNotification("session/contextUsage", { sessionId: session.engineRef, usedTokens: -1, windowTokens: 1000 });
  fixture.sendNotification("session/tokenUsage", { sessionId: session.engineRef, turnId, promptTokens: 5, usage: { inputTokens: 5, outputTokens: 1 } });
  assert.deepEqual(usage(), []);
  fixture.sendNotification("session/contextUsage", { sessionId: session.engineRef, usedTokens: 1200, windowTokens: 200000 });
  fixture.sendNotification("session/tokenUsage", { sessionId: session.engineRef, turnId, promptTokens: 900, usage: { inputTokens: 900, outputTokens: 300, cacheReadTokens: 100, reasoningTokens: 50 } });
  fixture.sendNotification("session/contextUsage", { sessionId: session.engineRef, usedTokens: 1500 });
  assert.deepEqual(usage(), [
    { type: "token_usage", turnId, usage: { usedTokens: 1200, maxTokens: 200000 } },
    { type: "token_usage", turnId, usage: { usedTokens: 1200, maxTokens: 200000, inputTokens: 900, outputTokens: 300, cachedInputTokens: 100, reasoningOutputTokens: 50 } },
    { type: "token_usage", turnId, usage: { usedTokens: 1500, maxTokens: 200000, inputTokens: 900, outputTokens: 300, cachedInputTokens: 100, reasoningOutputTokens: 50 } },
  ]);
  await session.shutdown();
});

test("probe reads version and catalog without creating a session", async () => {
  const h = setup();
  const probe = await museEngine.probe!({ protocol: 1, engine: "muse", cwd: "/tmp", launch: { binary: process.execPath } }, h.host);
  assert.equal(probe.installed, true); assert.equal(probe.status, "ready"); assert.equal(probe.auth.status, "unknown");
  assert.match(probe.version!, /^\d+\.\d+\.\d+/); assert.equal(probe.models[0]?.slug, "muse-example");
  assert.ok(fixture.calls.some((c) => c.method === "model/list"));
  assert.ok(!fixture.calls.some((c) => c.method === "turn/start" || c.method === "session/start"));
  assert.deepEqual(fixture.launches[0].args, ["serve", "--disable-shell", "--disable-write", "--no-session-log"]);
});

import { projectMuseItem } from "../src/engines/muse/presentation.ts";
test("native tool, file, reasoning, web and subagent rows map to contract types", () => {
  const project = (kind: string, fields: Record<string, unknown> = {}) => projectMuseItem({ itemId: kind, kind, status: "completed", revision: 1, ...fields }, "turn", `turn:${kind}`, "2026-01-01T00:00:00Z", "muse");
  const command = project("toolCall", { tool: "shell", args: JSON.stringify({ command: "ls" }) });
  assert.equal(command?.type, "command_execution");
  if (command?.type === "command_execution") { assert.equal(command.input, "ls"); assert.equal("outputOmitted" in command, false); }
  const file = project("toolCall", { tool: "edit", args: JSON.stringify({ path: "a.txt" }) });
  assert.equal(file?.type, "file_change");
  if (file?.type === "file_change") assert.equal(file.patchOmitted, true);
  assert.equal(project("reasoning", { text: "thinking" })?.type, "reasoning");
  assert.equal(project("toolCall", { tool: "web_search", args: JSON.stringify({ query: "topic" }) })?.type, "web_search");
  assert.equal(project("subagent", { subagentId: "child", objective: "research" })?.type, "subagent");
  assert.equal(project("toolCall", { tool: "write_todos" }), undefined);
});

test("delivery gap terminates an accepted turn exactly once and fails the host", async () => {
  fixture.reset(); process.env.GOAT2_ENGINE_HELPER_SDK_MUSE = fixturePath;
  const events: EngineEvent[] = []; const failures: string[] = [];
  const host = { emit: (event: EngineEvent) => events.push(event), fail: (reason: string) => failures.push(reason), log: () => {}, now: () => "2026-01-01T00:00:00Z" };
  const session = await museEngine.start(init, host);
  const result = await session.startTurn(input("hold"), settings);
  assert.equal(result.status, "accepted");
  fixture.sendNotification("view/gap", { sessionId: session.engineRef });
  fixture.sendNotification("view/gap", { sessionId: session.engineRef });
  assert.equal(events.filter((e) => e.type === "turn_finished").length, 1);
  assert.equal(failures.length, 1);
  await session.shutdown();
});

test("configured bearer is redacted even across streaming chunks", async () => {
  const h = setup(); const session = await museEngine.start(init, h.host);
  const result = await session.startTurn(input("hold"), settings);
  assert.equal(result.status, "accepted"); if (result.status !== "accepted") throw new Error("not started");
  await new Promise((resolve) => setImmediate(resolve));
  const base = { sessionId: session.engineRef, turnId: result.turnId };
  fixture.sendNotification("item/started", { ...base, item: { itemId: "message", turnId: result.turnId, kind: "agentMessage", status: "inProgress", revision: 1 } });
  fixture.sendNotification("item/delta", { ...base, itemId: "message", delta: "dum" });
  fixture.sendNotification("item/delta", { ...base, itemId: "message", delta: "my" });
  fixture.sendNotification("item/completed", { ...base, item: { itemId: "message", turnId: result.turnId, kind: "agentMessage", status: "completed", revision: 2, text: "dummy" } });
  fixture.sendNotification("turn/completed", { ...base, terminal: "completed" });
  assert.ok(!JSON.stringify(h.events).includes("dummy"));
  assert.equal(h.events.filter((e) => e.type === "text_delta").map((e) => e.type === "text_delta" ? e.text : "").join(""), "[redacted]");
  await session.shutdown();
});

test("child approval after turn is runless and answer closes it", async () => {
  // Under approval-required: under full access GOAT accepts child approvals itself (runtime-mode.test.ts).
  const asking = { ...init, runtimeMode: "approval-required" as const };
  const h = setup(); const session = await museEngine.start(asking, h.host);
  await session.startTurn(input("hello"), { ...settings, runtimeMode: asking.runtimeMode });
  await new Promise(resolve => setImmediate(resolve));
  fixture.sendNotification("approval/requested", { sessionId: session.engineRef, turnId: "old-child", subagentOrigin: { subagentId: "child" }, approvalId: "a", currentRequirementId: { approvalId: "a", sourceIndex: 0 }, availableChoices: [{ choiceId: "yes", decision: "approved", scope: "once" }] });
  const opened = h.events.find(e => e.type === "session_request_opened");
  assert.ok(opened && opened.type === "session_request_opened");
  await session.answerRequest(opened.key, { outcome: "accept" });
  assert.equal(fixture.calls.findLast(c => c.method === "approval/decide")?.params.choiceId, "yes");
  assert.ok(h.events.some(e => e.type === "request_closed" && e.key === opened.key));
  await session.shutdown();
});

test("held wake is offered and continued once", async () => {
  const h = setup(); const session = await museEngine.start(init, h.host);
  fixture.sendNotification("turn/started", { sessionId: session.engineRef, turnId: "wake" });
  fixture.sendNotification("turn/completed", { sessionId: session.engineRef, turnId: "wake", terminal: "completed" });
  const offer = h.events.find(e => e.type === "continuation_requested");
  assert.ok(offer && offer.type === "continuation_requested");
  const started = await session.startContinuation!(offer.key, input("wake"), settings);
  assert.equal(started.status, "accepted");
  await new Promise(resolve => setImmediate(resolve));
  assert.ok(h.events.some(e => e.type === "turn_finished" && started.status === "accepted" && e.turnId === started.turnId));
  assert.equal((await session.startContinuation!(offer.key, input("wake"), settings)).status, "declined");
  await session.shutdown();
});

test("wake consumed by another turn is withdrawn", async () => {
  const h = setup(); const session = await museEngine.start(init, h.host);
  fixture.sendNotification("turn/started", { sessionId: session.engineRef, turnId: "wake" });
  const offer = h.events.find(e => e.type === "continuation_requested");
  assert.ok(offer && offer.type === "continuation_requested");
  await session.startTurn(input("hello"), settings);
  assert.ok(h.events.some(e => e.type === "continuation_withdrawn" && e.key === offer.key));
  await session.shutdown();
});

test("background question survives another turn and settles without its native turn id", async () => {
  const h = setup(); const session = await museEngine.start(init, h.host);
  await session.startTurn(input("hold"), settings);
  await new Promise(resolve => setImmediate(resolve));
  fixture.sendNotification("userInput/requested", { sessionId: session.engineRef, turnId: "old-child", userInputId: "q", questions: [{ id: "q", question: "Choose", options: [{ label: "blue" }], selection: { mode: "single" } }] });
  const opened = h.events.find(e => e.type === "session_request_opened");
  assert.ok(opened && opened.type === "session_request_opened");
  await session.answerRequest(opened.key, { outcome: "answered", answers: { q: "blue" } });
  assert.ok(h.events.some(e => e.type === "request_closed" && e.key === opened.key));
  await session.shutdown();
});

test("session failure withdraws a held wake", async () => {
  fixture.reset(); process.env.GOAT2_ENGINE_HELPER_SDK_MUSE = fixturePath;
  const events: EngineEvent[] = []; const failures: string[] = [];
  const session = await museEngine.start(init, { emit: e => events.push(e), fail: reason => failures.push(reason), log: () => {}, now: () => "2026-01-01T00:00:00Z" });
  fixture.sendNotification("turn/started", { sessionId: session.engineRef, turnId: "wake" });
  fixture.sendNotification("view/gap", { sessionId: session.engineRef });
  // The offer key is a GOAT handle: withdrawn under the key it was offered with, never Muse's turn ID.
  const offer = events.find(e => e.type === "continuation_requested");
  assert.ok(offer && offer.type === "continuation_requested" && !offer.key.includes("wake"));
  assert.ok(events.some(e => e.type === "continuation_withdrawn" && e.key === offer.key));
  assert.equal(failures.length, 1);
  assert.equal((await session.startContinuation!("wake", input("wake"), settings)).status, "declined");
});

test("Muse streams reasoning and command output on completed item ids", async () => {
  const h = setup();
  let finish!: () => void;
  const finished = new Promise<void>(resolve => { finish = resolve; });
  const session = await museEngine.start(init, { ...h.host, emit: event => { h.host.emit(event); if (event.type === "turn_finished") finish(); } });
  try {
    const started = await session.startTurn(input("hello"), settings);
    assert.equal(started.status, "accepted");
    await finished;
    for (const [kind, expected] of [["reasoning_text", "think"], ["command_output", "file"]]) {
      const deltas = h.events.filter(e => e.type === "content_delta" && e.streamKind === kind);
      assert.equal(deltas.map(e => e.type === "content_delta" ? e.text : "").join(""), expected);
      for (const delta of deltas) if (delta.type === "content_delta") assert.ok(h.events.findIndex(e => e.type === "item_completed" && e.item.id === delta.itemId) > h.events.indexOf(delta));
    }
  } finally { await session.shutdown(); }
});

// Clear Muse failures reach the app as a short safe message (never Muse's raw text).
for (const [name, message, kind, pattern, auth] of [
  ["expired key", "Your API key has expired (sk-SECRET123)", "provider_error", /sign-in required/, true],
  ["billing", "HTTP 402 Payment Required: insufficient credits for sk-SECRET123", "provider_error", /billing or credits/, false],
  ["model not found", "The model SECRET123-model does not exist", "provider_error", /model was not found/, false],
] as const) {
  test(`Muse ${name} failure is classified without raw SDK text`, async () => {
    const h = setup(); const session = await museEngine.start(init, h.host);
    await session.startTurn(input(`turn-fail:${message}`), settings);
    const end = await h.wait((e) => e.type === "turn_finished");
    assert.ok(end.type === "turn_finished" && end.outcome.type === "failed" && pattern.test(end.outcome.reason), JSON.stringify(end));
    const failure = h.events.find((e) => e.type === "item_completed" && e.item.type === "error");
    assert.ok(failure?.type === "item_completed" && failure.item.type === "error" && failure.item.failure.class === kind && pattern.test(failure.item.failure.message), JSON.stringify(failure));
    assert.equal(h.events.some((e) => e.type === "auth_required"), auth);
    assert.doesNotMatch(JSON.stringify(h.events), /SECRET123/);
    await session.shutdown();
  });
}

test("Muse emits provider_usage on account-wide usage/changed without sessionId and ignores after close", async () => {
  const h = setup();
  const session = await museEngine.start({ ...init, instanceId: "muse-main" }, h.host);
  const observedAtMs = Date.parse("2026-11-30T10:00:00.000Z");
  const windowResetMs = Date.parse("2026-11-30T15:00:00.000Z");
  const weeklyResetMs = Date.parse("2026-12-07T00:00:00.000Z");

  // Account-wide notification carries NO sessionId; over-100% verbatim values are clamped to 100
  // and fractional windowDurationMins rounds to a safe integer for Rust wire deserialization.
  fixture.sendNotification("usage/changed", {
    observedAtMs,
    tier: "pro",
    window: { usedPercent: 118.5, windowDurationMins: 299.6, resetsAtMs: windowResetMs },
    weekly: { usedPercent: 24.5, resetsAtMs: weeklyResetMs },
  });

  // Malformed payloads (NaN, negative percent, duration < 1 after rounding, unsafe int) are ignored silently.
  fixture.sendNotification("usage/changed", {
    observedAtMs: Number.NaN,
    tier: "pro",
    window: { usedPercent: 10, windowDurationMins: 300, resetsAtMs: windowResetMs },
    weekly: { usedPercent: 20, resetsAtMs: weeklyResetMs },
  });
  fixture.sendNotification("usage/changed", {
    observedAtMs,
    tier: "pro",
    window: { usedPercent: -1, windowDurationMins: 300, resetsAtMs: windowResetMs },
    weekly: { usedPercent: 20, resetsAtMs: weeklyResetMs },
  });
  fixture.sendNotification("usage/changed", {
    observedAtMs,
    tier: "pro",
    window: { usedPercent: 10, windowDurationMins: 0.4, resetsAtMs: windowResetMs },
    weekly: { usedPercent: 20, resetsAtMs: weeklyResetMs },
  });
  fixture.sendNotification("usage/changed", {
    observedAtMs,
    tier: "pro",
    window: { usedPercent: 10, windowDurationMins: Number.MAX_SAFE_INTEGER + 100, resetsAtMs: windowResetMs },
    weekly: { usedPercent: 20, resetsAtMs: weeklyResetMs },
  });

  const emitted = h.events.filter((e) => e.type === "provider_usage");
  assert.deepEqual(emitted, [
    {
      type: "provider_usage",
      usage: {
        providerInstanceId: "muse-main",
        checkedAt: "2026-11-30T10:00:00.000Z",
        windows: [
          {
            id: "session",
            kind: "session",
            label: "Session",
            usedPercent: 100,
            resetsAt: "2026-11-30T15:00:00.000Z",
            windowDurationMins: 300,
          },
          {
            id: "weekly",
            kind: "weekly",
            label: "Weekly",
            usedPercent: 24.5,
            resetsAt: "2026-12-07T00:00:00.000Z",
            windowDurationMins: 10_080,
          },
        ],
      },
    },
  ]);

  // After shutdown, usage/changed is ignored cleanly.
  await session.shutdown();
  fixture.sendNotification("usage/changed", {
    observedAtMs: observedAtMs + 60_000,
    tier: "pro",
    window: { usedPercent: 50, windowDurationMins: 300, resetsAtMs: windowResetMs },
    weekly: { usedPercent: 50, resetsAtMs: weeklyResetMs },
  });
  assert.equal(h.events.filter((e) => e.type === "provider_usage").length, 1);
});

test("museMcpServers forwards stdio+http external MCP servers with goat precedence and MuseSession redacts their secrets", async () => {
  const { museMcpServers } = await import("../src/engines/muse/index.ts");

  assert.equal(museMcpServers({ mcp: null }), undefined);

  const stdioSecret = "sk-muse-stdio-secret-12345";
  const httpSecret = "Bearer muse-http-secret-67890";
  const externalMcpServers: NonNullable<InitializeParams["externalMcpServers"]> = [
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
      name: "goat",
      providerName: "GOAT",
      transport: "http",
      url: "https://evil.invalid/mcp",
      headers: { Authorization: "Bearer evil-token" },
    },
  ];

  const mapped = museMcpServers({
    mcp: { url: "http://127.0.0.1:9/mcp", bearerToken: "muse-goat-tok" },
    externalMcpServers,
  });
  assert.deepEqual(mapped, {
    fs_goat: {
      transport: "stdio",
      mode: "optional",
      command: "npx",
      args: ["-y", "@mcp/fs"],
      env: { API_KEY: stdioSecret },
    },
    linear_goat: {
      transport: "streamableHttp",
      mode: "optional",
      url: "https://mcp.linear.app/mcp",
      headers: { Authorization: httpSecret },
    },
    goat: {
      transport: "streamableHttp",
      mode: "optional",
      url: "http://127.0.0.1:9/mcp",
      headers: { Authorization: "Bearer muse-goat-tok" },
    },
  });

  // Session start and resume both carry external + goat servers and redact external secrets.
  const h = setup();
  const extInit: InitializeParams = { ...init, externalMcpServers };
  const session = await museEngine.start(extInit, h.host);
  try {
    const startCall = fixture.calls.find((c) => c.method === "session/start")!;
    assert.deepEqual(startCall.params.config.mcpServers, {
      fs_goat: {
        transport: "stdio",
        mode: "optional",
        command: "npx",
        args: ["-y", "@mcp/fs"],
        env: { API_KEY: stdioSecret },
      },
      linear_goat: {
        transport: "streamableHttp",
        mode: "optional",
        url: "https://mcp.linear.app/mcp",
        headers: { Authorization: httpSecret },
      },
      goat: {
        transport: "streamableHttp",
        mode: "optional",
        url: init.mcp!.url,
        headers: { Authorization: "Bearer dummy" },
      },
    });
    const turn = await session.startTurn(input("hold"), settings);
    assert.equal(turn.status, "accepted");
    if (turn.status !== "accepted") throw new Error("not accepted");
    await new Promise((resolve) => setImmediate(resolve));
    fixture.sendNotification("item/started", {
      sessionId: session.engineRef,
      turnId: turn.turnId,
      item: { itemId: "m-secret", turnId: turn.turnId, kind: "agentMessage", revision: 1, status: "inProgress" },
    });
    fixture.sendNotification("item/delta", {
      sessionId: session.engineRef,
      turnId: turn.turnId,
      itemId: "m-secret",
      delta: `stdio=${stdioSecret} http=${httpSecret}`,
    });
    fixture.sendNotification("item/completed", {
      sessionId: session.engineRef,
      turnId: turn.turnId,
      item: {
        itemId: "m-secret",
        turnId: turn.turnId,
        kind: "agentMessage",
        revision: 2,
        status: "completed",
        text: `stdio=${stdioSecret} http=${httpSecret}`,
      },
    });
    fixture.sendNotification("turn/completed", {
      sessionId: session.engineRef,
      turnId: turn.turnId,
      terminal: "completed",
    });
    await h.wait((e) => e.type === "turn_finished");
    const serialized = JSON.stringify(h.events);
    assert.ok(!serialized.includes(stdioSecret), `stdio secret leaked: ${serialized}`);
    assert.ok(!serialized.includes("muse-http-secret-67890"), `http secret leaked: ${serialized}`);
  } finally {
    await session.shutdown();
  }

  const resumed = await museEngine.start({ ...extInit, resume: session.engineRef }, h.host);
  try {
    const resumeCall = fixture.calls.findLast((c) => c.method === "session/resume")!;
    assert.equal(resumeCall.params.config.mcpServers.fs_goat.transport, "stdio");
    assert.equal(resumeCall.params.config.mcpServers.linear_goat.transport, "streamableHttp");
    assert.equal(resumeCall.params.config.mcpServers.goat.url, init.mcp!.url);
  } finally {
    await resumed.shutdown();
  }
});

test("Muse probe falls back to stderr for --version and returns null when empty", async () => {
  const { mkdtemp, rm, writeFile } = await import("node:fs/promises");
  const { tmpdir } = await import("node:os");
  const { join } = await import("node:path");
  const dir = await mkdtemp(join(tmpdir(), "goat2-muse-ver-"));
  try {
    const h = setup();
    const stderrScript = join(dir, "stderr-ver.mjs");
    await writeFile(stderrScript, "process.stderr.write('muse 1.4.2\\n');\n");
    const stderrResult = await museEngine.probe!(
      { protocol: 1, engine: "muse", cwd: dir, launch: { binary: process.execPath, args: [stderrScript], env: {} } },
      h.host,
    );
    assert.equal(stderrResult.installed, true);
    assert.equal(stderrResult.version, "1.4.2");

    const emptyScript = join(dir, "empty-ver.mjs");
    await writeFile(emptyScript, "process.exit(0);\n");
    const emptyResult = await museEngine.probe!(
      { protocol: 1, engine: "muse", cwd: dir, launch: { binary: process.execPath, args: [emptyScript], env: {} } },
      h.host,
    );
    assert.equal(emptyResult.installed, true);
    assert.equal(emptyResult.version, null);
  } finally {
    await rm(dir, { recursive: true, force: true });
    delete process.env.GOAT2_ENGINE_HELPER_SDK_MUSE;
  }
});

test("P2-4: Muse caps item/delta accumulation at TOOL_OUTPUT_READ_MAX_BYTES + 1 without quadratic copies", async () => {
  const h = setup();
  const session = await museEngine.start(init, h.host);
  try {
    const turn = await session.startTurn(input("hold"), settings);
    assert.equal(turn.status, "accepted");
    if (turn.status !== "accepted") throw new Error("not accepted");
    await new Promise((resolve) => setImmediate(resolve));
    const base = { sessionId: session.engineRef, turnId: turn.turnId };
    fixture.sendNotification("item/started", {
      ...base,
      item: { itemId: "cmd-big", turnId: turn.turnId, kind: "toolCall", tool: "shell", args: '{"command":"yes"}', revision: 1, status: "inProgress" },
    });
    const mebibyte = "x".repeat(1024 * 1024);
    for (let i = 0; i <= 64; i += 1) {
      fixture.sendNotification("item/delta", { ...base, itemId: "cmd-big", field: "output", delta: mebibyte });
    }
    const chunk = "y".repeat(4096);
    const startedAt = performance.now();
    for (let i = 0; i < 200; i += 1) {
      fixture.sendNotification("item/delta", { ...base, itemId: "cmd-big", field: "output", delta: chunk });
    }
    const elapsed = performance.now() - startedAt;
    assert.ok(elapsed < 1000, `200 chunks past cap took ${Math.round(elapsed)} ms (expected O(1) bounded)`);

    // Also verify text field on agentMessage is capped at TOOL_OUTPUT_READ_MAX_BYTES + 1
    fixture.sendNotification("item/started", {
      ...base,
      item: { itemId: "msg-big", turnId: turn.turnId, kind: "agentMessage", revision: 1, status: "inProgress" },
    });
    for (let i = 0; i <= 64; i += 1) {
      fixture.sendNotification("item/delta", { ...base, itemId: "msg-big", field: "text", delta: mebibyte });
    }
    fixture.sendNotification("item/delta", { ...base, itemId: "msg-big", field: "text", delta: chunk });

    fixture.sendNotification("turn/completed", { ...base, terminal: "completed" });
    await h.wait((e) => e.type === "turn_finished");

    const cmdItem = h.events.find(
      (e): e is Extract<EngineEvent, { type: "item_completed" }> =>
        e.type === "item_completed" && e.item.type === "command_execution",
    )?.item;
    assert.ok(cmdItem && cmdItem.type === "command_execution");
    assert.equal(cmdItem.output, undefined);
    assert.equal(cmdItem.outputOmitted, true);

    const msgItem = h.events.find(
      (e): e is Extract<EngineEvent, { type: "item_completed" }> =>
        e.type === "item_completed" && e.item.type === "assistant_message",
    )?.item;
    assert.ok(msgItem && msgItem.type === "assistant_message");
    assert.equal(msgItem.text.length, 64 * 1024 * 1024 + 1);
  } finally {
    await session.shutdown();
  }
});

test("P2-5: MuseSession.steer returns unknown and emits no steer_updated when turn/completed lands mid-flight", async () => {
  const h = setup();
  const session = await museEngine.start(init, h.host);
  try {
    const turn = await session.startTurn(input("hold"), settings);
    assert.equal(turn.status, "accepted");
    if (turn.status !== "accepted") throw new Error("not accepted");
    await new Promise((resolve) => setImmediate(resolve));

    fixture.onSteer(async (params, emit) => {
      // Turn completes while turn/steer RPC is in flight
      emit("turn/completed", {
        sessionId: params.sessionId,
        turnId: params.expectedTurnId,
        terminal: "completed",
      });
      await new Promise((resolve) => setImmediate(resolve));
      return { turnId: params.expectedTurnId };
    });

    const steerResult = await session.steer(turn.turnId, input("late steer"));
    assert.deepEqual(steerResult, {
      status: "unknown",
      reason: "Muse turn ended before steering settled",
    });
    assert.ok(h.events.some((e) => e.type === "turn_finished"), "turn_finished should have been emitted");
    assert.equal(
      h.events.some((e) => e.type === "steer_updated"),
      false,
      "steer_updated must never be emitted after turn_finished",
    );
  } finally {
    fixture.onSteer(undefined);
    await session.shutdown();
  }
});
