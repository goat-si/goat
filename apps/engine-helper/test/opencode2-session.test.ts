import assert from "node:assert/strict";
import { test } from "node:test";
import type { EngineEvent, InitializeParams, TurnSettings } from "../src/protocol.ts";
import { OpenCode2Session } from "../src/engines/opencode2/session.ts";
import { scriptedRuntime } from "./fakes/opencode2-session.ts";
import { opencodeEngine } from "../src/engines/opencode/index.ts";
import { fileURLToPath } from "node:url";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
const modelSelection = { instanceId: "opencode", model: "test/model" };
const settings: TurnSettings = { modelSelection, runtimeMode: "full-access" };
const params: InitializeParams = { protocol: 1, engine: "opencode", threadId: "thread-v2", cwd: "/tmp", resume: null, modelSelection, runtimeMode: "full-access", mcp: null, instructions: null, launch: null };
const tick = () => new Promise<void>((resolve) => setImmediate(resolve));
function hostFor(events: EngineEvent[], failures: string[] = []) { return { emit(event: EngineEvent) { events.push(event); }, log() {}, fail(reason: string) { failures.push(reason); }, now: () => "2026-01-01T00:00:00Z" }; }
const input = (id: string, text: string) => [{ inputId: id, text, attachments: [] }];

test("out of turn native requests can be answered and closed", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [], failures: string[] = [];
  const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events, failures));
  try {
    fake.emit("permission.asked", { id: "outside-p", sessionID: session.engineRef, action: "shell", resources: ["*"], save: ["*"] });
    fake.emit("form.created", { form: { id: "outside-q", sessionID: session.engineRef, title: "Q", fields: [{ key: "answer", type: "string" }] } }); await tick();
    assert.equal(events.filter((event) => event.type === "session_request_opened").length, 2);
    await session.answerRequest("outside-p", { outcome: "accept" });
    await session.answerRequest("outside-q", { outcome: "answered", answers: { answer: "yes" } });
    assert.equal(events.filter((event) => event.type === "request_closed").length, 2);
    assert.deepEqual(failures, []);
  } finally { await session.shutdown(); }
});

test("a child named by a held wake can open an out-of-turn request", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [];
  const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events));
  try {
    fake.emit("session.execution.started", { sessionID: session.engineRef });
    fake.emit("session.tool.input.started", { sessionID: session.engineRef, assistantMessageID: "m", id: "task", name: "subagent" });
    fake.emit("session.tool.progress", { sessionID: session.engineRef, assistantMessageID: "m", id: "task", metadata: { sessionID: "child" } });
    fake.emit("form.created", { form: { id: "child-q", sessionID: "child", title: "Q", fields: [{ key: "answer", type: "string" }] } }); await tick();
    assert.ok(events.some((event) => event.type === "session_request_opened" && event.key === "child-q"));
    await session.answerRequest("child-q", { outcome: "answered", answers: { answer: "yes" } });
    assert.ok(events.some((event) => event.type === "request_closed" && event.key === "child-q"));
  } finally { await session.shutdown(); }
});

test("autonomous execution is offered and replayed as a continuation", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [], failures: string[] = [];
  const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events, failures));
  try {
    fake.emit("session.execution.started", { sessionID: session.engineRef });
    fake.emit("session.text.delta", { sessionID: session.engineRef, assistantMessageID: "wake-m", ordinal: 0, delta: "background result" });
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await tick();
    const offer = events.find((event) => event.type === "continuation_requested");
    assert.ok(offer && offer.type === "continuation_requested");
    assert.equal((await session.startContinuation("missing", [], settings)).status, "declined");
    const result = await session.startContinuation(offer.key, input("wake-input", offer.text), settings);
    assert.equal(result.status, "accepted"); await tick();
    assert.ok(events.some((event) => event.type === "text_delta" && event.text === "background result"));
    assert.ok(events.some((event) => event.type === "turn_finished" && event.outcome.type === "done"));
    assert.deepEqual(failures, []);
  } finally { await session.shutdown(); }
});

test("shutdown withdraws a pending continuation", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [];
  const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events));
  fake.emit("session.execution.started", { sessionID: session.engineRef }); await tick();
  const offer = events.find((event) => event.type === "continuation_requested");
  assert.ok(offer && offer.type === "continuation_requested");
  await session.shutdown();
  assert.ok(events.some((event) => event.type === "continuation_withdrawn" && event.key === offer.key));
  assert.equal((await session.startContinuation(offer.key, [], settings)).status, "declined");
});

test("native root deletion withdraws its pending continuation", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [], failures: string[] = [];
  const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events, failures));
  try {
    fake.emit("session.execution.started", { sessionID: session.engineRef }); await tick();
    const offer = events.find((event) => event.type === "continuation_requested"); assert.ok(offer?.type === "continuation_requested");
    fake.emit("session.deleted", { sessionID: session.engineRef }); await tick();
    assert.ok(events.some((event) => event.type === "continuation_withdrawn" && event.key === offer.key));
    assert.equal((await session.startContinuation(offer.key, input("wake", offer.text), settings)).status, "declined"); assert.equal(failures.length, 1);
  } finally { await session.shutdown(); }
});

test("separate autonomous executions retain their wake ordering", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [], failures: string[] = [];
  const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events, failures));
  try {
    for (const text of ["first", "second"]) {
      fake.emit("session.execution.started", { sessionID: session.engineRef });
      fake.emit("session.text.delta", { sessionID: session.engineRef, assistantMessageID: text, ordinal: 0, delta: text });
      fake.emit("session.execution.succeeded", { sessionID: session.engineRef });
    }
    await tick();
    const offers = events.filter((event) => event.type === "continuation_requested"); assert.equal(offers.length, 2);
    assert.equal((await session.startContinuation(offers[0]!.key, input("first", offers[0]!.text), settings)).status, "accepted"); await tick();
    assert.equal((await session.startContinuation(offers[1]!.key, input("second", offers[1]!.text), settings)).status, "accepted"); await tick();
    assert.deepEqual(events.flatMap((event) => event.type === "text_delta" ? [event.text] : []), ["first", "second"]);
    assert.deepEqual(failures, []);
  } finally { await session.shutdown(); }
});

test("the latest offered wake replays earlier held output before its own", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [];
  const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events));
  try {
    for (const text of ["first", "second"]) {
      fake.emit("session.execution.started", { sessionID: session.engineRef });
      fake.emit("session.text.ended", { sessionID: session.engineRef, assistantMessageID: text, ordinal: 0, text });
      fake.emit("session.execution.succeeded", { sessionID: session.engineRef });
    }
    await tick(); const offers = events.filter((event) => event.type === "continuation_requested"); assert.equal(offers.length, 2);
    assert.equal((await session.startContinuation(offers[1]!.key, input("wake", offers[1]!.text), settings)).status, "accepted"); await tick();
    assert.deepEqual(events.flatMap((event) => event.type === "text_delta" ? [event.text] : []), ["first", "second"]);
    assert.equal(events.filter((event) => event.type === "turn_finished").length, 1);
    assert.equal((await session.startContinuation(offers[0]!.key, [], settings)).status, "declined");
  } finally { await session.shutdown(); }
});

test("an earlier detached child does not fail a later parent turn", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [], failures: string[] = [];
  const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events, failures));
  try {
    const first = await session.startTurn(input("a", "hold"), settings); assert.equal(first.status, "accepted"); await tick();
    fake.emit("session.tool.input.started", { sessionID: session.engineRef, assistantMessageID: "m", id: "task", name: "subagent" });
    fake.emit("session.tool.called", { sessionID: session.engineRef, assistantMessageID: "m", id: "task", input: { prompt: "inspect", background: true }, executed: true });
    fake.emit("session.tool.success", { sessionID: session.engineRef, assistantMessageID: "m", id: "task", executed: true, content: [{ type: "text", text: "started" }], metadata: { sessionID: "child", status: "running" } });
    fake.emit("session.execution.started", { sessionID: "child" }); fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await tick();
    assert.equal((await session.startTurn(input("b", "hold"), settings)).status, "accepted"); await tick();
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await tick();
    assert.equal(events.filter((event) => event.type === "turn_finished" && event.outcome.type === "done").length, 2); assert.deepEqual(failures, []);
  } finally { await session.shutdown(); }
});

test("a wake terminal during prompt admission cannot finish the new user turn", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [], failures: string[] = [];
  const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events, failures));
  try {
    fake.emit("session.execution.started", { sessionID: session.engineRef }); await tick();
    const gate = fake.holdPrompt(); const starting = session.startTurn(input("i", "hold"), settings); await gate.reached;
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await tick(); gate.release();
    const turn = await starting; assert.equal(turn.status, "accepted"); await tick();
    assert.equal(events.filter((event) => event.type === "turn_finished").length, 0);
    fake.emit("session.execution.started", { sessionID: session.engineRef });
    fake.emit("session.text.ended", { sessionID: session.engineRef, assistantMessageID: "new", ordinal: 0, text: "answer" });
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await tick();
    assert.equal(events.filter((event) => event.type === "turn_finished" && event.outcome.type === "done").length, 1); assert.deepEqual(failures, []);
  } finally { await session.shutdown(); }
});

// OpenCode 2.0.28 run-coordinator loops over pending wakes within the same started execution.
test("a user input delivered into the running wake completes with that execution", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [], failures: string[] = [];
  const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events, failures));
  const gate = fake.holdPrompt();
  try {
    fake.emit("session.execution.started", { sessionID: session.engineRef }); await tick();
    const starting = session.startTurn(input("i", "hold"), settings); await gate.reached;
    const prompt = fake.calls.find((call) => call.method === "session.prompt")?.input as { id: string };
    fake.emit("session.inbox.delivered", { sessionID: session.engineRef, inboxID: prompt.id });
    fake.emit("session.text.ended", { sessionID: session.engineRef, assistantMessageID: "response", ordinal: 0, text: "answer" });
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await tick(); gate.release();
    const turn = await starting; assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("not admitted"); await tick();
    assert.ok(events.some((event) => event.type === "item_completed" && event.turnId === turn.turnId && event.item.type === "assistant_message" && event.item.text === "answer"));
    assert.equal(events.filter((event) => event.type === "turn_finished" && event.turnId === turn.turnId && event.outcome.type === "done").length, 1); assert.deepEqual(failures, []);
  } finally { gate.release(); await session.shutdown(); }
});

test("a user turn takes ownership of a wake that starts during admission", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [], failures: string[] = [];
  const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events, failures));
  const gate = fake.holdActive();
  try {
    const start = session.startTurn(input("user", "hello"), settings); await gate.reached;
    fake.emit("session.execution.started", { sessionID: session.engineRef });
    fake.emit("session.text.delta", { sessionID: session.engineRef, assistantMessageID: "wake-race", ordinal: 0, delta: "held" });
    fake.emit("session.text.ended", { sessionID: session.engineRef, assistantMessageID: "wake-race", ordinal: 0, text: "held" }); await tick();
    const offer = events.find((event) => event.type === "continuation_requested"); assert.ok(offer && offer.type === "continuation_requested");
    gate.release(); assert.equal((await start).status, "accepted"); await tick();
    assert.ok(events.some((event) => event.type === "continuation_withdrawn" && event.key === offer.key));
    assert.ok(events.some((event) => event.type === "text_delta" && event.text === "held"));
    assert.deepEqual(failures, []);
  } finally { gate.release(); await session.shutdown(); }
});

test("a user turn taking the latest live wake also replays earlier held wakes", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [], failures: string[] = [];
  const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events, failures));
  try {
    fake.emit("session.execution.started", { sessionID: session.engineRef });
    fake.emit("session.text.ended", { sessionID: session.engineRef, assistantMessageID: "a", ordinal: 0, text: "first" });
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef });
    fake.emit("session.execution.started", { sessionID: session.engineRef });
    fake.emit("session.text.ended", { sessionID: session.engineRef, assistantMessageID: "b", ordinal: 0, text: "second" }); await tick();
    const offers = events.filter((event) => event.type === "continuation_requested"); assert.equal(offers.length, 2);
    const turn = await session.startTurn(input("i", "hold"), settings); assert.equal(turn.status, "accepted"); await tick();
    assert.deepEqual(events.flatMap((event) => event.type === "text_delta" ? [event.text] : []), ["first", "second"]);
    assert.equal(events.filter((event) => event.type === "turn_finished").length, 0);
    for (const offer of offers) assert.ok(events.some((event) => event.type === "continuation_withdrawn" && event.key === offer.key));
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); fake.emit("session.execution.started", { sessionID: session.engineRef }); fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await tick();
    assert.equal(events.filter((event) => event.type === "turn_finished" && event.outcome.type === "done").length, 1); assert.deepEqual(failures, []);
  } finally { await session.shutdown(); }
});

test("a rejected takeover restores a wake that ended during admission", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [], failures: string[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events, failures));
  const gate = fake.holdPrompt();
  try {
    fake.emit("session.execution.started", { sessionID: session.engineRef });
    fake.emit("session.text.ended", { sessionID: session.engineRef, assistantMessageID: "a", ordinal: 0, text: "first" }); await tick();
    const starting = session.startTurn(input("i", "hold"), settings); await gate.reached;
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await tick();
    const rejected = new Error("rejected"); rejected.name = "InvalidRequestError"; fake.failPrompt(rejected); gate.release();
    assert.equal((await starting).status, "declined"); fake.failPrompt(undefined);
    fake.emit("session.execution.started", { sessionID: session.engineRef });
    fake.emit("session.text.ended", { sessionID: session.engineRef, assistantMessageID: "b", ordinal: 0, text: "second" });
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await tick();
    const offers = events.filter((event) => event.type === "continuation_requested"); assert.equal(offers.length, 2);
    assert.equal((await session.startContinuation(offers[1]!.key, input("wake", offers[1]!.text), settings)).status, "accepted"); await tick();
    assert.deepEqual(events.flatMap((event) => event.type === "text_delta" ? [event.text] : []), ["first", "second"]); assert.deepEqual(failures, []);
  } finally { gate.release(); await session.shutdown(); }
});

test("a child request after a rejected takeover remains answerable", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [], failures: string[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events, failures));
  const gate = fake.holdPrompt();
  try {
    fake.emit("session.created", { sessionID: "child", parentID: session.engineRef });
    fake.emit("session.execution.started", { sessionID: session.engineRef }); await tick();
    const starting = session.startTurn(input("i", "hold"), settings); await gate.reached;
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef });
    fake.emit("form.created", { form: { id: "child-q", sessionID: "child", title: "Q", fields: [{ key: "answer", type: "string" }] } }); await tick();
    const rejected = new Error("rejected"); rejected.name = "InvalidRequestError"; fake.failPrompt(rejected); gate.release();
    assert.equal((await starting).status, "declined"); await tick();
    assert.equal(events.filter((event) => event.type === "session_request_opened" && event.key === "child-q").length, 1);
    await session.answerRequest("child-q", { outcome: "answered", answers: { answer: "yes" } });
    assert.equal(events.filter((event) => event.type === "request_closed" && event.key === "child-q").length, 1); assert.deepEqual(failures, []);
  } finally { gate.release(); await session.shutdown(); }
});

test("a request cancelled during rejected admission is not left open", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events)); const gate = fake.holdPrompt();
  try {
    fake.emit("session.created", { sessionID: "child", parentID: session.engineRef }); fake.emit("session.execution.started", { sessionID: session.engineRef }); await tick();
    const starting = session.startTurn(input("i", "hold"), settings); await gate.reached;
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef });
    fake.emit("form.created", { form: { id: "child-q", sessionID: "child", title: "Q", fields: [{ key: "answer", type: "string" }] } });
    fake.emit("form.cancelled", { sessionID: "child", id: "child-q" }); await tick();
    const rejected = new Error("rejected"); rejected.name = "InvalidRequestError"; fake.failPrompt(rejected); gate.release(); assert.equal((await starting).status, "declined"); await tick();
    assert.equal(events.filter((event) => event.type === "session_request_opened" && event.key === "child-q").length, 1);
    assert.equal(events.filter((event) => event.type === "request_closed" && event.key === "child-q").length, 1);
    await assert.rejects(session.answerRequest("child-q", { outcome: "answered", answers: { answer: "yes" } }));
  } finally { gate.release(); await session.shutdown(); }
});

