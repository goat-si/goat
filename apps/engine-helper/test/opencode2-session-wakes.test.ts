// OpenCode 2 session: out-of-turn requests, held background wakes and their continuations, and detached children.
import assert from "node:assert/strict";
import { test } from "node:test";
import type { EngineEvent } from "../src/protocol.ts";
import { OpenCode2Session } from "../src/engines/opencode2/session.ts";
import { scriptedRuntime } from "./fakes/opencode2-session.ts";
import { settings, params, tick, hostFor, input } from "./fakes/opencode2-session-fixtures.ts";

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