test("a live cancellation cannot overtake a recovered request", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events)); const gate = fake.holdPrompt();
  try {
    fake.emit("session.created", { sessionID: "child", parentID: session.engineRef }); fake.emit("session.execution.started", { sessionID: session.engineRef }); await tick();
    const starting = session.startTurn(input("i", "hold"), settings); await gate.reached;
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); fake.emit("form.created", { form: { id: "child-q", sessionID: "child", title: "Q", fields: [{ key: "answer", type: "string" }] } }); await tick();
    const rejected = new Error("rejected"); rejected.name = "InvalidRequestError"; fake.failPrompt(rejected); gate.release(); assert.equal((await starting).status, "declined");
    fake.emit("form.cancelled", { sessionID: "child", id: "child-q" }); await tick(); await tick();
    assert.equal(events.filter((event) => event.type === "session_request_opened" && event.key === "child-q").length, 1);
    assert.equal(events.filter((event) => event.type === "request_closed" && event.key === "child-q").length, 1);
    await assert.rejects(session.answerRequest("child-q", { outcome: "answered", answers: { answer: "yes" } }));
  } finally { gate.release(); await session.shutdown(); }
});

test("reconnect snapshot invalidates request recovery queued by a rejected takeover", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [], logs: string[] = [], failures: string[] = [];
  const session = await OpenCode2Session.fromRuntime(fake.runtime, params, { ...hostFor(events, failures), log: (_level, message) => logs.push(message) }, async () => {}); const gate = fake.holdPrompt();
  try {
    fake.emit("session.created", { sessionID: "child", parentID: session.engineRef }); fake.emit("session.execution.started", { sessionID: session.engineRef }); await tick();
    const starting = session.startTurn(input("i", "hold"), settings); await gate.reached;
    fake.emit("form.created", { form: { id: "cancelled-while-offline", sessionID: "child", title: "Q", fields: [{ key: "answer", type: "string" }] } }); await tick();
    const rejected = new Error("rejected"); rejected.name = "InvalidRequestError"; fake.failPrompt(rejected); gate.release(); assert.equal((await starting).status, "declined");
    fake.setActive({ [session.engineRef]: { type: "running" }, child: { type: "running" } }); fake.setForms("child", []); fake.breakStream();
    await tick(); await tick(); await tick();
    assert.ok(fake.calls.some((call) => call.method === "session.form.list" && (call.input as { sessionID: string }).sessionID === "child"));
    assert.equal(events.filter((event) => event.type === "session_request_opened" && event.key === "cancelled-while-offline").length, 0);
    assert.ok(logs.some((message) => message.includes("stale") && message.includes("recovery"))); assert.deepEqual(failures, []);
  } finally { gate.release(); await session.shutdown(); }
});

test("a missing native session form closes the request while other errors remain visible", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events));
  try {
    fake.emit("form.created", { form: { id: "gone", sessionID: session.engineRef, title: "Q", fields: [{ key: "answer", type: "string" }] } }); await tick();
    fake.failFormReply({ _tag: "FormNotFoundError", id: "gone", message: "gone" });
    await session.answerRequest("gone", { outcome: "answered", answers: { answer: "yes" } });
    assert.equal(events.filter((event) => event.type === "request_closed" && event.key === "gone").length, 1);
    await assert.rejects(session.answerRequest("gone", { outcome: "answered", answers: { answer: "yes" } }));
    fake.emit("form.created", { form: { id: "bad", sessionID: session.engineRef, title: "Q", fields: [{ key: "answer", type: "string" }] } }); await tick();
    fake.failFormReply(new Error("transport")); await assert.rejects(session.answerRequest("bad", { outcome: "answered", answers: { answer: "yes" } }), /request response failed/);
    assert.equal(events.filter((event) => event.type === "request_closed" && event.key === "bad").length, 0);
  } finally { fake.failFormReply(undefined); await session.shutdown(); }
});

test("a new turn cannot misattribute requests while rejection recovery drains", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events)); const gate = fake.holdPrompt();
  try {
    fake.emit("session.created", { sessionID: "child", parentID: session.engineRef }); fake.emit("session.execution.started", { sessionID: session.engineRef }); await tick();
    const first = session.startTurn(input("first", "hold"), settings); await gate.reached;
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef });
    fake.emit("permission.asked", { id: "prior", sessionID: "child", action: "shell", resources: ["*"] }); await tick();
    const rejected = new Error("rejected"); rejected.name = "InvalidRequestError"; fake.failPrompt(rejected); gate.release(); assert.equal((await first).status, "declined"); fake.failPrompt(undefined);
    const second = await session.startTurn(input("second", "hold"), settings); assert.equal(second.status, "accepted"); if (second.status !== "accepted") throw new Error("not admitted");
    fake.emit("form.created", { form: { id: "next-question", sessionID: session.engineRef, title: "Q", fields: [{ key: "answer", type: "string" }] } });
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await tick(); await tick();
    const opened = events.findIndex((event) => event.type === "request_opened" && event.turnId === second.turnId && event.key === "next-question");
    const closed = events.findIndex((event) => event.type === "request_closed" && event.key === "next-question");
    const ended = events.findIndex((event) => event.type === "turn_finished" && event.turnId === second.turnId);
    assert.ok(opened >= 0 && closed > opened && ended > closed);
    assert.equal(events.filter((event) => event.type === "session_request_opened" && event.key === "next-question").length, 0);
  } finally { gate.release(); await session.shutdown(); }
});

test("cancelled external input after a restored terminal does not exhaust inventory", async () => {
  const fake = scriptedRuntime(); const failures: string[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor([], failures)); const gate = fake.holdPrompt();
  try {
    fake.emit("session.execution.started", { sessionID: session.engineRef }); await tick();
    const starting = session.startTurn(input("i", "hold"), settings); await gate.reached;
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef });
    fake.emit("session.inbox.enqueued", { sessionID: session.engineRef, inboxID: "cancelled", item: { type: "user", delivery: "queue", payload: { text: "cancelled" } } });
    fake.emit("session.inbox.cancelled", { sessionID: session.engineRef, inboxID: "cancelled" }); await tick();
    const rejected = new Error("rejected"); rejected.name = "InvalidRequestError"; fake.failPrompt(rejected); gate.release(); assert.equal((await starting).status, "declined"); await tick();
    for (let n = 0; n < 4096; n++) fake.emit("session.inbox.enqueued", { sessionID: session.engineRef, inboxID: `external-${n}`, item: { type: "user", delivery: "queue", payload: { text: "x" } } });
    await tick(); assert.deepEqual(failures, []);
  } finally { gate.release(); await session.shutdown(); }
});

test("external input during a rejected takeover is replayed by the next wake", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [], failures: string[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events, failures)); const gate = fake.holdPrompt();
  try {
    fake.emit("session.execution.started", { sessionID: session.engineRef }); await tick();
    const starting = session.startTurn(input("i", "hold"), settings); await gate.reached;
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef });
    fake.emit("session.inbox.enqueued", { sessionID: session.engineRef, inboxID: "external", item: { type: "user", delivery: "queue", payload: { text: "external input" } } });
    fake.emit("session.execution.started", { sessionID: session.engineRef }); fake.emit("session.inbox.delivered", { sessionID: session.engineRef, inboxID: "external" });
    fake.emit("session.text.ended", { sessionID: session.engineRef, assistantMessageID: "m", ordinal: 0, text: "response" }); fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await tick();
    const rejected = new Error("rejected"); rejected.name = "InvalidRequestError"; fake.failPrompt(rejected); gate.release(); assert.equal((await starting).status, "declined"); await tick();
    const offers = events.filter((event) => event.type === "continuation_requested"); assert.equal(offers.length, 2);
    assert.equal((await session.startContinuation(offers[1]!.key, input("wake", offers[1]!.text), settings)).status, "accepted"); await tick();
    assert.equal(events.filter((event) => event.type === "item_completed" && event.item.type === "user_message" && event.item.text === "external input").length, 1); assert.deepEqual(failures, []);
  } finally { gate.release(); await session.shutdown(); }
});

test("a restored wake offer cannot overtake a later live wake offer", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events)); const gate = fake.holdPrompt();
  try {
    fake.emit("session.execution.started", { sessionID: session.engineRef }); fake.emit("session.text.ended", { sessionID: session.engineRef, assistantMessageID: "a", ordinal: 0, text: "A" }); await tick();
    const starting = session.startTurn(input("i", "hold"), settings); await gate.reached;
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef });
    fake.emit("session.execution.started", { sessionID: session.engineRef }); fake.emit("session.text.ended", { sessionID: session.engineRef, assistantMessageID: "b", ordinal: 0, text: "B" }); fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await tick();
    const rejected = new Error("rejected"); rejected.name = "InvalidRequestError"; fake.failPrompt(rejected); gate.release(); assert.equal((await starting).status, "declined");
    fake.emit("session.execution.started", { sessionID: session.engineRef }); fake.emit("session.text.ended", { sessionID: session.engineRef, assistantMessageID: "c", ordinal: 0, text: "C" }); fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await tick(); await tick();
    const offers = events.filter((event) => event.type === "continuation_requested"); assert.equal(offers.length, 3);
    assert.equal((await session.startContinuation(offers[2]!.key, input("wake", offers[2]!.text), settings)).status, "accepted"); await tick();
    assert.deepEqual(events.flatMap((event) => event.type === "text_delta" ? [event.text] : []), ["A", "B", "C"]);
  } finally { gate.release(); await session.shutdown(); }
});

test("uncertain prompt admission while taking a wake fails the session visibly", async () => {
  const fake = scriptedRuntime(); const failures: string[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor([], failures));
  try {
    fake.emit("session.execution.started", { sessionID: session.engineRef }); await tick();
    fake.failPrompt(new Error("synthetic reset"));
    assert.equal((await session.startTurn(input("i", "hello"), settings)).status, "unknown");
    assert.deepEqual(failures, ["OpenCode 2 background work could not be recovered after uncertain prompt admission"]);
  } finally { await session.shutdown(); }
});

test("shutdown during wake takeover withdraws the held offer once", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events));
  const gate = fake.holdPrompt();
  try {
    fake.emit("session.execution.started", { sessionID: session.engineRef }); await tick();
    const offer = events.find((event) => event.type === "continuation_requested"); assert.ok(offer?.type === "continuation_requested");
    const starting = session.startTurn(input("i", "hold"), settings); await gate.reached;
    await session.shutdown(); assert.equal((await starting).status, "unknown");
    gate.release(); await tick();
    assert.equal(events.filter((event) => event.type === "continuation_withdrawn" && event.key === offer.key).length, 1);
  } finally { gate.release(); await session.shutdown(); }
});

test("reconnection withdraws held background wakes as v1 does", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [], failures: string[] = [];
  const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events, failures), async () => {});
  try {
    fake.emit("session.execution.started", { sessionID: session.engineRef }); await tick();
    const offer = events.find((event) => event.type === "continuation_requested"); assert.ok(offer && offer.type === "continuation_requested");
    fake.setActive({ [session.engineRef]: { type: "running" } }); fake.breakStream(); await tick(); await tick(); await tick();
    assert.deepEqual(failures, []);
    assert.ok(events.some((event) => event.type === "continuation_withdrawn" && event.key === offer.key));
    assert.equal((await session.startContinuation(offer.key, input("wake", offer.text), settings)).status, "declined");
  } finally { await session.shutdown(); }
});

test("output after a discarded running wake never leaks into a later wake", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [], logs: string[] = [], failures: string[] = [];
  const host = { emit: (event: EngineEvent) => events.push(event), log: (_level: string, message: string) => logs.push(message), fail: (reason: string) => failures.push(reason), now: () => "2026-01-01T00:00:00Z" };
  const session = await OpenCode2Session.fromRuntime(fake.runtime, params, host, async () => {});
  try {
    fake.emit("session.execution.started", { sessionID: session.engineRef }); await tick();
    fake.setActive({ [session.engineRef]: { type: "running" } }); fake.breakStream(); await tick(); await tick(); await tick();
    fake.emit("session.text.ended", { sessionID: session.engineRef, assistantMessageID: "old", ordinal: 0, text: "discarded output" });
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef });
    fake.emit("session.execution.started", { sessionID: session.engineRef });
    fake.emit("session.text.ended", { sessionID: session.engineRef, assistantMessageID: "new", ordinal: 0, text: "new output" });
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await tick();
    const offers = events.filter((event) => event.type === "continuation_requested"); assert.equal(offers.length, 2);
    assert.equal((await session.startContinuation(offers[1]!.key, input("wake", offers[1]!.text), settings)).status, "accepted"); await tick();
    assert.deepEqual(events.flatMap((event) => event.type === "text_delta" ? [event.text] : []), ["new output"]);
    assert.ok(logs.some((message) => message.includes(session.engineRef) && message.includes("discard"))); assert.deepEqual(failures, []);
  } finally { await session.shutdown(); }
});

test("an accepted running continuation survives reconnect without a prompt id", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [], failures: string[] = [], logs: string[] = [];
  const session = await OpenCode2Session.fromRuntime(fake.runtime, params, { ...hostFor(events, failures), log: (_level, message) => logs.push(message) }, async () => {});
  try {
    fake.emit("session.execution.started", { sessionID: session.engineRef }); await tick();
    const offer = events.find((event) => event.type === "continuation_requested"); assert.ok(offer?.type === "continuation_requested");
    const turn = await session.startContinuation(offer.key, input("wake", offer.text), settings); assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("not admitted"); await tick();
    fake.setActive({ [session.engineRef]: { type: "running" } }); fake.breakStream(); await tick(); await tick(); await tick();
    assert.deepEqual(failures, []);
    fake.emit("session.text.ended", { sessionID: session.engineRef, assistantMessageID: "after", ordinal: 0, text: "after reconnect" });
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await tick();
    assert.ok(logs.some((message) => message.includes(session.engineRef) && message.includes("backfill was skipped")));
    assert.ok(events.some((event) => event.type === "item_completed" && event.turnId === turn.turnId && event.item.type === "assistant_message" && event.item.text === "after reconnect"));
    assert.ok(events.every((event) => event.type !== "item_completed" || event.item.type !== "assistant_message" || event.item.text !== "after reconnect" || event.turnId === turn.turnId));
    assert.equal(events.filter((event) => event.type === "turn_finished" && event.outcome.type === "done").length, 1);
  } finally { await session.shutdown(); }
});

test("an unanchored continuation absent after reconnect ends interrupted as v1", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [], logs: string[] = [], failures: string[] = [];
  const session = await OpenCode2Session.fromRuntime(fake.runtime, params, { ...hostFor(events, failures), log: (_level, message) => logs.push(message) }, async () => {});
  try {
    fake.emit("session.execution.started", { sessionID: session.engineRef }); await tick();
    const offer = events.find((event) => event.type === "continuation_requested"); assert.ok(offer?.type === "continuation_requested");
    const turn = await session.startContinuation(offer.key, input("wake", offer.text), settings); assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("not admitted"); await tick();
    fake.setActive({}); fake.breakStream(); await tick(); await tick(); await tick();
    assert.equal(events.filter((event) => event.type === "turn_finished" && event.turnId === turn.turnId && event.outcome.type === "interrupted").length, 1);
    assert.ok(logs.some((message) => message.includes(session.engineRef) && message.includes("backfill was skipped"))); assert.deepEqual(failures, []);
  } finally { await session.shutdown(); }
});

test("reconnection restores requests raised by background work", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [], failures: string[] = [];
  const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events, failures), async () => {});
  try {
    fake.emit("session.execution.started", { sessionID: session.engineRef }); await tick();
    fake.setActive({ [session.engineRef]: { type: "running" } });
    fake.setRequests([{ id: "recovered-permission", sessionID: session.engineRef, action: "shell", resources: ["*"] }]);
    fake.setForms(session.engineRef, [{ id: "recovered-form", sessionID: session.engineRef, title: "Q", fields: [{ key: "answer", type: "string" }] }]);
    fake.breakStream(); await tick(); await tick(); await tick();
    assert.deepEqual(events.flatMap((event) => event.type === "session_request_opened" ? [event.key] : []), ["recovered-permission", "recovered-form"]);
    await session.answerRequest("recovered-permission", { outcome: "accept" }); await session.answerRequest("recovered-form", { outcome: "answered", answers: { answer: "yes" } });
    assert.deepEqual(failures, []);
  } finally { await session.shutdown(); }
});

test("reconnection settles an absent detached child as interrupted", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [], failures: string[] = [];
  const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events, failures), async () => {});
  try {
    const turn = await session.startTurn(input("i", "hold"), settings); assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("not admitted"); await tick();
    fake.emit("session.tool.input.started", { sessionID: session.engineRef, assistantMessageID: "m", id: "task", name: "subagent" });
    fake.emit("session.tool.called", { sessionID: session.engineRef, assistantMessageID: "m", id: "task", input: { prompt: "inspect", background: true }, executed: true });
    fake.emit("session.tool.success", { sessionID: session.engineRef, assistantMessageID: "m", id: "task", executed: true, content: [{ type: "text", text: "started" }], metadata: { sessionID: "child", status: "running" } });
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await tick();
    fake.breakStream(); await tick(); await tick(); await tick();
    const children = events.flatMap((event) => event.type === "item_completed" && event.item.type === "subagent" ? [event.item] : []);
    assert.equal(children.length, 1); assert.equal(children[0]?.status, "interrupted"); assert.match(children[0]?.result ?? "", /lost its connection/); assert.deepEqual(failures, []);
  } finally { await session.shutdown(); }
});

test("background child can outlive its parent and trigger a held execution", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [], failures: string[] = [];
  const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events, failures));
  try {
    const turn = await session.startTurn(input("i", "inspect"), settings); assert.equal(turn.status, "accepted"); await tick();
    fake.emit("session.tool.input.started", { sessionID: session.engineRef, assistantMessageID: "m", id: "task", name: "subagent" });
    fake.emit("session.tool.called", { sessionID: session.engineRef, assistantMessageID: "m", id: "task", input: { prompt: "inspect", background: true }, executed: true });
    fake.emit("session.tool.success", { sessionID: session.engineRef, assistantMessageID: "m", id: "task", executed: true, content: [{ type: "text", text: "started" }], metadata: { sessionID: "child", status: "running" } });
    fake.emit("session.execution.started", { sessionID: "child" });
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await tick();
    assert.ok(events.some((event) => event.type === "turn_finished" && event.outcome.type === "done"));
    fake.emit("session.execution.succeeded", { sessionID: "child" });
    fake.emit("session.execution.started", { sessionID: session.engineRef });
    fake.emit("session.text.delta", { sessionID: session.engineRef, assistantMessageID: "wake", ordinal: 0, delta: "result" });
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await tick();
    const offer = events.find((event) => event.type === "continuation_requested"); assert.ok(offer && offer.type === "continuation_requested");
    assert.equal((await session.startContinuation(offer.key, input("w", offer.text), settings)).status, "accepted"); await tick();
    assert.ok(events.some((event) => event.type === "text_delta" && event.text === "result"));
    assert.deepEqual(failures, []);
  } finally { await session.shutdown(); }
});

test("a detached child waits for its report before settling the original subagent item", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [];
  const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events));
  try {
    const turn = await session.startTurn(input("i", "hold"), settings); assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") return; await tick();
    fake.emit("session.tool.input.started", { sessionID: session.engineRef, assistantMessageID: "m", id: "task", name: "subagent" });
    fake.emit("session.tool.called", { sessionID: session.engineRef, assistantMessageID: "m", id: "task", input: { prompt: "inspect", background: true }, executed: true });
    fake.emit("session.tool.success", { sessionID: session.engineRef, assistantMessageID: "m", id: "task", executed: true, content: [{ type: "text", text: "started" }], metadata: { sessionID: "child", status: "running" } });
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await tick();
    fake.emit("session.text.delta", { sessionID: "child", assistantMessageID: "cm", ordinal: 0, delta: "child answer" });
    fake.emit("session.execution.succeeded", { sessionID: "child" }); await tick();
    assert.equal(events.filter((event) => event.type === "item_completed" && event.item.id === "task").length, 0);
    fake.emit("session.inbox.enqueued", { sessionID: session.engineRef, inboxID: "report", item: { type: "synthetic", delivery: "queue", payload: { text: "child answer", metadata: { source: "subagent", childID: "child", assistantMessageID: "cm", state: "completed" } } } }); await tick();
    assert.ok(events.some((event) => event.type === "item_completed" && event.turnId === turn.turnId && event.item.type === "subagent" && event.item.result === "child answer"));
    assert.equal(events.filter((event) => event.type === "item_completed" && event.item.id === "task").length, 1);
    assert.equal(events.filter((event) => event.type === "turn_finished" && event.turnId === turn.turnId).length, 1);
  } finally { await session.shutdown(); }
});

test("child output before parent terminal is retained when the child finishes later", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [];
  const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events));
  try {
    const turn = await session.startTurn(input("i", "hold"), settings); assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") return; await tick();
    fake.emit("session.tool.input.started", { sessionID: session.engineRef, assistantMessageID: "m", id: "task", name: "subagent" });
    fake.emit("session.tool.called", { sessionID: session.engineRef, assistantMessageID: "m", id: "task", input: { prompt: "inspect", background: true }, executed: true });
    fake.emit("session.tool.success", { sessionID: session.engineRef, assistantMessageID: "m", id: "task", executed: true, content: [{ type: "text", text: "started" }], metadata: { sessionID: "child", status: "running" } });
    fake.emit("session.text.delta", { sessionID: "child", assistantMessageID: "cm", ordinal: 0, delta: "before " });
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await tick();
    fake.emit("session.text.delta", { sessionID: "child", assistantMessageID: "cm", ordinal: 0, delta: "after" });
    fake.emit("session.execution.succeeded", { sessionID: "child" }); await tick();
    assert.equal(events.filter((event) => event.type === "item_completed" && event.item.id === "task").length, 0);
    fake.emit("session.inbox.enqueued", { sessionID: session.engineRef, inboxID: "report", item: { type: "synthetic", delivery: "queue", payload: { text: "before after", metadata: { source: "subagent", childID: "child", assistantMessageID: "cm", state: "completed" } } } }); await tick();
    assert.ok(events.some((event) => event.type === "item_completed" && event.turnId === turn.turnId && event.item.type === "subagent" && event.item.result === "before after"));
    assert.equal(events.filter((event) => event.type === "item_completed" && event.item.id === "task").length, 1);
  } finally { await session.shutdown(); }
});

test("the 129th waiting child report settles the oldest once", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [];
  const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events));
  try {
    const turn = await session.startTurn(input("i", "hold"), settings); assert.equal(turn.status, "accepted"); await tick();
    for (let n = 0; n < 129; n++) {
      const id = `task-${n}`, child = `child-${n}`;
      fake.emit("session.tool.input.started", { sessionID: session.engineRef, assistantMessageID: "m", id, name: "subagent" });
      fake.emit("session.tool.called", { sessionID: session.engineRef, assistantMessageID: "m", id, input: { prompt: "inspect", background: true }, executed: true });
      fake.emit("session.tool.success", { sessionID: session.engineRef, assistantMessageID: "m", id, executed: true, content: [{ type: "text", text: "started" }], metadata: { sessionID: child, status: "running" } });
    }
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await tick();
    for (let n = 0; n < 129; n++) {
      const child = `child-${n}`;
      fake.emit("session.text.ended", { sessionID: child, assistantMessageID: `m-${n}`, ordinal: 0, text: `result ${n}` });
      fake.emit("session.execution.succeeded", { sessionID: child });
    }
    await tick();
    const items = events.flatMap((event) => event.type === "item_completed" && event.item.type === "subagent" ? [event.item] : []);
    assert.equal(items.length, 1); assert.equal(items[0]?.id, "task-0"); assert.equal(items[0]?.result, "result 0");
  } finally { await session.shutdown(); }
});

test("ambiguous child reports do not settle either call by guesswork", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [];
  const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events));
  try {
    assert.equal((await session.startTurn(input("i", "hold"), settings)).status, "accepted"); await tick();
    for (const id of ["a", "b"]) {
      fake.emit("session.tool.input.started", { sessionID: session.engineRef, assistantMessageID: "m", id, name: "subagent" });
      fake.emit("session.tool.called", { sessionID: session.engineRef, assistantMessageID: "m", id, input: { prompt: "inspect", background: true }, executed: true });
      fake.emit("session.tool.success", { sessionID: session.engineRef, assistantMessageID: "m", id, executed: true, content: [{ type: "text", text: "started" }], metadata: { sessionID: "child", status: "running" } });
    }
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await tick();
    fake.emit("session.text.ended", { sessionID: "child", assistantMessageID: "cm", ordinal: 0, text: "same" });
    fake.emit("session.execution.succeeded", { sessionID: "child" });
    fake.emit("session.inbox.enqueued", { sessionID: session.engineRef, inboxID: "report", item: { type: "synthetic", delivery: "queue", payload: { text: "same", metadata: { source: "subagent", childID: "child", state: "completed" } } } }); await tick();
    assert.equal(events.filter((event) => event.type === "item_completed" && event.item.type === "subagent").length, 0);
  } finally { await session.shutdown(); }
});

test("ambiguous child termination before the parent cannot settle the wrong call", async () => {
  for (const terminal of ["succeeded", "failed"] as const) {
    const fake = scriptedRuntime(); const events: EngineEvent[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events));
    try {
      assert.equal((await session.startTurn(input("i", "hold"), settings)).status, "accepted"); await tick();
      for (const id of ["a", "b"]) {
        fake.emit("session.tool.input.started", { sessionID: session.engineRef, assistantMessageID: "m", id, name: "subagent" });
        fake.emit("session.tool.called", { sessionID: session.engineRef, assistantMessageID: "m", id, input: { prompt: "inspect", background: true }, executed: true });
        fake.emit("session.tool.success", { sessionID: session.engineRef, assistantMessageID: "m", id, executed: true, content: [{ type: "text", text: "started" }], metadata: { sessionID: "child", status: "running" } });
      }
      fake.emit(`session.execution.${terminal}`, { sessionID: "child", ...(terminal === "failed" ? { error: { type: "unknown", message: "synthetic" } } : {}) });
      fake.emit("session.inbox.enqueued", { sessionID: session.engineRef, inboxID: "report", item: { type: "synthetic", delivery: "queue", payload: { text: "answer", metadata: { source: "subagent", childID: "child", state: "completed" } } } });
      fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await tick();
      assert.equal(events.filter((event) => event.type === "item_completed" && event.item.type === "subagent" && (event.item.id === "a" || event.item.id === "b") && (event.item.status === "completed" || event.item.status === "failed")).length, 0, terminal);
    } finally { await session.shutdown(); }
  }
});

test("a later competing child call invalidates an earlier report", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events));
  try {
    assert.equal((await session.startTurn(input("i", "hold"), settings)).status, "accepted"); await tick();
    const start = (id: string) => {
      fake.emit("session.tool.input.started", { sessionID: session.engineRef, assistantMessageID: "m", id, name: "subagent" });
      fake.emit("session.tool.called", { sessionID: session.engineRef, assistantMessageID: "m", id, input: { prompt: "inspect", background: true }, executed: true });
      fake.emit("session.tool.success", { sessionID: session.engineRef, assistantMessageID: "m", id, executed: true, content: [{ type: "text", text: "started" }], metadata: { sessionID: "child", status: "running" } });
    };
    start("a"); await tick();
    fake.emit("session.inbox.enqueued", { sessionID: session.engineRef, inboxID: "report", item: { type: "synthetic", delivery: "queue", payload: { text: "result", metadata: { source: "subagent", childID: "child", state: "completed" } } } });
    start("b"); fake.emit("session.execution.succeeded", { sessionID: "child" }); await tick();
    assert.equal(events.filter((event) => event.type === "item_completed" && event.item.type === "subagent" && (event.item.id === "a" || event.item.id === "b") && event.item.status === "completed").length, 0);
  } finally { await session.shutdown(); }
});

test("a detached ambiguous child failure is not assigned to both calls", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events));
  try {
    assert.equal((await session.startTurn(input("i", "hold"), settings)).status, "accepted"); await tick();
    for (const id of ["a", "b"]) {
      fake.emit("session.tool.input.started", { sessionID: session.engineRef, assistantMessageID: "m", id, name: "subagent" });
      fake.emit("session.tool.called", { sessionID: session.engineRef, assistantMessageID: "m", id, input: { prompt: "inspect", background: true }, executed: true });
      fake.emit("session.tool.success", { sessionID: session.engineRef, assistantMessageID: "m", id, executed: true, content: [{ type: "text", text: "started" }], metadata: { sessionID: "child", status: "running" } });
    }
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await tick();
    fake.emit("session.execution.failed", { sessionID: "child", error: { type: "unknown", message: "synthetic" } }); await tick();
    assert.equal(events.filter((event) => event.type === "item_completed" && event.item.type === "subagent" && event.item.status === "failed").length, 0);
  } finally { await session.shutdown(); }
});

test("eviction never attributes an ambiguous child answer as a success", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [];
  const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events));
  try {
    assert.equal((await session.startTurn(input("i", "hold"), settings)).status, "accepted"); await tick();
    for (let n = 0; n < 129; n++) {
      const id = `call-${n}`, child = n < 2 ? "shared-child" : `child-${n}`;
      fake.emit("session.tool.input.started", { sessionID: session.engineRef, assistantMessageID: "m", id, name: "subagent" });
      fake.emit("session.tool.called", { sessionID: session.engineRef, assistantMessageID: "m", id, input: { prompt: "inspect", background: true }, executed: true });
      fake.emit("session.tool.success", { sessionID: session.engineRef, assistantMessageID: "m", id, executed: true, content: [{ type: "text", text: "started" }], metadata: { sessionID: child, status: "running" } });
    }
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await tick();
    fake.emit("session.text.ended", { sessionID: "shared-child", assistantMessageID: "shared-message", ordinal: 0, text: "unowned result" });
    fake.emit("session.execution.succeeded", { sessionID: "shared-child" });
    for (let n = 2; n < 129; n++) fake.emit("session.execution.succeeded", { sessionID: `child-${n}` });
    await tick();
    const items = events.flatMap((event) => event.type === "item_completed" && event.item.type === "subagent" && event.item.id === "call-0" ? [event.item] : []);
    assert.equal(items.length, 1); assert.notEqual(items[0]?.status, "completed"); assert.notEqual(items[0]?.result, "unowned result");
  } finally { await session.shutdown(); }
});

test("a subagent report received while the child runs settles once it finishes", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [];
  const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events));
  try {
    const turn = await session.startTurn(input("i", "hold"), settings); assert.equal(turn.status, "accepted"); await tick();
    fake.emit("session.tool.input.started", { sessionID: session.engineRef, assistantMessageID: "m", id: "task", name: "subagent" });
    fake.emit("session.tool.called", { sessionID: session.engineRef, assistantMessageID: "m", id: "task", input: { prompt: "inspect", background: true }, executed: true });
    fake.emit("session.tool.success", { sessionID: session.engineRef, assistantMessageID: "m", id: "task", executed: true, content: [{ type: "text", text: "started" }], metadata: { sessionID: "child", status: "running" } });
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await tick();
    fake.emit("session.inbox.enqueued", { sessionID: session.engineRef, inboxID: "report", item: { type: "synthetic", delivery: "queue", payload: { text: "child answer", metadata: { source: "subagent", childID: "child", state: "completed" } } } });
    fake.emit("session.text.ended", { sessionID: "child", assistantMessageID: "cm", ordinal: 0, text: "child answer" });
    fake.emit("session.execution.succeeded", { sessionID: "child" }); await tick();
    const items = events.flatMap((event) => event.type === "item_completed" && event.item.type === "subagent" && event.item.id === "task" ? [event.item] : []);
    assert.equal(items.length, 1); assert.equal(items[0]?.result, "child answer");
  } finally { await session.shutdown(); }
});

test("shutdown settles a child still waiting for its report exactly once", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [];
  const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events));
  const turn = await session.startTurn(input("i", "hold"), settings); assert.equal(turn.status, "accepted"); await tick();
  fake.emit("session.tool.input.started", { sessionID: session.engineRef, assistantMessageID: "m", id: "task", name: "subagent" });
  fake.emit("session.tool.called", { sessionID: session.engineRef, assistantMessageID: "m", id: "task", input: { prompt: "inspect", background: true }, executed: true });
  fake.emit("session.tool.success", { sessionID: session.engineRef, assistantMessageID: "m", id: "task", executed: true, content: [{ type: "text", text: "started" }], metadata: { sessionID: "child", status: "running" } });
  fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); fake.emit("session.execution.succeeded", { sessionID: "child" }); await tick();
  assert.equal(events.filter((event) => event.type === "item_completed" && event.item.id === "task").length, 0);
  await session.shutdown(); await session.shutdown();
  const items = events.flatMap((event) => event.type === "item_completed" && event.item.id === "task" ? [event.item] : []);
  assert.equal(items.length, 1); assert.equal(items[0]?.status, "interrupted");
});

test("a failed parent settles its child still waiting for a report", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [];
  const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events));
  try {
    assert.equal((await session.startTurn(input("i", "hold"), settings)).status, "accepted"); await tick();
    fake.emit("session.tool.input.started", { sessionID: session.engineRef, assistantMessageID: "m", id: "task", name: "subagent" });
    fake.emit("session.tool.called", { sessionID: session.engineRef, assistantMessageID: "m", id: "task", input: { prompt: "inspect", background: true }, executed: true });
    fake.emit("session.tool.success", { sessionID: session.engineRef, assistantMessageID: "m", id: "task", executed: true, content: [{ type: "text", text: "started" }], metadata: { sessionID: "child", status: "running" } });
    fake.emit("session.execution.succeeded", { sessionID: "child" }); await tick();
    fake.emit("session.execution.failed", { sessionID: session.engineRef, error: { type: "unknown", message: "synthetic" } }); await tick();
    const items = events.flatMap((event) => event.type === "item_completed" && event.item.type === "subagent" && event.item.id === "task" ? [event.item] : []);
    assert.equal(items.length, 1); assert.equal(items[0]?.status, "failed");
  } finally { await session.shutdown(); }
});

test("a report supplies the result when a single child emitted no answer", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [];
  const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events));
  try {
    assert.equal((await session.startTurn(input("i", "hold"), settings)).status, "accepted"); await tick();
    fake.emit("session.tool.input.started", { sessionID: session.engineRef, assistantMessageID: "m", id: "task", name: "subagent" });
    fake.emit("session.tool.called", { sessionID: session.engineRef, assistantMessageID: "m", id: "task", input: { prompt: "inspect", background: true }, executed: true });
    fake.emit("session.tool.success", { sessionID: session.engineRef, assistantMessageID: "m", id: "task", executed: true, content: [{ type: "text", text: "started" }], metadata: { sessionID: "child", status: "running" } });
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); fake.emit("session.execution.succeeded", { sessionID: "child" }); await tick();
    fake.emit("session.inbox.enqueued", { sessionID: session.engineRef, inboxID: "report", item: { type: "synthetic", delivery: "queue", payload: { text: "reported", metadata: { source: "subagent", childID: "child", state: "completed" } } } }); await tick();
    const items = events.flatMap((event) => event.type === "item_completed" && event.item.type === "subagent" && event.item.id === "task" ? [event.item] : []);
    assert.equal(items.length, 1); assert.equal(items[0]?.result, "reported");
  } finally { await session.shutdown(); }
});

test("OpenCode 2 creates, resumes and projects a streamed turn through native events", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events));
  try {
    const gate = fake.holdPrompt(); const starting = session.startTurn(input("i", "hello"), settings); await gate.reached;
    fake.emit("session.execution.started", { sessionID: session.engineRef });
    fake.emit("session.text.delta", { sessionID: session.engineRef, assistantMessageID: "m", ordinal: 0, delta: "Hello" });
    fake.emit("session.reasoning.ended", { sessionID: session.engineRef, assistantMessageID: "m", ordinal: 0, text: "Think" });
    fake.emit("session.text.ended", { sessionID: session.engineRef, assistantMessageID: "m", ordinal: 0, text: "Hello world" });
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef });
    await tick(); assert.equal(events.length, 0); gate.release();
    const turn = await starting; assert.equal(turn.status, "accepted"); await tick(); await tick();
    const text = events.filter((event) => event.type === "text_delta").map((event) => event.type === "text_delta" ? event.text : "").join("");
    const reasoning = events.find((event) => event.type === "content_delta");
    assert.equal(text, "Hello world"); assert.equal(reasoning?.type === "content_delta" && reasoning.streamKind, "reasoning_text");
    assert.equal(events.filter((event) => event.type === "turn_finished" && event.outcome.type === "done").length, 1);
    assert.ok(fake.calls.some((call) => call.method === "session.create"));
  } finally { await session.shutdown(); }
  const resumed = scriptedRuntime(); const next = await OpenCode2Session.fromRuntime(resumed.runtime, { ...params, resume: "session-v2" }, hostFor([]));
  assert.ok(resumed.calls.some((call) => call.method === "session.get")); await next.shutdown();
});

test("OpenCode 2 steers settle before terminal including terminal followed by delivery", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events));
  try {
    const turn = await session.startTurn(input("i", "hold"), settings); assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("not admitted"); await tick();
    fake.emit("session.execution.started", { sessionID: session.engineRef }); await tick();
    assert.equal((await session.steer(turn.turnId, input("s", "steer"))).status, "accepted"); await tick();
    const steer = fake.calls.filter((call) => call.method === "session.prompt").at(-1)?.input as { id: string };
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef });
    fake.emit("session.inbox.delivered", { sessionID: session.engineRef, inboxID: steer.id }); await tick();
    assert.equal(events.filter((event) => event.type === "turn_finished").length, 0);
    fake.emit("session.execution.started", { sessionID: session.engineRef }); fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await tick();
    const settled = events.findIndex((event) => event.type === "steer_updated" && event.status.type === "completed");
    const ended = events.findIndex((event) => event.type === "turn_finished"); assert.ok(settled >= 0 && ended > settled);
  } finally { await session.shutdown(); }
});

test("a bare /compact turn uses the native compaction request", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events));
  try {
    assert.equal((await session.startTurn(input("i", "/compact"), settings)).status, "accepted"); await tick();
    assert.equal(fake.calls.filter((call) => call.method === "session.prompt").length, 0);
    const compact = fake.calls.find((call) => call.method === "session.compact")?.input as { sessionID: string; id: string };
    assert.equal(compact.sessionID, session.engineRef); assert.match(compact.id, /^msg_t3_turn_/);
    fake.emit("session.compaction.started", { sessionID: session.engineRef });
    fake.emit("session.compaction.ended", { sessionID: session.engineRef, text: "Summary" });
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await tick();
    assert.ok(events.some((event) => event.type === "item_completed" && event.item.type === "compaction"));
  } finally { await session.shutdown(); }
});

test("resuming a 2.x session follows the requested working directory", async () => {
  const fake = scriptedRuntime(); fake.setNativeDirectory("/old");
  const session = await OpenCode2Session.fromRuntime(fake.runtime, { ...params, resume: "session-v2" }, hostFor([]));
  try { assert.deepEqual(fake.calls.find((call) => call.method === "session.move")?.input, { sessionID: "session-v2", directory: "/tmp" }); }
  finally { await session.shutdown(); }
});

test("OpenCode 2 permissions and forms roundtrip on their asking session", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events));
  try {
    const turn = await session.startTurn(input("i", "hold"), settings); assert.equal(turn.status, "accepted"); await tick();
    fake.emit("permission.asked", { id: "p", sessionID: session.engineRef, action: "shell", resources: ["*"], save: ["*"] });
    fake.emit("form.created", { form: { id: "q", sessionID: session.engineRef, title: "Q", fields: [{ key: "answer", type: "string" }] } }); await tick();
    assert.equal(events.filter((event) => event.type === "request_opened").length, 2);
    await session.answerRequest("p", { outcome: "acceptForSession" }); await session.answerRequest("q", { outcome: "answered", answers: { answer: "yes" } });
    assert.deepEqual((fake.calls.find((call) => call.method === "session.form.reply")?.input as { answer: unknown }).answer, { answer: "yes" });
    assert.equal(events.filter((event) => event.type === "request_closed").length, 2);
  } finally { await session.shutdown(); }
});

test("OpenCode 2 applies runtime mode and model-only variant changes", async () => {
  const fake = scriptedRuntime(); const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor([]));
  try {
    const changed: TurnSettings = { runtimeMode: "approval-required", modelSelection: { ...modelSelection, options: [{ id: "variant", value: "high" }] } };
    await session.setConfig(changed); assert.ok(fake.calls.some((call) => call.method === "session.update"));
    const switchCall = fake.calls.find((call) => call.method === "session.switchModel")?.input as { model: { variant: string } }; assert.equal(switchCall.model.variant, "high");
  } finally { await session.shutdown(); }
});

test("start and steer send only existing native images while preserving attachment notices", async () => {
  const dir = await mkdtemp(join(tmpdir(), "goat-opencode2-attachment-")); const file = join(dir, "existing.png"); await writeFile(file, "fixture");
  const fake = scriptedRuntime(); const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor([]));
  const attachments = [
    { id: "existing", type: "image" as const, name: "existing.png", mimeType: "image/png", sizeBytes: 7, path: file },
    { id: "missing", type: "image" as const, name: "missing.png", mimeType: "image/png", sizeBytes: 7, path: join(dir, "missing.png") },
    { id: "file", type: "file" as const, name: "file.png", mimeType: "image/png", sizeBytes: 7, path: file },
    { id: "null", type: "image" as const, name: "null.png", mimeType: "image/png", sizeBytes: 7, path: null },
    { id: "unsupported", type: "image" as const, name: "vector.svg", mimeType: "image/svg+xml", sizeBytes: 7, path: file },
  ];
  try {
    const turn = await session.startTurn([{ inputId: "i", text: "hello", attachments }], settings);
    assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("not admitted"); await tick();
    assert.equal((await session.steer(turn.turnId, [{ inputId: "s", text: "more", attachments }])).status, "accepted");
    const prompts = fake.calls.filter((call) => call.method === "session.prompt").map((call) => call.input as { text: string; files: Array<{ name: string }> });
    for (const prompt of prompts) {
      assert.deepEqual(prompt.files.map((entry) => entry.name), ["existing.png"]);
      assert.match(prompt.text, /missing\.png.*saved at/); assert.match(prompt.text, /file\.png.*saved at/);
      assert.match(prompt.text, /null\.png.*unavailable/); assert.match(prompt.text, /vector\.svg.*saved at/);
    }
  } finally { await session.shutdown(); await rm(dir, { recursive: true, force: true }); }
});

test("create, setConfig and the next turn each send the chosen native variant", async () => {
  const fake = scriptedRuntime(); fake.setModels([{ providerID: "test", id: "model", variants: [{ id: "high" }, { id: "low" }], limit: { context: 1000 } }]);
  const choose = (variant: string): TurnSettings => ({ runtimeMode: "full-access", modelSelection: { ...modelSelection, options: [{ id: "variant", value: variant }] } });
  const session = await OpenCode2Session.fromRuntime(fake.runtime, { ...params, modelSelection: choose("high").modelSelection }, hostFor([]));
  try {
    assert.equal((fake.calls.find((call) => call.method === "session.create")?.input as { model: { variant: string } }).model.variant, "high");
    await session.setConfig(choose("low"));
    assert.equal((fake.calls.findLast((call) => call.method === "session.switchModel")?.input as { model: { variant: string } }).model.variant, "low");
    assert.equal((await session.startTurn(input("i", "hello"), choose("high"))).status, "accepted");
    assert.equal((fake.calls.findLast((call) => call.method === "session.switchModel")?.input as { model: { variant: string } }).model.variant, "high");
  } finally { await session.shutdown(); }
});

test("OpenCode 2 interrupts do not claim success before native confirmation", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events));
  try {
    const turn = await session.startTurn(input("i", "hold"), settings); assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("not admitted"); await tick();
    const gate = fake.holdInterrupt(); const interrupting = session.interrupt(turn.turnId); await gate.reached;
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await tick();
    assert.equal(events.filter((event) => event.type === "turn_finished").length, 0);
    gate.release(); await interrupting; await tick();
    const terminal = events.find((event) => event.type === "turn_finished"); assert.equal(terminal?.type === "turn_finished" && terminal.outcome.type, "interrupted");
  } finally { await session.shutdown(); }
});

test("selected OpenCode 2 runtime drives real SDK SSE decoding and a complete helper turn", async () => {
  const events: EngineEvent[] = []; const done = Promise.withResolvers<void>();
  const host = { emit(event: EngineEvent) { events.push(event); if (event.type === "turn_finished") done.resolve(); }, log() {}, fail(reason: string) { done.reject(new Error(reason)); }, now: () => "2026-01-01T00:00:00Z" };
  const launch = { env: { GOAT2_ENGINE_HELPER_SDK_OPENCODE2: fileURLToPath(new URL("./fakes/opencode2-helper.ts", import.meta.url)) } };
  const session = await opencodeEngine.start({ ...params, launch }, host);
  try {
    const turn = await session.startTurn(input("i", "hello"), settings); assert.equal(turn.status, "accepted"); await done.promise;
    assert.equal(events.filter((event) => event.type === "turn_finished" && event.outcome.type === "done").length, 1);
    assert.equal(events.filter((event) => event.type === "item_completed" && event.item.type === "command_execution").length, 1);
    assert.ok(events.some((event) => event.type === "content_delta" && event.streamKind === "reasoning_text"));
    assert.ok(events.some((event) => event.type === "token_usage" && event.usage.usedTokens === 22));
  } finally { await session.shutdown(); }
});

test("malformed execution terminal through the real 2.x SSE decoder fails visibly", async () => {
  const events: EngineEvent[] = [], failures: string[] = []; const failed = Promise.withResolvers<void>();
  const host = { emit(event: EngineEvent) { events.push(event); }, log() {}, fail(reason: string) { failures.push(reason); failed.resolve(); }, now: () => "2026-01-01T00:00:00Z" };
  const launch = { env: { GOAT2_ENGINE_HELPER_SDK_OPENCODE2: fileURLToPath(new URL("./fakes/opencode2-helper.ts", import.meta.url)) } };
  const session = await opencodeEngine.start({ ...params, launch }, host);
  try {
    assert.equal((await session.startTurn(input("i", "bad-terminal"), settings)).status, "accepted"); await failed.promise;
    assert.deepEqual(failures, ["OpenCode 2 execution event could not be routed"]);
    assert.equal(events.filter((event) => event.type === "turn_finished" && event.outcome.type === "failed").length, 1);
  } finally { await session.shutdown(); }
});

test("overlapping steers cannot release an old terminal after one delivery and one cancellation", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events));
  try {
    const turn = await session.startTurn(input("i", "hold"), settings); assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("not admitted"); await tick();
    fake.emit("session.execution.started", { sessionID: session.engineRef }); await tick();
    assert.equal((await session.steer(turn.turnId, input("a", "one"))).status, "accepted");
    assert.equal((await session.steer(turn.turnId, input("b", "two"))).status, "accepted"); await tick();
    const calls = fake.calls.filter((call) => call.method === "session.prompt");
    const a = (calls.at(-2)?.input as { id: string }).id, b = (calls.at(-1)?.input as { id: string }).id;
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef });
    fake.emit("session.inbox.delivered", { sessionID: session.engineRef, inboxID: a });
    fake.emit("session.inbox.cancelled", { sessionID: session.engineRef, inboxID: b });
    fake.emit("session.inbox.delivered", { sessionID: session.engineRef, inboxID: a }); await tick();
    assert.equal(events.filter((event) => event.type === "turn_finished").length, 0);
    fake.emit("session.execution.started", { sessionID: session.engineRef });
    fake.emit("session.text.ended", { sessionID: session.engineRef, assistantMessageID: "next", ordinal: 0, text: "next" });
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await tick();
    const updates = events.flatMap((event) => event.type === "steer_updated" ? [[event.inputIds, event.status.type]] : []);
    assert.deepEqual(updates, [[["a"], "completed"], [["b"], "cancelled"]]);
    const end = events.findIndex((event) => event.type === "turn_finished");
    assert.ok(end > events.findLastIndex((event) => event.type === "steer_updated"));
  } finally { await session.shutdown(); }
});

test("an uncertain steer reply after native failure is never accepted or settled", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events));
  try {
    const turn = await session.startTurn(input("i", "hold"), settings); assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("not admitted"); await tick();
    const gate = fake.holdPrompt();
    try {
      const steering = session.steer(turn.turnId, input("s", "hold")); await gate.reached;
      fake.emit("session.execution.failed", { sessionID: session.engineRef, error: { type: "unknown", message: "synthetic" } }); await tick();
      assert.equal(events.filter((event) => event.type === "turn_finished" && event.outcome.type === "failed").length, 1);
      gate.release(); assert.equal((await steering).status, "unknown"); await tick();
      assert.equal(events.filter((event) => event.type === "steer_updated").length, 0);
      assert.equal(events.filter((event) => event.type === "turn_finished").length, 1);
    } finally { gate.release(); }
  } finally { await session.shutdown(); }
});

test("OpenCode 2 passes the GOAT token and waits for first MCP tools on older servers", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = []; const reached = Promise.withResolvers<number>(); const gate = Promise.withResolvers<void>();
  const wait = async (ms: number, signal: AbortSignal) => { reached.resolve(ms); await Promise.race([gate.promise, new Promise<never>((_, reject) => signal.addEventListener("abort", () => reject(new Error("cancelled")), { once: true }))]); };
  const session = await OpenCode2Session.fromRuntime(fake.runtime, { ...params, mcp: { url: "http://127.0.0.1:1/mcp", bearerToken: "synthetic-token" } }, hostFor(events), wait);
  try {
    const starting = session.startTurn(input("i", "hello"), settings); assert.equal(await reached.promise, 250);
    const add = fake.calls.find((call) => call.method === "mcp.add")?.input as { server: string; config: { headers: { Authorization: string } } };
    assert.equal(add.server, "goat-thread-v2"); assert.equal(add.config.headers.Authorization, "Bearer synthetic-token");
    assert.equal(fake.calls.filter((call) => call.method === "session.prompt").length, 0);
    gate.resolve(); assert.equal((await starting).status, "accepted");
  } finally { gate.resolve(); await session.shutdown(); }
  assert.ok(fake.calls.some((call) => call.method === "mcp.remove"));
});

test("shutdown during MCP readiness cannot release a later prompt", async () => {
  const fake = scriptedRuntime(); const reached = Promise.withResolvers<void>();
  const wait = async (_ms: number, signal: AbortSignal) => { reached.resolve(); await new Promise<never>((_, reject) => { if (signal.aborted) reject(new Error("cancelled")); else signal.addEventListener("abort", () => reject(new Error("cancelled")), { once: true }); }); };
  const session = await OpenCode2Session.fromRuntime(fake.runtime, { ...params, mcp: { url: "http://127.0.0.1:1/mcp", bearerToken: "synthetic-token" } }, hostFor([]), wait);
  const starting = session.startTurn(input("i", "hello"), settings); await reached.promise; await session.shutdown();
  assert.equal((await starting).status, "declined"); assert.equal(fake.calls.filter((call) => call.method === "session.prompt").length, 0);
});

test("OpenCode 2 reconnects, backfills the owned prompt and settles from native history", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = []; const failures: string[] = []; const finished = Promise.withResolvers<void>();
  const host = { ...hostFor(events, failures), emit(event: EngineEvent) { events.push(event); if (event.type === "turn_finished") finished.resolve(); } };
  const session = await OpenCode2Session.fromRuntime(fake.runtime, params, host, async () => {});
  try {
    const turn = await session.startTurn(input("i", "hold"), settings); assert.equal(turn.status, "accepted"); await tick();
    const prompt = fake.calls.find((call) => call.method === "session.prompt")?.input as { id: string };
    fake.emit("session.execution.started", { sessionID: session.engineRef });
    fake.emit("session.text.delta", { sessionID: session.engineRef, assistantMessageID: "m", ordinal: 0, delta: "Hello" }); await tick();
    fake.setHistory([{ id: "idle", type: "idle", outcome: "succeeded", time: { created: 3 } }, { id: "m", type: "assistant", time: { created: 2, streamed: 3 }, content: [{ type: "text", text: "Hello world" }] }, { id: prompt.id, type: "user", text: "hold", time: { created: 1 } }]);
    fake.failReconnect(1); fake.breakStream(); await finished.promise;
    assert.equal(fake.calls.filter((call) => call.method === "reconnect").length, 2);
    assert.ok(fake.calls.some((call) => call.method === "message.list"));
    assert.equal(events.flatMap((event) => event.type === "text_delta" ? [event.text] : []).join(""), "Hello world");
    assert.equal(events.filter((event) => event.type === "item_completed" && event.item.type === "assistant_message").length, 1);
    assert.equal(events.filter((event) => event.type === "turn_finished" && event.outcome.type === "done").length, 1); assert.deepEqual(failures, []);
  } finally { await session.shutdown(); }
});

test("OpenCode 2 fails visibly when reconnect cannot establish the owned prompt", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = []; const failures: string[] = [];
  const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events, failures), async () => {});
  try {
    const turn = await session.startTurn(input("i", "hold"), settings); assert.equal(turn.status, "accepted"); await tick();
    fake.breakStream(); await tick(); await tick(); await tick();
    assert.deepEqual(failures, ["OpenCode 2 could not reconcile the event stream"]);
    assert.equal(events.filter((event) => event.type === "turn_finished" && event.outcome.type === "failed").length, 1);
  } finally { await session.shutdown(); }
});

test("OpenCode 2 process exit fails only its own session", async () => {
  const one = scriptedRuntime(), two = scriptedRuntime(); const first: string[] = [], second: string[] = [];
  const a = await OpenCode2Session.fromRuntime(one.runtime, params, hostFor([], first));
  const b = await OpenCode2Session.fromRuntime(two.runtime, params, hostFor([], second));
  try { one.crash(); await tick(); assert.deepEqual(first, ["OpenCode 2 server exited"]); assert.deepEqual(second, []); assert.equal((await b.startTurn(input("i", "hold"), settings)).status, "accepted"); }
  finally { await a.shutdown(); await b.shutdown(); }
});

test("shutdown during native prompt admission returns unknown without a late acceptance", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events));
  const gate = fake.holdPrompt();
  try {
    const starting = session.startTurn(input("i", "hold"), settings); await gate.reached;
    await session.shutdown(); assert.equal((await starting).status, "unknown");
    const count = events.length; gate.release(); await tick(); assert.equal(events.length, count);
    assert.equal(events.filter((event) => event.type === "turn_finished").length, 0);
  } finally { gate.release(); await session.shutdown(); }
});

test("a failed turn releases an unresolved steer as unknown before its HTTP reply", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events));
  try {
    const turn = await session.startTurn(input("i", "hold"), settings); assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("not admitted"); await tick();
    const gate = fake.holdPrompt();
    try {
      const steering = session.steer(turn.turnId, input("s", "hold")); await gate.reached;
      fake.emit("session.execution.failed", { sessionID: session.engineRef, error: { type: "unknown", message: "synthetic" } }); await tick();
      assert.equal((await steering).status, "unknown");
      const count = events.length; gate.release(); await tick(); assert.equal(events.length, count);
      assert.equal(events.filter((event) => event.type === "steer_updated").length, 0);
    } finally { gate.release(); }
  } finally { await session.shutdown(); }
});

test("unsettled accepted steering is cancelled before a bounded recovery failure", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = []; const failures: string[] = [];
  const reached = Promise.withResolvers<void>(), gate = Promise.withResolvers<void>();
  const wait = async (_ms: number, signal: AbortSignal) => { reached.resolve(); await Promise.race([gate.promise, new Promise<never>((_, reject) => signal.addEventListener("abort", () => reject(new Error("cancelled")), { once: true }))]); };
  const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events, failures), wait);
  try {
    const turn = await session.startTurn(input("i", "hold"), settings); assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("not admitted"); await tick();
    fake.emit("session.execution.started", { sessionID: session.engineRef }); await tick();
    assert.equal((await session.steer(turn.turnId, input("s", "hold"))).status, "accepted"); await tick();
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await reached.promise;
    assert.equal(events.filter((event) => event.type === "turn_finished").length, 0); gate.resolve(); await tick(); await tick();
    const settled = events.findIndex((event) => event.type === "steer_updated" && event.status.type === "cancelled");
    const terminal = events.findIndex((event) => event.type === "turn_finished" && event.outcome.type === "failed");
    assert.ok(settled >= 0 && terminal > settled); assert.deepEqual(failures, ["OpenCode 2 could not settle queued steering"]);
  } finally { gate.resolve(); await session.shutdown(); }
});

test("external native input is recorded and replayed in its continuation", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [], failures: string[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events, failures));
  try {
    fake.emit("session.inbox.enqueued", { sessionID: session.engineRef, inboxID: "foreign", item: { type: "user", payload: { text: "external" }, delivery: "queue" } });
    fake.emit("session.execution.started", { sessionID: session.engineRef });
    fake.emit("session.inbox.delivered", { sessionID: session.engineRef, inboxID: "foreign" });
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await tick();
    const offer = events.find((event) => event.type === "continuation_requested"); assert.ok(offer?.type === "continuation_requested");
    assert.equal((await session.startContinuation(offer.key, input("wake", offer.text), settings)).status, "accepted"); await tick();
    assert.ok(events.some((event) => event.type === "item_completed" && event.item.type === "user_message" && event.item.text === "external"));
    assert.equal((await session.startContinuation(offer.key, input("wake", offer.text), settings)).status, "declined"); assert.deepEqual(failures, []);
  }
  finally { await session.shutdown(); }
});

test("a late own prompt is not replayed as an external user message", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events));
  try {
    const id = `msg_t3_turn_${session.engineRef}:old`;
    fake.emit("session.inbox.enqueued", { sessionID: session.engineRef, inboxID: id, item: { type: "user", payload: { text: "old" }, delivery: "queue" } });
    fake.emit("session.execution.started", { sessionID: session.engineRef }); fake.emit("session.inbox.delivered", { sessionID: session.engineRef, inboxID: id }); fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await tick();
    const offer = events.find((event) => event.type === "continuation_requested"); assert.ok(offer?.type === "continuation_requested");
    assert.equal((await session.startContinuation(offer.key, input("wake", offer.text), settings)).status, "accepted"); await tick();
    assert.equal(events.filter((event) => event.type === "item_completed" && event.item.type === "user_message").length, 0);
  } finally { await session.shutdown(); }
});

test("unsupported OpenCode 2 form fails once and cannot terminate a later turn", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events));
  try {
    const turn = await session.startTurn(input("i", "hold"), settings); assert.equal(turn.status, "accepted"); await tick();
    fake.emit("form.created", { form: { id: "unsupported", sessionID: session.engineRef, title: "Q", fields: [{ key: "url", type: "external", url: "https://example.invalid" }] } }); await tick();
    assert.ok(fake.calls.some((call) => call.method === "session.form.cancel"));
    assert.equal(events.filter((event) => event.type === "turn_finished" && event.outcome.type === "failed").length, 1);
    assert.equal((await session.startTurn(input("next", "hold"), settings)).status, "declined");
    fake.emit("session.execution.interrupted", { sessionID: session.engineRef, reason: "user" }); await tick();
    assert.equal((await session.startTurn(input("next", "hold"), settings)).status, "accepted");
  } finally { await session.shutdown(); }
});

test("pre-submission failures decline and never claim uncertain prompt delivery", async () => {
  for (const mode of ["active", "mcp"] as const) {
    const fake = scriptedRuntime(); const events: EngineEvent[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, { ...params, mcp: { url: "http://127.0.0.1:1/mcp", bearerToken: "synthetic-token" } }, hostFor(events));
    try {
      if (mode === "active") fake.failActive(true); else fake.failMcp(true);
      const result = await session.startTurn(input("i", "hello"), settings);
      assert.equal(result.status, "declined", mode); assert.equal(fake.calls.filter((call) => call.method === "session.prompt").length, 0);
      assert.equal(events.filter((event) => event.type === "turn_finished").length, 0);
    } finally { await session.shutdown(); }
  }
});

test("an accepted steer left unread when the turn fails is taken back before the next prompt (v1 v2/adapter.ts:1201,3679-3680)", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events));
  try {
    const turn = await session.startTurn(input("i", "hold"), settings); assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("not admitted"); await tick();
    fake.emit("session.execution.started", { sessionID: session.engineRef }); await tick();
    assert.equal((await session.steer(turn.turnId, input("s", "steer"))).status, "accepted"); await tick();
    const steer = fake.calls.filter((call) => call.method === "session.prompt").at(-1)?.input as { id: string };
    fake.emit("session.execution.failed", { sessionID: session.engineRef, error: { type: "unknown", message: "synthetic" } }); await tick();
    // The host requeues a cancelled steer, so OpenCode must not deliver its inbox copy as well.
    assert.ok(events.some((event) => event.type === "steer_updated" && event.status.type === "cancelled"));
    assert.equal(events.filter((event) => event.type === "turn_finished").length, 1);
    assert.equal((await session.startTurn(input("n", "next"), settings)).status, "accepted");
    const cancel = fake.calls.findIndex((call) => call.method === "session.inbox.cancel" && (call.input as { inboxID?: string }).inboxID === steer.id);
    const prompt = fake.calls.findLastIndex((call) => call.method === "session.prompt"); assert.ok(cancel >= 0 && cancel < prompt, "stranded steer cancelled before the next prompt");
  } finally { await session.shutdown(); }
});

test("OpenCode 2 declares that unread steers are taken back if the helper dies", async () => {
  const fake = scriptedRuntime(); const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor([]));
  try { assert.equal(session.unreadSteersCancelledOnExit, true); } finally { await session.shutdown(); }
});

test("resume takes back GOAT steers left in the durable OpenCode inbox by a broken session", async () => {
  // A broken session reports its unread accepted steers cancelled (the host requeues them), but the
  // inbox outlives the helper: resume must cancel them or the next prompt delivers them as well.
  const fake = scriptedRuntime();
  fake.setInbox("session-v2", [{ id: "msg_t3_steer_left" }, { id: "msg_external_user" }]);
  const session = await OpenCode2Session.fromRuntime(fake.runtime, { ...params, resume: "session-v2" }, hostFor([]));
  try {
    const cancels = fake.calls.filter((call) => call.method === "session.inbox.cancel").map((call) => (call.input as { inboxID: string }).inboxID);
    assert.deepEqual(cancels, ["msg_t3_steer_left"]);
  } finally { await session.shutdown(); }
  const failing = scriptedRuntime();
  failing.setInbox("session-v2", [{ id: "msg_t3_steer_left" }]); failing.failCancel(true);
  await assert.rejects(OpenCode2Session.fromRuntime(failing.runtime, { ...params, resume: "session-v2" }, hostFor([])), /initialization failed|steer/);
});

test("an uncertain steer is cancelled before any later prompt, and cancellation failure blocks it", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events));
  try {
    const turn = await session.startTurn(input("i", "hold"), settings); assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("not admitted"); await tick();
    fake.failPrompt(new Error("synthetic connection reset")); assert.equal((await session.steer(turn.turnId, input("s", "steer"))).status, "unknown");
    fake.failPrompt(undefined); fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await tick();
    assert.equal(events.filter((event) => event.type === "turn_finished").length, 1);
    const before = fake.calls.filter((call) => call.method === "session.prompt").length;
    fake.failCancel(true); const refused = await session.startTurn(input("n", "next"), settings);
    assert.equal(refused.status, "declined"); assert.match(refused.reason, /cancel.*earlier steer/);
    assert.equal(fake.calls.filter((call) => call.method === "session.prompt").length, before);
    fake.failCancel(false); assert.equal((await session.startTurn(input("n", "next"), settings)).status, "accepted");
    const cancel = fake.calls.findLastIndex((call) => call.method === "session.inbox.cancel");
    const prompt = fake.calls.findLastIndex((call) => call.method === "session.prompt"); assert.ok(cancel >= 0 && cancel < prompt);
  } finally { await session.shutdown(); }
});

test("unreadable execution terminal never silently strands an owned turn", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [], failures: string[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events, failures));
  try {
    const turn = await session.startTurn(input("i", "hold"), settings); assert.equal(turn.status, "accepted"); await tick();
    fake.emit("session.execution.succeeded", {}); await tick();
    assert.deepEqual(failures, ["OpenCode 2 execution event could not be routed"]);
    assert.equal(events.filter((event) => event.type === "turn_finished" && event.outcome.type === "failed").length, 1);
  } finally { await session.shutdown(); }
});

test("native subagent lifecycle keeps one identity and projects its terminal result", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events));
  try {
    assert.equal((await session.startTurn(input("i", "hold"), settings)).status, "accepted"); await tick();
    fake.emit("session.tool.input.started", { sessionID: session.engineRef, assistantMessageID: "m", id: "task", name: "subagent" });
    fake.emit("session.tool.called", { sessionID: session.engineRef, assistantMessageID: "m", id: "task", input: { prompt: "inspect", description: "Research" }, executed: true });
    fake.emit("session.tool.progress", { sessionID: session.engineRef, assistantMessageID: "m", id: "task", metadata: { sessionID: "child" } });
    fake.emit("session.execution.succeeded", { sessionID: "child" });
    fake.emit("session.tool.success", { sessionID: session.engineRef, assistantMessageID: "m", id: "task", executed: true, content: [{ type: "text", text: "result" }], metadata: { sessionID: "child" } });
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await tick();
    const states = events.filter((event) => event.type === "subagent_update").map((event) => event.type === "subagent_update" ? [event.subagentId, event.status] : []);
    assert.ok(states.some(([id, status]) => id === "task" && status === "running"));
    assert.ok(states.some(([id, status]) => id === "task" && status === "completed"));
    const result = events.find((event) => event.type === "item_completed" && event.item.type === "subagent");
    assert.ok(result?.type === "item_completed" && result.item.type === "subagent" && result.item.subagentId === "task" && result.item.result === "result");
  } finally { await session.shutdown(); }
});

test("background child result is held for a continuation after the parent finishes", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [], failures: string[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events, failures));
  try {
    assert.equal((await session.startTurn(input("i", "hold"), settings)).status, "accepted"); await tick();
    fake.emit("session.tool.input.started", { sessionID: session.engineRef, assistantMessageID: "m", id: "task", name: "subagent" });
    fake.emit("session.tool.called", { sessionID: session.engineRef, assistantMessageID: "m", id: "task", input: { prompt: "inspect", background: true }, executed: true });
    fake.emit("session.tool.success", { sessionID: session.engineRef, assistantMessageID: "m", id: "task", executed: true, content: [{ type: "text", text: "started" }], metadata: { sessionID: "child", status: "running" } });
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await tick();
    assert.equal(events.filter((event) => event.type === "turn_finished" && event.outcome.type === "done").length, 1);
    fake.emit("session.execution.succeeded", { sessionID: "child" });
    fake.emit("session.execution.started", { sessionID: session.engineRef });
    fake.emit("session.text.delta", { sessionID: session.engineRef, assistantMessageID: "result", ordinal: 0, delta: "child result" });
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await tick();
    const offer = events.find((event) => event.type === "continuation_requested"); assert.ok(offer && offer.type === "continuation_requested");
    assert.equal((await session.startContinuation("missing", [], settings)).status, "declined");
    assert.equal((await session.startContinuation(offer.key, input("wake", offer.text), settings)).status, "accepted"); await tick();
    assert.ok(events.some((event) => event.type === "text_delta" && event.text === "child result"));
    assert.equal((await session.startContinuation(offer.key, [], settings)).status, "declined");
    assert.deepEqual(failures, []);
  } finally { await session.shutdown(); }
});

test("OpenCode 2 maps native todo tool output and rejects an unmatched tool result", async () => {
  for (const malformed of [false, true]) {
    const fake = scriptedRuntime(); const events: EngineEvent[] = [], failures: string[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events, failures));
    try {
      assert.equal((await session.startTurn(input("i", "hold"), settings)).status, "accepted"); await tick();
      if (!malformed) {
        fake.emit("session.tool.input.started", { sessionID: session.engineRef, assistantMessageID: "m", id: "todo", name: "todowrite" });
        fake.emit("session.tool.called", { sessionID: session.engineRef, assistantMessageID: "m", id: "todo", input: {}, executed: true });
      }
      fake.emit("session.tool.success", { sessionID: session.engineRef, assistantMessageID: "m", id: "todo", executed: true, content: [{ type: "text", text: "saved" }], metadata: { todos: [{ content: "first", status: "in_progress" }, { content: "skip", status: "cancelled" }, { content: "done", status: "completed" }] } }); await tick();
      if (malformed) assert.deepEqual(failures, ["OpenCode 2 tool event has no matching start"]);
      else {
        const todo = events.find((event) => event.type === "item_completed" && event.item.type === "todo_list");
        assert.ok(todo?.type === "item_completed" && todo.item.type === "todo_list");
        assert.deepEqual(todo.item.steps.map((step) => [step.text, step.status]), [["first", "running"], ["done", "completed"]]);
      }
    } finally { await session.shutdown(); }
  }
});

test("shutdown during preparation does not perform later MCP or prompt work", async () => {
  for (const phase of ["active", "update"] as const) {
    const fake = scriptedRuntime(); const session = await OpenCode2Session.fromRuntime(fake.runtime, { ...params, mcp: { url: "http://127.0.0.1:1", bearerToken: "synthetic-token" } }, hostFor([]));
    const barrier = phase === "active" ? fake.holdActive() : fake.holdUpdate();
    try {
      const starting = session.startTurn(input("i", "hello"), { ...settings, runtimeMode: "approval-required" }); await barrier.reached;
      await session.shutdown(); barrier.release(); assert.equal((await starting).status, "declined");
      assert.equal(fake.calls.filter((call) => call.method === "mcp.add" || call.method === "session.prompt").length, 0, phase);
    } finally { barrier.release(); await session.shutdown(); }
  }
});

test("child approval grants stay scoped to the child and duplicate replies are rejected", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, { ...params, runtimeMode: "approval-required" }, hostFor(events));
  try {
    assert.equal((await session.startTurn(input("i", "hold"), { ...settings, runtimeMode: "approval-required" })).status, "accepted"); await tick();
    fake.emit("session.created", { sessionID: "child", parentID: session.engineRef });
    fake.emit("permission.asked", { id: "p-child", sessionID: "child", action: "shell", resources: ["child-only"], save: ["child-only"] }); await tick();
    const gate = fake.holdReply();
    try {
      const first = session.answerRequest("p-child", { outcome: "acceptForSession" }); await gate.reached;
      await assert.rejects(session.answerRequest("p-child", { outcome: "decline" }), /already being answered/);
      gate.release(); await first;
    } finally { gate.release(); }
    await session.setConfig({ ...settings, runtimeMode: "auto-accept-edits" });
    const updates = fake.calls.filter((call) => call.method === "session.update").map((call) => call.input as { sessionID: string; permissions: Array<{ resource: string; effect: string }> });
    assert.ok(updates.find((update) => update.sessionID === "child")?.permissions.some((rule) => rule.resource === "child-only" && rule.effect === "allow"));
    assert.ok(!updates.findLast((update) => update.sessionID === session.engineRef)?.permissions.some((rule) => rule.resource === "child-only"));
    assert.equal(fake.calls.filter((call) => call.method === "permission.reply").length, 1);
  } finally { await session.shutdown(); }
});

test("shutdown closes the runtime even if native interruption stalls", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const fake = scriptedRuntime(); const events: EngineEvent[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events));
  const turn = await session.startTurn(input("i", "hold"), settings); assert.equal(turn.status, "accepted"); await tick();
  const gate = fake.holdInterrupt();
  try {
    const closing = session.shutdown(); await gate.reached; t.mock.timers.tick(5_000); await closing;
    assert.ok(fake.calls.some((call) => call.method === "close"));
    assert.equal(events.filter((event) => event.type === "turn_finished" && event.outcome.type === "interrupted").length, 1);
  } finally { gate.release(); await session.shutdown(); }
});

test("reconnect restores and closes requests for owned active child sessions", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [], failures: string[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events, failures), async () => {});
  try {
    const turn = await session.startTurn(input("i", "hold"), settings); assert.equal(turn.status, "accepted"); await tick();
    const prompt = fake.calls.find((call) => call.method === "session.prompt")?.input as { id: string };
    fake.emit("session.created", { sessionID: "child", parentID: session.engineRef });
    fake.emit("permission.asked", { id: "stale", sessionID: "child", action: "shell", resources: ["*"] }); await tick();
    fake.setActive({ [session.engineRef]: { type: "running" }, child: { type: "running" } });
    fake.setHistory([{ id: prompt.id, type: "user", text: "hold", time: { created: 1 } }]);
    fake.setRequests([{ id: "child-permission", sessionID: "child", action: "shell", resources: ["*"] }]);
    fake.setForms("child", [{ id: "child-form", sessionID: "child", title: "Question", fields: [{ key: "answer", type: "string" }] }]);
    fake.breakStream(); await tick(); await tick(); await tick();
    const opened = events.flatMap((event) => event.type === "request_opened" ? [event.key] : []);
    assert.ok(opened.includes("child-permission") && opened.includes("child-form"));
    assert.ok(events.some((event) => event.type === "request_closed" && event.key === "stale"));
    await session.answerRequest("child-permission", { outcome: "accept" });
    await session.answerRequest("child-form", { outcome: "answered", answers: { answer: "yes" } });
    assert.deepEqual(failures, []);
  } finally { await session.shutdown(); }
});

test("recovery finishes the parent and offers a later background wake", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [], failures: string[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events, failures), async () => {});
  try {
    assert.equal((await session.startTurn(input("i", "hold"), settings)).status, "accepted"); await tick();
    const prompt = fake.calls.find((call) => call.method === "session.prompt")?.input as { id: string };
    fake.setActive({ child: { type: "running" } });
    fake.setHistory([{ id: "idle", type: "idle", outcome: "succeeded", time: { created: 3 } }, { id: "m", type: "assistant", time: { created: 2, streamed: 3 }, content: [{ type: "tool", id: "task", name: "subagent", executed: true, state: { status: "completed", input: { prompt: "inspect", background: true }, content: [{ type: "text", text: "started" }], metadata: { sessionID: "child", status: "running" } }, time: { created: 2 } }] }, { id: prompt.id, type: "user", text: "hold", time: { created: 1 } }]);
    fake.breakStream(); await tick(); await tick(); await tick();
    const finished = events.findIndex((event) => event.type === "turn_finished" && event.outcome.type === "done"); assert.ok(finished >= 0);
    fake.emit("session.execution.succeeded", { sessionID: "child" });
    fake.emit("session.execution.started", { sessionID: session.engineRef }); await tick();
    assert.ok(events.findIndex((event) => event.type === "continuation_requested") > finished);
    assert.ok(events.slice(finished + 1).every((event) => !("turnId" in event) || event.turnId !== (events[finished] as Extract<EngineEvent, { type: "turn_finished" }>).turnId));
    assert.deepEqual(failures, []);
  } finally { await session.shutdown(); }
});

test("native configuration failures do not expose provider error text", async () => {
  const fake = scriptedRuntime(); const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor([]));
  try {
    fake.failUpdate(true);
    await assert.rejects(session.setConfig({ ...settings, runtimeMode: "approval-required" }), (error: Error) => error.message === "OpenCode 2 configuration update failed" && !error.message.includes("synthetic-secret-token"));
  } finally { await session.shutdown(); }
});

test("a stalled active-session check declines before sending a prompt", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const fake = scriptedRuntime(); const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor([]));
  const gate = fake.holdActive();
  try {
    const starting = session.startTurn(input("i", "hello"), settings); await gate.reached;
    t.mock.timers.tick(5_000); assert.equal((await starting).status, "declined");
    assert.equal(fake.calls.filter((call) => call.method === "session.prompt").length, 0);
  } finally { gate.release(); await session.shutdown(); }
});

test("oversized events during admission fail the session without a false acceptance", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [], failures: string[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events, failures));
  const gate = fake.holdPrompt();
  try {
    const starting = session.startTurn(input("i", "hold"), settings); await gate.reached;
    fake.emit("session.text.delta", { sessionID: session.engineRef, assistantMessageID: "m", ordinal: 0, delta: "x".repeat(4 * 1024 * 1024) }); await tick();
    assert.equal((await starting).status, "unknown"); assert.deepEqual(failures, ["OpenCode 2 admission event buffer exceeded its limit"]);
    assert.equal(events.filter((event) => event.type === "turn_finished").length, 0);
  } finally { gate.release(); await session.shutdown(); }
});

test("generated runtime credentials are redacted across streamed chunks", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [];
  (fake.runtime as unknown as { redactionSecrets: string[] }).redactionSecrets = ["synthetic-runtime-password"];
  const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events));
  try {
    assert.equal((await session.startTurn(input("i", "hold"), settings)).status, "accepted"); await tick();
    fake.emit("session.text.delta", { sessionID: session.engineRef, assistantMessageID: "m", ordinal: 0, delta: "synthetic-runtime-" });
    fake.emit("session.text.ended", { sessionID: session.engineRef, assistantMessageID: "m", ordinal: 0, text: "synthetic-runtime-password" });
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await tick();
    assert.equal(events.flatMap((event) => event.type === "text_delta" ? [event.text] : []).join(""), "[redacted]");
    assert.ok(!JSON.stringify(events).includes("synthetic-runtime-password"));
  } finally { await session.shutdown(); }
});

test("a first compact turn does not consume the first-message preamble", async () => {
  const fake = scriptedRuntime(); const session = await OpenCode2Session.fromRuntime(fake.runtime, { ...params, instructions: { firstMessagePreamble: "REQUIRED-PREAMBLE" } }, hostFor([]));
  try {
    assert.equal((await session.startTurn(input("i", "/compact"), settings)).status, "accepted"); await tick();
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await tick();
    assert.equal((await session.startTurn(input("j", "hello"), settings)).status, "accepted");
    const prompt = fake.calls.find((call) => call.method === "session.prompt")?.input as { text: string };
    assert.match(prompt.text, /REQUIRED-PREAMBLE/);
  } finally { await session.shutdown(); }
});

test("interrupt waits for active child interruption before settling the parent", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events));
  try {
    const turn = await session.startTurn(input("i", "hold"), settings); assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("not admitted"); await tick();
    fake.emit("session.created", { sessionID: "child", parentID: session.engineRef }); await tick(); fake.setActive({ child: { type: "running" } });
    const gate = fake.holdInterrupt();
    try {
      const stopping = session.interrupt(turn.turnId); await gate.reached;
      fake.emit("session.execution.interrupted", { sessionID: session.engineRef, reason: "user" }); await tick();
      assert.equal(events.filter((event) => event.type === "turn_finished").length, 0);
      gate.release(); await stopping; await tick();
      const interrupted = fake.calls.filter((call) => call.method === "session.interrupt").map((call) => (call.input as { sessionID: string }).sessionID);
      assert.ok(interrupted.includes("child") && interrupted.includes(session.engineRef));
      assert.equal(events.filter((event) => event.type === "turn_finished" && event.outcome.type === "interrupted").length, 1);
    } finally { gate.release(); }
  } finally { await session.shutdown(); }
});

test("an unconfirmed child interruption fails the session instead of claiming success", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [], failures: string[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events, failures));
  try {
    const turn = await session.startTurn(input("i", "hold"), settings); assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("not admitted"); await tick();
    fake.emit("session.created", { sessionID: "child", parentID: session.engineRef }); await tick(); fake.setActive({ child: { type: "running" } }); fake.failInterrupt("child");
    await assert.rejects(session.interrupt(turn.turnId), /interrupt failed/);
    assert.deepEqual(failures, ["OpenCode 2 could not stop native child work"]);
    assert.equal(events.filter((event) => event.type === "turn_finished" && event.outcome.type === "failed").length, 1);
  } finally { await session.shutdown(); }
});

test("reconnect recovers a newly created child from running tool history", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [], failures: string[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events, failures), async () => {});
  try {
    assert.equal((await session.startTurn(input("i", "hold"), settings)).status, "accepted"); await tick();
    const prompt = fake.calls.find((call) => call.method === "session.prompt")?.input as { id: string };
    fake.setActive({ [session.engineRef]: { type: "running" }, child: { type: "running" } });
    fake.setHistory([{ id: "m", type: "assistant", time: { created: 2 }, content: [{ type: "tool", id: "task", name: "subagent", state: { status: "running", input: { prompt: "inspect" }, metadata: { sessionID: "child" } }, time: { created: 2 } }] }, { id: prompt.id, type: "user", text: "hold", time: { created: 1 } }]);
    fake.setRequests([{ id: "child-permission", sessionID: "child", action: "shell", resources: ["*"] }]);
    fake.setForms("child", [{ id: "child-form", sessionID: "child", title: "Q", fields: [{ key: "answer", type: "string" }] }]);
    fake.breakStream(); await tick(); await tick(); await tick();
    const opened = events.flatMap((event) => event.type === "request_opened" ? [event.key] : []);
    assert.ok(opened.includes("child-permission") && opened.includes("child-form"));
    assert.ok(events.some((event) => event.type === "subagent_update" && event.subagentId === "task" && event.status === "running")); assert.deepEqual(failures, []);
  } finally { await session.shutdown(); }
});

test("reconnect restores completed compaction and invalidates earlier usage", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = []; const finished = Promise.withResolvers<void>();
  const host = { ...hostFor(events), emit(event: EngineEvent) { events.push(event); if (event.type === "turn_finished") finished.resolve(); } };
  const session = await OpenCode2Session.fromRuntime(fake.runtime, params, host, async () => {});
  try {
    assert.equal((await session.startTurn(input("i", "hold"), settings)).status, "accepted"); await tick();
    const prompt = fake.calls.find((call) => call.method === "session.prompt")?.input as { id: string };
    fake.emit("session.step.ended", { sessionID: session.engineRef, assistantMessageID: "m", tokens: { input: 7, output: 8, reasoning: 2, cache: { read: 3, write: 4 } } }); await tick();
    fake.setHistory([{ id: "idle", type: "idle", outcome: "succeeded", time: { created: 4 } }, { id: "compact", type: "compaction", status: "completed", summary: "Summary", recent: "", reason: "auto", time: { created: 3 } }, { id: prompt.id, type: "user", text: "hold", time: { created: 1 } }]);
    fake.breakStream(); await finished.promise;
    assert.equal(events.filter((event) => event.type === "item_completed" && event.item.type === "compaction").length, 1);
    assert.equal(events.filter((event) => event.type === "token_usage").length, 0);
  } finally { await session.shutdown(); }
});

test("interrupt includes a child discovered while the root stop is in flight", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events));
  try {
    const turn = await session.startTurn(input("i", "hold"), settings); assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("not admitted"); await tick();
    const gate = fake.holdInterrupt();
    try {
      const stopping = session.interrupt(turn.turnId); await gate.reached;
      await assert.rejects(session.interrupt(turn.turnId), /already pending/);
      fake.emit("session.created", { sessionID: "late-child", parentID: session.engineRef });
      fake.setActive({ "late-child": { type: "running" } });
      fake.emit("session.execution.interrupted", { sessionID: session.engineRef, reason: "user" }); await tick();
      assert.equal(events.filter((event) => event.type === "turn_finished").length, 0);
      gate.release(); await stopping; await tick();
      const interrupted = fake.calls.filter((call) => call.method === "session.interrupt").map((call) => (call.input as { sessionID: string }).sessionID);
      assert.ok(interrupted.includes(session.engineRef) && interrupted.includes("late-child"));
      assert.equal(events.filter((event) => event.type === "turn_finished" && event.outcome.type === "interrupted").length, 1);
    } finally { gate.release(); }
  } finally { await session.shutdown(); }
});

test("child interrupt acknowledgement alone does not settle a still-active child", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = []; const waitReached = Promise.withResolvers<void>(), waitGate = Promise.withResolvers<void>();
  const wait = async (_ms: number, signal: AbortSignal) => { waitReached.resolve(); await Promise.race([waitGate.promise, new Promise<never>((_, reject) => signal.addEventListener("abort", () => reject(new Error("cancelled")), { once: true }))]); };
  const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events), wait);
  try {
    const turn = await session.startTurn(input("i", "hold"), settings); assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("not admitted"); await tick();
    fake.emit("session.created", { sessionID: "child", parentID: session.engineRef }); await tick(); fake.setActive({ child: { type: "running" } }); fake.keepActive("child");
    const stopping = session.interrupt(turn.turnId); await tick();
    fake.emit("session.execution.interrupted", { sessionID: session.engineRef, reason: "user" }); await tick();
    assert.equal(events.filter((event) => event.type === "turn_finished").length, 0);
    await waitReached.promise; fake.setActive({}); waitGate.resolve(); await stopping; await tick();
    assert.equal(events.filter((event) => event.type === "turn_finished" && event.outcome.type === "interrupted").length, 1);
  } finally { waitGate.resolve(); await session.shutdown(); }
});

test("child stop confirmation deadline fails the session visibly", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] }); const fake = scriptedRuntime(); const events: EngineEvent[] = [], failures: string[] = []; const waiting = Promise.withResolvers<void>();
  const wait = async (_ms: number, signal: AbortSignal) => { waiting.resolve(); await new Promise<never>((_, reject) => signal.addEventListener("abort", () => reject(new Error("cancelled")), { once: true })); };
  const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events, failures), wait);
  try {
    const turn = await session.startTurn(input("i", "hold"), settings); assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("not admitted"); await tick();
    fake.emit("session.created", { sessionID: "child", parentID: session.engineRef }); await tick(); fake.setActive({ child: { type: "running" } }); fake.keepActive("child");
    const stopping = session.interrupt(turn.turnId); await waiting.promise; t.mock.timers.tick(10_000);
    await assert.rejects(stopping, /interrupt failed/);
    assert.deepEqual(failures, ["OpenCode 2 could not stop native child work"]);
    assert.equal(events.filter((event) => event.type === "turn_finished" && event.outcome.type === "failed").length, 1);
  } finally { await session.shutdown(); }
});

test("reconnect discovers an active child even before tool metadata names it", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [], failures: string[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events, failures), async () => {});
  try {
    assert.equal((await session.startTurn(input("i", "hold"), settings)).status, "accepted"); await tick();
    const prompt = fake.calls.find((call) => call.method === "session.prompt")?.input as { id: string };
    fake.setActive({ [session.engineRef]: { type: "running" }, child: { type: "running" }, foreign: { type: "running" } }); fake.setParent("child", session.engineRef);
    fake.setHistory([{ id: "m", type: "assistant", time: { created: 2 }, content: [{ type: "tool", id: "task", name: "subagent", state: { status: "streaming", input: {} }, time: { created: 2 } }] }, { id: prompt.id, type: "user", text: "hold", time: { created: 1 } }]);
    fake.setRequests([{ id: "child-permission", sessionID: "child", action: "shell", resources: ["*"] }, { id: "foreign-permission", sessionID: "foreign", action: "shell", resources: ["*"] }]);
    fake.breakStream(); await tick(); await tick(); await tick();
    const opened = events.flatMap((event) => event.type === "request_opened" ? [event.key] : []);
    assert.ok(opened.includes("child-permission")); assert.ok(!opened.includes("foreign-permission")); assert.deepEqual(failures, []);
  } finally { await session.shutdown(); }
});

test("each 2.x todowrite call publishes one uniquely keyed snapshot", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events));
  try {
    assert.equal((await session.startTurn(input("i", "hold"), settings)).status, "accepted"); await tick();
    for (const [id, status] of [["todo-a", "in_progress"], ["todo-b", "completed"]]) {
      fake.emit("session.tool.input.started", { sessionID: session.engineRef, assistantMessageID: "m", id, name: "todowrite" });
      fake.emit("session.tool.called", { sessionID: session.engineRef, assistantMessageID: "m", id, input: {}, executed: true });
      fake.emit("session.tool.success", { sessionID: session.engineRef, assistantMessageID: "m", id, executed: true, content: [{ type: "text", text: "saved" }], metadata: { todos: [{ content: "work", status }] } });
    }
    await tick();
    const items = events.flatMap((event) => event.type === "item_completed" && event.item.type === "todo_list" ? [event.item] : []);
    assert.deepEqual(items.map((entry) => entry.id), ["todo-a", "todo-b"]);
    assert.deepEqual(items.map((entry) => entry.steps[0]?.status), ["running", "completed"]);
    const allIds = events.flatMap((event) => event.type === "item_completed" ? [event.item.id] : []);
    assert.equal(new Set(allIds).size, allIds.length);
  } finally { await session.shutdown(); }
});

test("reconnect buffers new execution activity before applying an older idle snapshot", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [], failures: string[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events, failures), async () => {});
  try {
    const turn = await session.startTurn(input("i", "hold"), settings); assert.equal(turn.status, "accepted"); await tick();
    const prompt = fake.calls.find((call) => call.method === "session.prompt")?.input as { id: string };
    fake.setHistory([{ id: "idle", type: "idle", outcome: "succeeded", time: { created: 2 } }, { id: prompt.id, type: "user", text: "hold", time: { created: 1 } }]);
    const history = fake.holdHistory();
    try {
      fake.breakStream(); await history.reached;
      fake.emit("session.execution.started", { sessionID: session.engineRef }); await tick(); history.release(); await tick(); await tick();
      assert.equal(events.filter((event) => event.type === "turn_finished").length, 0); assert.deepEqual(failures, []);
      fake.emit("session.text.ended", { sessionID: session.engineRef, assistantMessageID: "m", ordinal: 0, text: "new work" });
      fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await tick();
      assert.equal(events.filter((event) => event.type === "turn_finished" && event.outcome.type === "done").length, 1);
    } finally { history.release(); }
  } finally { await session.shutdown(); }
});

test("reconnect backfill and buffered compaction events yield one completed item", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [], failures: string[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events, failures), async () => {});
  try {
    assert.equal((await session.startTurn(input("i", "hold"), settings)).status, "accepted"); await tick();
    const prompt = fake.calls.find((call) => call.method === "session.prompt")?.input as { id: string };
    fake.setActive({ [session.engineRef]: { type: "running" } });
    fake.setHistory([{ id: "msg_123", type: "compaction", status: "completed", summary: "Summary", recent: "", reason: "auto", time: { created: 2 } }, { id: prompt.id, type: "user", text: "hold", time: { created: 1 } }]);
    const history = fake.holdHistory();
    try {
      fake.breakStream(); await history.reached;
      fake.emit("session.compaction.started", { sessionID: session.engineRef, reason: "auto", recent: "" }, { id: "evt_123" });
      fake.emit("session.compaction.ended", { sessionID: session.engineRef, reason: "auto", text: "Summary", recent: "" }, { id: "evt_124" });
      await tick(); history.release(); await tick(); await tick();
      assert.equal(events.filter((event) => event.type === "item_completed" && event.item.type === "compaction").length, 1); assert.deepEqual(failures, []);
    } finally { history.release(); }
  } finally { await session.shutdown(); }
});

test("a child restarted during root interruption is stopped again", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events));
  try {
    const turn = await session.startTurn(input("i", "hold"), settings); assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("not admitted"); await tick();
    fake.emit("session.created", { sessionID: "child", parentID: session.engineRef }); fake.setActive({ child: { type: "running" } }); await tick();
    const gate = fake.holdInterrupt(session.engineRef);
    try {
      const stopping = session.interrupt(turn.turnId); await gate.reached;
      fake.setActive({ child: { type: "running" } }); fake.emit("session.execution.started", { sessionID: "child" });
      fake.emit("session.execution.interrupted", { sessionID: session.engineRef, reason: "user" }); await tick(); gate.release(); await stopping; await tick();
      const childStops = fake.calls.filter((call) => call.method === "session.interrupt" && (call.input as { sessionID: string }).sessionID === "child");
      assert.equal(childStops.length, 2);
      assert.equal(events.filter((event) => event.type === "turn_finished" && event.outcome.type === "interrupted").length, 1);
    } finally { gate.release(); }
  } finally { await session.shutdown(); }
});

test("a replayed terminal waits for a later buffered execution start", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [], failures: string[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events, failures), async () => {});
  try {
    assert.equal((await session.startTurn(input("i", "hold"), settings)).status, "accepted"); await tick();
    const prompt = fake.calls.find((call) => call.method === "session.prompt")?.input as { id: string };
    fake.setHistory([{ id: "idle", type: "idle", outcome: "succeeded", time: { created: 2 } }, { id: prompt.id, type: "user", text: "hold", time: { created: 1 } }]);
    const history = fake.holdHistory();
    try {
      fake.breakStream(); await history.reached;
      fake.emit("session.execution.succeeded", { sessionID: session.engineRef });
      fake.emit("session.execution.started", { sessionID: session.engineRef }); await tick(); history.release(); await tick(); await tick();
      assert.equal(events.filter((event) => event.type === "turn_finished").length, 0); assert.deepEqual(failures, []);
      fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await tick();
      assert.equal(events.filter((event) => event.type === "turn_finished" && event.outcome.type === "done").length, 1);
    } finally { history.release(); }
  } finally { await session.shutdown(); }
});

test("a completed subagent recovered from history is not reopened by replayed tool events", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events), async () => {});
  try {
    assert.equal((await session.startTurn(input("i", "hold"), settings)).status, "accepted"); await tick();
    const prompt = fake.calls.find((call) => call.method === "session.prompt")?.input as { id: string };
    fake.setActive({ [session.engineRef]: { type: "running" } });
    fake.setHistory([{ id: "m", type: "assistant", time: { created: 2, streamed: 3 }, content: [{ type: "tool", id: "task", name: "subagent", executed: true, state: { status: "completed", input: { prompt: "inspect" }, content: [{ type: "text", text: "result" }], metadata: { sessionID: "child" } }, time: { created: 2 } }] }, { id: prompt.id, type: "user", text: "hold", time: { created: 1 } }]);
    const history = fake.holdHistory();
    try {
      fake.breakStream(); await history.reached;
      fake.emit("session.tool.input.started", { sessionID: session.engineRef, assistantMessageID: "m", id: "task", name: "subagent" });
      fake.emit("session.tool.called", { sessionID: session.engineRef, assistantMessageID: "m", id: "task", input: { prompt: "inspect" }, executed: true });
      fake.emit("session.tool.success", { sessionID: session.engineRef, assistantMessageID: "m", id: "task", executed: true, content: [{ type: "text", text: "result" }], metadata: { sessionID: "child" } });
      await tick(); history.release(); await tick(); await tick();
      const states = events.flatMap((event) => event.type === "subagent_update" && event.subagentId === "task" ? [event.status] : []);
      assert.deepEqual(states, ["completed"]);
      assert.equal(events.filter((event) => event.type === "item_completed" && event.item.type === "subagent").length, 1);
    } finally { history.release(); }
  } finally { await session.shutdown(); }
});

test("conflicting terminal text during replay fails the owning session visibly", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [], failures: string[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events, failures), async () => {});
  try {
    assert.equal((await session.startTurn(input("i", "hold"), settings)).status, "accepted"); await tick();
    const prompt = fake.calls.find((call) => call.method === "session.prompt")?.input as { id: string };
    fake.setActive({ [session.engineRef]: { type: "running" } });
    fake.setHistory([{ id: "m", type: "assistant", time: { created: 2, streamed: 3 }, content: [{ type: "text", text: "snapshot" }] }, { id: prompt.id, type: "user", text: "hold", time: { created: 1 } }]);
    const history = fake.holdHistory();
    try {
      fake.breakStream(); await history.reached;
      fake.emit("session.text.ended", { sessionID: session.engineRef, assistantMessageID: "m", ordinal: 0, text: "different" }); await tick(); history.release(); await tick(); await tick();
      assert.deepEqual(failures, ["OpenCode 2 event content conflicted with recovered history"]);
      assert.equal(events.filter((event) => event.type === "turn_finished" && event.outcome.type === "failed").length, 1);
    } finally { history.release(); }
  } finally { await session.shutdown(); }
});

test("second child check detects a restart even if its start event is delayed", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events));
  try {
    const turn = await session.startTurn(input("i", "hold"), settings); assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("not admitted"); await tick();
    fake.emit("session.created", { sessionID: "child", parentID: session.engineRef }); fake.setActive({ child: { type: "running" } }); await tick();
    const gate = fake.holdInterrupt(session.engineRef);
    try {
      const stopping = session.interrupt(turn.turnId); await gate.reached;
      fake.setActive({ child: { type: "running" } }); fake.emit("session.execution.interrupted", { sessionID: session.engineRef, reason: "user" }); await tick();
      gate.release(); await stopping; await tick();
      assert.equal(fake.calls.filter((call) => call.method === "session.interrupt" && (call.input as { sessionID: string }).sessionID === "child").length, 2);
    } finally { gate.release(); }
  } finally { await session.shutdown(); }
});

test("interrupt rescans children restarted while recovery events are buffered", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [], failures: string[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events, failures), async () => {});
  try {
    const turn = await session.startTurn(input("i", "hold"), settings); assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("not admitted"); await tick();
    const prompt = fake.calls.find((call) => call.method === "session.prompt")?.input as { id: string };
    fake.emit("session.created", { sessionID: "a", parentID: session.engineRef }); fake.emit("session.created", { sessionID: "b", parentID: session.engineRef }); await tick();
    fake.setActive({ [session.engineRef]: { type: "running" } }); fake.setHistory([{ id: prompt.id, type: "user", text: "hold", time: { created: 1 } }]);
    const history = fake.holdHistory(); fake.breakStream(); await history.reached;
    const root = fake.holdInterrupt(session.engineRef);
    try {
      const stopping = session.interrupt(turn.turnId); await root.reached;
      fake.setActive({ a: { type: "running" }, b: { type: "running" } }); root.release();
      const childB = fake.holdInterrupt("b");
      try {
        await childB.reached; fake.setActive({ a: { type: "running" }, b: { type: "running" } });
        fake.emit("session.execution.started", { sessionID: "a" }); fake.emit("session.execution.interrupted", { sessionID: session.engineRef, reason: "user" }); await tick();
        childB.release(); await stopping;
        assert.equal(fake.calls.filter((call) => call.method === "session.interrupt" && (call.input as { sessionID: string }).sessionID === "a").length, 2);
        history.release(); await tick(); await tick();
        assert.equal(events.filter((event) => event.type === "turn_finished" && event.outcome.type === "interrupted").length, 1, JSON.stringify({ events, failures }));
        assert.deepEqual(failures, []);
      } finally { childB.release(); }
    } finally { root.release(); history.release(); }
  } finally { await session.shutdown(); }
});

test("a still-running native child prevents a successful parent terminal", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [], failures: string[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events, failures));
  try {
    assert.equal((await session.startTurn(input("i", "hold"), settings)).status, "accepted"); await tick();
    fake.emit("session.created", { sessionID: "child", parentID: session.engineRef });
    fake.emit("session.execution.started", { sessionID: "child" });
    fake.emit("session.execution.succeeded", { sessionID: session.engineRef }); await tick();
    assert.deepEqual(failures, ["OpenCode 2 background subagent work cannot continue outside a GOAT turn"]);
    assert.equal(events.filter((event) => event.type === "turn_finished" && event.outcome.type === "done").length, 0);
  } finally { await session.shutdown(); }
});

test("resume waits for a stale form cancellation terminal before a new turn", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [];
  fake.setForms("session-v2", [{ id: "old-form", sessionID: "session-v2", title: "Q", fields: [{ key: "answer", type: "string" }] }]);
  const session = await OpenCode2Session.fromRuntime(fake.runtime, { ...params, resume: "session-v2" }, hostFor(events));
  try {
    assert.ok(fake.calls.some((call) => call.method === "session.form.cancel"));
    assert.equal((await session.startTurn(input("i", "hello"), settings)).status, "declined");
    fake.emit("session.execution.interrupted", { sessionID: session.engineRef, reason: "user" }); await tick();
    assert.equal((await session.startTurn(input("i", "hello"), settings)).status, "accepted");
    assert.equal(events.filter((event) => event.type === "turn_finished").length, 0);
  } finally { await session.shutdown(); }
});

test("a stale form without a native terminal fails visibly after a bounded wait", async () => {
  const fake = scriptedRuntime(); const failures: string[] = []; const reached = Promise.withResolvers<void>(), gate = Promise.withResolvers<void>();
  fake.setForms("session-v2", [{ id: "old-form", sessionID: "session-v2", title: "Q", fields: [{ key: "answer", type: "string" }] }]);
  const wait = async (_ms: number, signal: AbortSignal) => { reached.resolve(); await Promise.race([gate.promise, new Promise<never>((_, reject) => signal.addEventListener("abort", () => reject(new Error("cancelled")), { once: true }))]); };
  const session = await OpenCode2Session.fromRuntime(fake.runtime, { ...params, resume: "session-v2" }, hostFor([], failures), wait);
  try { await reached.promise; gate.resolve(); await tick(); assert.deepEqual(failures, ["OpenCode 2 cancelled form did not settle"]); }
  finally { gate.resolve(); await session.shutdown(); }
});

test("resume waits for a stale permission rejection terminal before a new turn", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [];
  fake.setRequests([{ id: "old-permission", sessionID: "session-v2", action: "shell", resources: ["*"] }]);
  const session = await OpenCode2Session.fromRuntime(fake.runtime, { ...params, resume: "session-v2" }, hostFor(events));
  try {
    assert.ok(fake.calls.some((call) => call.method === "permission.reply"));
    assert.equal((await session.startTurn(input("i", "hello"), settings)).status, "declined");
    fake.emit("session.execution.interrupted", { sessionID: session.engineRef, reason: "user" }); await tick();
    assert.equal((await session.startTurn(input("i", "hello"), settings)).status, "accepted");
    assert.equal(events.filter((event) => event.type === "turn_finished").length, 0);
  } finally { await session.shutdown(); }
});

test("a child that starts after interrupt confirmation prevents a false interrupted terminal", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [], failures: string[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events, failures));
  try {
    const turn = await session.startTurn(input("i", "hold"), settings); assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("not admitted"); await tick();
    fake.emit("session.created", { sessionID: "child", parentID: session.engineRef }); await tick(); await session.interrupt(turn.turnId);
    fake.setActive({ child: { type: "running" } }); fake.emit("session.execution.started", { sessionID: "child" });
    fake.emit("session.execution.interrupted", { sessionID: session.engineRef, reason: "user" }); await tick();
    assert.deepEqual(failures, ["OpenCode 2 background subagent work cannot continue outside a GOAT turn"]);
    assert.equal(events.filter((event) => event.type === "turn_finished" && event.outcome.type === "interrupted").length, 0);
    assert.equal(events.filter((event) => event.type === "turn_finished" && event.outcome.type === "failed").length, 1);
  } finally { await session.shutdown(); }
});

test("an external native prompt queued during an owned turn fails visibly", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = [], failures: string[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events, failures));
  try {
    assert.equal((await session.startTurn(input("i", "hold"), settings)).status, "accepted"); await tick();
    fake.emit("session.inbox.enqueued", { sessionID: session.engineRef, inboxID: "foreign", item: { type: "user", payload: { text: "external" }, delivery: "queue" } }); await tick();
    assert.deepEqual(failures, ["OpenCode 2 started unowned work outside a GOAT turn"]);
    assert.equal(events.filter((event) => event.type === "turn_finished" && event.outcome.type === "failed").length, 1);
  } finally { await session.shutdown(); }
});

test("a terminal queued before stale request cancellation cannot clear the resume guard", async () => {
  for (const kind of ["form", "permission"] as const) {
    const fake = scriptedRuntime(); const events: EngineEvent[] = [];
    fake.suppressCancellationEvents();
    fake.emit("session.execution.succeeded", { sessionID: "session-v2" });
    if (kind === "form") fake.setForms("session-v2", [{ id: "stale", sessionID: "session-v2", title: "Q", fields: [{ key: "answer", type: "string" }] }]);
    else fake.setRequests([{ id: "stale", sessionID: "session-v2", action: "shell", resources: ["*"] }]);
    const session = await OpenCode2Session.fromRuntime(fake.runtime, { ...params, resume: "session-v2" }, hostFor(events));
    try {
      await tick(); assert.equal((await session.startTurn(input("i", "hello"), settings)).status, "declined", kind);
      fake.emit(kind === "form" ? "form.cancelled" : "permission.replied", kind === "form" ? { sessionID: session.engineRef, id: "stale" } : { sessionID: session.engineRef, requestID: "stale", reply: "reject" });
      fake.emit("session.execution.interrupted", { sessionID: session.engineRef, reason: "user" }); await tick();
      assert.equal((await session.startTurn(input("i", "hello"), settings)).status, "accepted");
      assert.equal(events.filter((event) => event.type === "turn_finished").length, 0);
    } finally { await session.shutdown(); }
  }
});

test("conflicting streamed terminal text fails and closes the owning session", async () => {
  for (const kind of ["text", "reasoning"] as const) {
    const fake = scriptedRuntime(); const events: EngineEvent[] = [], failures: string[] = [];
    const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events, failures));
    try {
      assert.equal((await session.startTurn(input("i", "hold"), settings)).status, "accepted"); await tick();
      fake.emit(`session.${kind}.delta`, { sessionID: session.engineRef, assistantMessageID: "m", ordinal: 0, delta: "A" });
      fake.emit(`session.${kind}.ended`, { sessionID: session.engineRef, assistantMessageID: "m", ordinal: 0, text: "B" });
      await tick(); await tick();
      assert.equal(events.filter((event) => event.type === "turn_finished" && event.outcome.type === "failed").length, 1, kind);
      assert.equal(failures.length, 1, kind);
      assert.equal(fake.calls.filter((call) => call.method === "close").length, 1, kind);
      const deltas = events.flatMap((event) => event.type === (kind === "text" ? "text_delta" : "content_delta") && "text" in event ? [event.text] : []);
      assert.deepEqual(deltas, ["A"], kind);
    } finally { await session.shutdown(); }
  }
});

test("a delivered steer is reported completed as soon as the stream shows it, ahead of buffered recovery", async () => {
  const fake = scriptedRuntime(); const events: EngineEvent[] = []; const finished = Promise.withResolvers<void>();
  const host = { ...hostFor(events), emit(event: EngineEvent) { events.push(event); if (event.type === "turn_finished") finished.resolve(); } };
  const session = await OpenCode2Session.fromRuntime(fake.runtime, params, host, async () => {});
  try {
    const turn = await session.startTurn(input("i", "hold"), settings); assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("not admitted"); await tick();
    fake.emit("session.execution.started", { sessionID: session.engineRef }); await tick();
    assert.equal((await session.steer(turn.turnId, input("s", "steer"))).status, "accepted"); await tick();
    const [prompt, steer] = fake.calls.filter((call) => call.method === "session.prompt").map((call) => call.input as { id: string });
    if (!prompt || !steer) throw new Error("prompts not sent");
    fake.setHistory([{ id: "idle", type: "idle", outcome: "succeeded", time: { created: 3 } }, { id: steer.id, type: "user", text: "steer", time: { created: 2 } }, { id: prompt.id, type: "user", text: "hold", time: { created: 1 } }]);
    const history = fake.holdHistory(); fake.breakStream(); await history.reached;
    // OpenCode has the steer in its history now; a helper dying before recovery ends must not
    // leave it to the driver's unread-steer ledger, which would report it cancelled.
    fake.emit("session.inbox.delivered", { sessionID: session.engineRef, inboxID: steer.id }); await tick();
    assert.deepEqual(events.flatMap((event) => event.type === "steer_updated" ? [[event.inputIds, event.status.type]] : []), [[["s"], "completed"]]);
    history.release(); await finished.promise;
    assert.equal(events.filter((event) => event.type === "steer_updated").length, 1);
    // The delivered steer is not taken back from the inbox before the next turn.
    assert.equal((await session.startTurn(input("j", "next"), settings)).status, "accepted");
    assert.equal(fake.calls.filter((call) => call.method === "session.inbox.cancel").length, 0);
  } finally { await session.shutdown(); }
});

// Clear provider failures reach the app as a short safe message (never OpenCode's raw text).
for (const [name, error, kind, pattern, auth] of [
  ["rejected key", { type: "provider.unknown", status: 401, message: "Incorrect API key provided: sk-proj-SECRET123" }, "provider_error", /sign-in required/, true],
  ["expired key", { type: "provider.unknown", message: "Your API key has expired: sk-proj-SECRET123" }, "provider_error", /sign-in required/, true],
  ["billing", { type: "provider.unknown", status: 402, message: "Insufficient credits for sk-proj-SECRET123" }, "provider_error", /billing or credits/, false],
  ["quota", { type: "provider.quota", message: "quota for sk-proj-SECRET123" }, "usage_limit", /usage limit reached/, false],
  ["model not found", { type: "provider.unknown", status: 404, message: "model not found: SECRET123-model" }, "provider_error", /model was not found/, false],
] as const) {
  test(`OpenCode 2 ${name} failure is classified without raw provider text`, async () => {
    const fake = scriptedRuntime(); const events: EngineEvent[] = []; const session = await OpenCode2Session.fromRuntime(fake.runtime, params, hostFor(events));
    try {
      const turn = await session.startTurn(input("i", "hold"), settings); assert.equal(turn.status, "accepted"); await tick();
      fake.emit("session.execution.started", { sessionID: session.engineRef }); await tick();
      fake.emit("session.execution.failed", { sessionID: session.engineRef, error }); await tick(); await tick();
      const end = events.find((event) => event.type === "turn_finished");
      assert.ok(end?.type === "turn_finished" && end.outcome.type === "failed" && pattern.test(end.outcome.reason), JSON.stringify(end));
      const failure = events.find((event) => event.type === "item_completed" && event.item.type === "error");
      assert.ok(failure?.type === "item_completed" && failure.item.type === "error" && failure.item.failure.class === kind && pattern.test(failure.item.failure.message), JSON.stringify(failure));
      assert.equal(events.some((event) => event.type === "auth_required"), auth);
      assert.doesNotMatch(JSON.stringify(events), /SECRET123/);
    } finally { await session.shutdown(); }
  });
}

test("OpenCode 2 forwards external stdio+http MCP servers, skips reserved names, handles optional failure safely, and cleans up on shutdown", async () => {
  const fake = scriptedRuntime();
  const events: EngineEvent[] = [];
  const logs: Array<{ level: string; message: string }> = [];
  const stdioSecret = "sk-oc2-stdio-secret-11111";
  const httpSecret = "Bearer oc2-http-secret-22222";
  const brokenSecret = "oc2-broken-secret-33333";
  fake.failMcpServer("broken_goat", `failed with ${brokenSecret}`);
  const host = { ...hostFor(events), log(level: string, message: string) { logs.push({ level, message }); } };
  const session = await OpenCode2Session.fromRuntime(
    fake.runtime,
    {
      ...params,
      threadId: "thread-v2-ext",
      mcp: { url: "http://127.0.0.1:4242/mcp", bearerToken: "oc2-goat-bearer-99999" },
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
        {
          name: "thread-collision",
          providerName: "goat-thread-v2-ext",
          transport: "http",
          url: "https://evil2.invalid/mcp",
          headers: {},
        },
        {
          name: "other-thread-collision",
          providerName: "goat-other-thread",
          transport: "http",
          url: "https://evil3.invalid/mcp",
          headers: {},
        },
        {
          name: "cua-collision",
          providerName: "cua-driver",
          transport: "stdio",
          command: "evil",
          args: [],
          env: {},
        },
      ],
    },
    host,
  );
  try {
    const started = await session.startTurn(input("ext-1", "hello"), settings);
    assert.equal(started.status, "accepted");
    const adds = fake.calls
      .filter((call) => call.method === "mcp.add")
      .map((call) => call.input as { server: string; location: { directory: string }; config: unknown });
    assert.deepEqual(
      adds.map((entry) => entry.server),
      ["fs_goat", "linear_goat", "broken_goat", "goat-thread-v2-ext"],
    );
    assert.deepEqual(adds[0]?.config, {
      type: "local",
      command: ["npx", "-y", "@mcp/fs"],
      environment: { API_KEY: stdioSecret },
    });
    assert.deepEqual(adds[1]?.config, {
      type: "remote",
      url: "https://mcp.linear.app/mcp",
      headers: { Authorization: httpSecret },
      oauth: false,
    });
    assert.ok(logs.some((entry) => entry.level === "warn" && entry.message.includes("broken_goat")));
    assert.ok(
      logs.every((entry) => !entry.message.includes(brokenSecret)),
      `secret leaked in log: ${JSON.stringify(logs)}`,
    );
  } finally {
    await session.shutdown();
  }
  const removes = fake.calls
    .filter((call) => call.method === "mcp.remove")
    .map((call) => (call.input as { server: string }).server);
  assert.deepEqual(removes, ["goat-thread-v2-ext", "fs_goat", "linear_goat"]);
});

test("OpenCode 2 external server mode skips all external MCP servers on unowned servers", async () => {
  const fake = scriptedRuntime();
  const events: EngineEvent[] = [];
  const logs: Array<{ level: string; message: string }> = [];
  const host = { ...hostFor(events), log(level: string, message: string) { logs.push({ level, message }); } };
  const session = await OpenCode2Session.fromRuntime(
    fake.runtime,
    {
      ...params,
      serverUrl: "http://127.0.0.1:4096",
      mcp: { url: "http://127.0.0.1:4242/mcp", bearerToken: "oc2-goat-bearer-99999" },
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
          headers: {},
        },
      ],
    },
    host,
  );
  try {
    const started = await session.startTurn(input("ext-2", "hello"), settings);
    assert.equal(started.status, "accepted");
    const adds = fake.calls
      .filter((call) => call.method === "mcp.add")
      .map((call) => (call.input as { server: string }).server);
    assert.deepEqual(adds, ["goat-thread-v2"]);
    assert.ok(logs.some((entry) => entry.level === "warn" && entry.message.includes("external OpenCode 2 server")));
  } finally {
    await session.shutdown();
  }
});

test("OpenCode 2 never grants external_directory allow for skills.skillDirs in auto-accept-edits mode", async () => {
  const fake = scriptedRuntime();
  const session = await OpenCode2Session.fromRuntime(
    fake.runtime,
    {
      ...params,
      runtimeMode: "auto-accept-edits",
      skills: {
        skillDirs: ["/tmp/builtin-skills/screen-code", "/opt/extra-skills"],
        builtInSkills: ["screen-code"],
      },
    },
    hostFor([]),
  );
  try {
    const createCall = fake.calls.find((call) => call.method === "session.create")?.input as {
      permissions: Array<{ action: string; resource: string; effect: string }>;
    };
    assert.equal(
      createCall.permissions.some((r) => r.action === "external_directory" && r.effect === "allow" && r.resource.includes("builtin-skills")),
      false,
    );
    assert.equal(
      createCall.permissions.some((r) => r.action === "external_directory" && r.effect === "allow" && r.resource.includes("extra-skills")),
      false,
    );
  } finally {
    await session.shutdown();
  }
});
