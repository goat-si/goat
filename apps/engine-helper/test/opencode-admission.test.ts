import assert from "node:assert/strict";
import { test } from "node:test";
import { opencodeEngine } from "../src/engines/opencode/index.ts";
import type { EngineEvent } from "../src/protocol.ts";
import * as fake from "./fakes/opencode-sdk.ts";
import { params, settings } from "./opencode-admission-support.ts";

test("OpenCode 1 declines Plan before prompting", async () => {
  fake.reset();
  const session = await opencodeEngine.start(params, { emit() {}, log() {}, fail() {}, now: () => "2026-01-01T00:00:00Z" });
  try {
    const result = await session.startTurn([{ inputId: "i", text: "write a file", attachments: [] }], { ...settings, interactionMode: "plan" });
    assert.deepEqual(result, { status: "declined", reason: "OpenCode 1.x does not support Plan mode" });
    assert.equal(fake.calls.filter((call) => call.method === "prompt").length, 0);
  } finally { await session.shutdown(); }
});

test("background prompt offers a held continuation and replays its events once", async () => {
  fake.reset(); const events: EngineEvent[] = [], failures: string[] = [];
  const session = await opencodeEngine.start(params, { emit: (event) => events.push(event), log() {}, fail: (reason) => failures.push(reason), now: () => "2026-01-01T00:00:00Z" });
  try {
    await fake.sendEvent("message.updated", { sessionID: session.engineRef, info: { id: "background-prompt", sessionID: session.engineRef, role: "user", time: { created: 1 }, agent: "build", model: { providerID: "test", modelID: "model" } } });
    await fake.sendEvent("session.status", { sessionID: session.engineRef, status: { type: "busy" } });
    const offer = events.find((event) => event.type === "continuation_requested"); assert.ok(offer?.type === "continuation_requested");
    await fake.sendEvent("permission.asked", { id: "background-permission", sessionID: session.engineRef, permission: "bash", patterns: ["*"], metadata: {}, always: [] });
    assert.ok(events.some((event) => event.type === "session_request_opened" && event.key === "background-permission"));
    await session.answerRequest("background-permission", { outcome: "accept" });
    await fake.sendEvent("message.updated", { sessionID: session.engineRef, info: { id: "background-answer", sessionID: session.engineRef, role: "assistant", parentID: "background-prompt", time: {} } });
    await fake.sendEvent("message.part.updated", { sessionID: session.engineRef, part: { id: "background-part", sessionID: session.engineRef, messageID: "background-answer", type: "text", text: "hello" } });
    await fake.sendEvent("session.idle", { sessionID: session.engineRef });
    assert.equal(events.some((event) => event.type === "text_delta"), false);
    const start = await session.startContinuation!(offer.key, [], settings); assert.equal(start.status, "accepted");
    await new Promise<void>((resolve) => setImmediate(resolve)); await new Promise<void>((resolve) => setImmediate(resolve));
    assert.equal(events.filter((event) => event.type === "turn_finished" && event.outcome.type === "done").length, 1);
    assert.equal(events.filter((event) => event.type === "text_delta" && event.text === "hello").length, 1);
    assert.equal((await session.startContinuation!(offer.key, [], settings)).status, "declined"); assert.deepEqual(failures, []);
  } finally { await session.shutdown(); }
});

test("out-of-turn native requests are opened, answered and closed", async () => {
  fake.reset(); const events: EngineEvent[] = [], failures: string[] = [];
  const session = await opencodeEngine.start(params, { emit: (event) => events.push(event), log() {}, fail: (reason) => failures.push(reason), now: () => "2026-01-01T00:00:00Z" });
  try {
    await fake.sendEvent("permission.asked", { id: "outside-permission", sessionID: session.engineRef, permission: "bash", patterns: ["*"], metadata: {}, always: [] });
    await fake.sendEvent("question.asked", { id: "outside-question", sessionID: session.engineRef, questions: [{ header: "Color", question: "Choose", options: [{ label: "Blue", description: "Color" }] }] });
    assert.deepEqual(events.flatMap((event) => event.type === "session_request_opened" ? [event.key] : []), ["outside-permission", "outside-question"]);
    const question = events.find((event) => event.type === "session_request_opened" && event.key === "outside-question");
    assert.ok(question?.type === "session_request_opened" && question.item?.type === "user_input_request");
    assert.equal(question.item.questions[0]?.question, "Choose"); assert.equal(question.item.providerTurnId, null);
    await session.answerRequest("outside-permission", { outcome: "accept" }); await session.answerRequest("outside-question", { outcome: "answered", text: "Blue" });
    assert.deepEqual(events.flatMap((event) => event.type === "request_closed" ? [event.key] : []), ["outside-permission", "outside-question"]); assert.deepEqual(failures, []);
  } finally { await session.shutdown(); }
});

test("a user turn takes a held background continuation before native idle", async () => {
  fake.reset(); const events: EngineEvent[] = [], failures: string[] = [];
  const session = await opencodeEngine.start(params, { emit: (event) => events.push(event), log() {}, fail: (reason) => failures.push(reason), now: () => "2026-01-01T00:00:00Z" });
  try {
    await fake.sendEvent("message.updated", { sessionID: session.engineRef, info: { id: "background", sessionID: session.engineRef, role: "user", time: {} } });
    await fake.sendEvent("session.status", { sessionID: session.engineRef, status: { type: "busy" } });
    const offer = events.find((event) => event.type === "continuation_requested"); assert.ok(offer?.type === "continuation_requested");
    fake.setNativeStatus(session.engineRef, "busy");
    const starting = session.startTurn([{ inputId: "new", text: "hold", attachments: [] }], settings);
    assert.equal((await starting).status, "accepted");
    await new Promise<void>((resolve) => setImmediate(resolve)); assert.equal(fake.calls.filter((call) => call.method === "prompt").length, 0);
    fake.setNativeStatus(session.engineRef, "idle"); await fake.sendEvent("session.idle", { sessionID: session.engineRef });
    await new Promise<void>((resolve) => setImmediate(resolve)); assert.equal(fake.calls.filter((call) => call.method === "prompt").length, 1);
    assert.ok(events.some((event) => event.type === "continuation_withdrawn" && event.key === offer.key));
    assert.deepEqual(failures, []);
  } finally { await session.shutdown(); }
});

test("a rejected user prompt preserves the held background continuation", async () => {
  fake.reset(); const events: EngineEvent[] = [];
  const session = await opencodeEngine.start(params, { emit: (event) => events.push(event), log() {}, fail: () => {}, now: () => "2026-01-01T00:00:00Z" });
  try {
    await fake.sendEvent("message.updated", { sessionID: session.engineRef, info: { id: "background", sessionID: session.engineRef, role: "user", time: {} } });
    await fake.sendEvent("session.status", { sessionID: session.engineRef, status: { type: "busy" } });
    const offer = events.find((event) => event.type === "continuation_requested"); assert.ok(offer?.type === "continuation_requested");
    await fake.sendEvent("session.idle", { sessionID: session.engineRef });
    assert.equal((await session.startTurn([{ inputId: "i", text: "reject-prompt", attachments: [] }], settings)).status, "declined");
    assert.equal(events.filter((event) => event.type === "continuation_requested" && event.key === offer.key).length, 2);
    assert.equal((await session.startContinuation!(offer.key, [], settings)).status, "accepted");
  } finally { await session.shutdown(); }
});

test("shutdown releases a user turn waiting for held background work", async () => {
  fake.reset(); const events: EngineEvent[] = [];
  const session = await opencodeEngine.start(params, { emit: (event) => events.push(event), log() {}, fail: () => {}, now: () => "2026-01-01T00:00:00Z" });
  await fake.sendEvent("message.updated", { sessionID: session.engineRef, info: { id: "background", sessionID: session.engineRef, role: "user", time: {} } });
  await fake.sendEvent("session.status", { sessionID: session.engineRef, status: { type: "busy" } });
  const starting = session.startTurn([{ inputId: "i", text: "hold", attachments: [] }], settings);
  await session.shutdown();
  assert.equal((await starting).status, "accepted"); assert.equal(fake.calls.filter((call) => call.method === "prompt").length, 0);
  assert.equal(events.filter((event) => event.type === "turn_finished" && event.outcome.type === "interrupted").length, 1);
  assert.equal(events.filter((event) => event.type === "continuation_withdrawn").length, 1);
});

test("interrupt cancels a deferred prompt and never sends it", async () => {
  fake.reset(); const events: EngineEvent[] = []; const ended = Promise.withResolvers<void>();
  const session = await opencodeEngine.start(params, { emit: (event) => { events.push(event); if (event.type === "turn_finished") ended.resolve(); }, log() {}, fail: () => {}, now: () => "2026-01-01T00:00:00Z" });
  try {
    await fake.sendEvent("message.updated", { sessionID: session.engineRef, info: { id: "background", sessionID: session.engineRef, role: "user", time: {} } });
    await fake.sendEvent("session.status", { sessionID: session.engineRef, status: { type: "busy" } });
    const turn = await session.startTurn([{ inputId: "i", text: "hold", attachments: [] }], settings); assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("not admitted");
    assert.equal((await session.steer(turn.turnId, [{ inputId: "s", text: "steer", attachments: [] }])).status, "declined");
    await session.interrupt(turn.turnId); await ended.promise;
    assert.equal(fake.calls.filter((call) => call.method === "prompt").length, 0);
    assert.equal(events.filter((event) => event.type === "turn_finished" && event.outcome.type === "interrupted").length, 1);
  } finally { await session.shutdown(); }
});

test("a deferred turn can answer a background question before sending its prompt", async () => {
  fake.reset(); const events: EngineEvent[] = [];
  const session = await opencodeEngine.start(params, { emit: (event) => events.push(event), log() {}, fail: () => {}, now: () => "2026-01-01T00:00:00Z" });
  try {
    await fake.sendEvent("message.updated", { sessionID: session.engineRef, info: { id: "background", sessionID: session.engineRef, role: "user", time: {} } });
    await fake.sendEvent("session.status", { sessionID: session.engineRef, status: { type: "busy" } });
    const turn = await session.startTurn([{ inputId: "i", text: "hold", attachments: [] }], settings); assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("not admitted");
    await fake.sendEvent("question.asked", { id: "deferred-question", sessionID: session.engineRef, questions: [{ header: "Color", question: "Choose", options: [{ label: "Blue", description: "Color" }] }] });
    await new Promise<void>((resolve) => setImmediate(resolve));
    assert.ok(events.some((event) => event.type === "request_opened" && event.key === "deferred-question" && event.turnId === turn.turnId));
    assert.equal(fake.calls.filter((call) => call.method === "prompt").length, 0);
    await session.answerRequest("deferred-question", { outcome: "answered", text: "Blue" });
    await fake.sendEvent("session.idle", { sessionID: session.engineRef }); await new Promise<void>((resolve) => setImmediate(resolve));
    assert.equal(fake.calls.filter((call) => call.method === "prompt").length, 1);
  } finally { await session.shutdown(); }
});

test("deferred prompt rejection ends the accepted turn as failed", async () => {
  fake.reset(); const events: EngineEvent[] = []; const ended = Promise.withResolvers<void>();
  const session = await opencodeEngine.start(params, { emit: (event) => { events.push(event); if (event.type === "turn_finished") ended.resolve(); }, log() {}, fail: () => {}, now: () => "2026-01-01T00:00:00Z" });
  try {
    await fake.sendEvent("message.updated", { sessionID: session.engineRef, info: { id: "background", sessionID: session.engineRef, role: "user", time: {} } });
    await fake.sendEvent("session.status", { sessionID: session.engineRef, status: { type: "busy" } });
    assert.equal((await session.startTurn([{ inputId: "i", text: "reject-prompt", attachments: [] }], settings)).status, "accepted");
    await fake.sendEvent("session.idle", { sessionID: session.engineRef }); await ended.promise;
    assert.equal(events.filter((event) => event.type === "turn_finished" && event.outcome.type === "failed").length, 1);
    assert.equal(fake.calls.filter((call) => call.method === "prompt").length, 1);
  } finally { await session.shutdown(); }
});

test("a turn taking a background prompt before busy is accepted without blocking", async () => {
  fake.reset(); const events: EngineEvent[] = [];
  const session = await opencodeEngine.start(params, { emit: (event) => events.push(event), log() {}, fail: () => {}, now: () => "2026-01-01T00:00:00Z" });
  try {
    await fake.sendEvent("message.updated", { sessionID: session.engineRef, info: { id: "background", sessionID: session.engineRef, role: "user", time: {} } });
    const turn = await session.startTurn([{ inputId: "i", text: "hold", attachments: [] }], settings); assert.equal(turn.status, "accepted");
    await fake.sendEvent("session.status", { sessionID: session.engineRef, status: { type: "busy" } });
    await fake.sendEvent("question.asked", { id: "q-pre-offer", sessionID: session.engineRef, questions: [{ header: "Q", question: "Confirm?", options: [] }] });
    await new Promise<void>((resolve) => setImmediate(resolve)); assert.ok(events.some((event) => event.type === "request_opened" && event.key === "q-pre-offer"));
    assert.equal(fake.calls.filter((call) => call.method === "prompt").length, 0);
  } finally { await session.shutdown(); }
});

test("a deferred prompt waits through a later buffered busy cycle", async () => {
  fake.reset(); const session = await opencodeEngine.start(params, { emit() {}, log() {}, fail() {}, now: () => "2026-01-01T00:00:00Z" });
  try {
    const prompt = async (id: string) => { await fake.sendEvent("message.updated", { sessionID: session.engineRef, info: { id, sessionID: session.engineRef, role: "user", time: {} } }); await fake.sendEvent("session.status", { sessionID: session.engineRef, status: { type: "busy" } }); };
    await prompt("first"); await fake.sendEvent("session.idle", { sessionID: session.engineRef }); await prompt("second");
    assert.equal((await session.startTurn([{ inputId: "i", text: "hold", attachments: [] }], settings)).status, "accepted");
    await new Promise<void>((resolve) => setImmediate(resolve)); assert.equal(fake.calls.filter((call) => call.method === "prompt").length, 0);
    await fake.sendEvent("session.idle", { sessionID: session.engineRef }); await new Promise<void>((resolve) => setImmediate(resolve));
    assert.equal(fake.calls.filter((call) => call.method === "prompt").length, 1);
  } finally { await session.shutdown(); }
});

test("an uncertain deferred prompt fences later turns", async () => {
  fake.reset(); const ended = Promise.withResolvers<void>();
  const session = await opencodeEngine.start(params, { emit: (event) => { if (event.type === "turn_finished") ended.resolve(); }, log() {}, fail() {}, now: () => "2026-01-01T00:00:00Z" });
  try {
    await fake.sendEvent("message.updated", { sessionID: session.engineRef, info: { id: "background", sessionID: session.engineRef, role: "user", time: {} } });
    await fake.sendEvent("session.status", { sessionID: session.engineRef, status: { type: "busy" } });
    assert.equal((await session.startTurn([{ inputId: "i", text: "fail-prompt", attachments: [] }], settings)).status, "accepted");
    await fake.sendEvent("session.idle", { sessionID: session.engineRef }); await ended.promise;
    assert.equal((await session.startTurn([{ inputId: "next", text: "hold", attachments: [] }], settings)).status, "declined");
  } finally { await session.shutdown(); }
});

test("deleting the native session withdraws a held continuation", async () => {
  fake.reset(); const events: EngineEvent[] = [], failures: string[] = [];
  const session = await opencodeEngine.start(params, { emit: (event) => events.push(event), log() {}, fail: (reason) => failures.push(reason), now: () => "2026-01-01T00:00:00Z" });
  try {
    await fake.sendEvent("message.updated", { sessionID: session.engineRef, info: { id: "background", sessionID: session.engineRef, role: "user", time: {} } });
    await fake.sendEvent("session.status", { sessionID: session.engineRef, status: { type: "busy" } });
    const offer = events.find((event) => event.type === "continuation_requested"); assert.ok(offer?.type === "continuation_requested");
    await fake.sendEvent("session.deleted", { info: { id: session.engineRef } });
    assert.ok(events.some((event) => event.type === "continuation_withdrawn" && event.key === offer.key));
    assert.equal((await session.startContinuation!(offer.key, [], settings)).status, "declined"); assert.equal(failures.length, 1);
  } finally { await session.shutdown(); }
});

test("background context overflow before busy does not discard the offer", async () => {
  fake.reset(); const events: EngineEvent[] = [];
  const session = await opencodeEngine.start(params, { emit: (event) => events.push(event), log() {}, fail: () => {}, now: () => "2026-01-01T00:00:00Z" });
  try {
    await fake.sendEvent("message.updated", { sessionID: session.engineRef, info: { id: "background", sessionID: session.engineRef, role: "user", time: {} } });
    await fake.sendEvent("session.error", { sessionID: session.engineRef, error: { name: "ContextOverflowError", data: {} } });
    await fake.sendEvent("session.status", { sessionID: session.engineRef, status: { type: "busy" } });
    assert.ok(events.some((event) => event.type === "continuation_requested"));
  } finally { await session.shutdown(); }
});

test("a later background execution is offered after replayed idle", async () => {
  fake.reset(); const events: EngineEvent[] = [];
  const session = await opencodeEngine.start(params, { emit: (event) => events.push(event), log() {}, fail: () => {}, now: () => "2026-01-01T00:00:00Z" });
  try {
    const prompt = async (id: string) => { await fake.sendEvent("message.updated", { sessionID: session.engineRef, info: { id, sessionID: session.engineRef, role: "user", time: {} } }); await fake.sendEvent("session.status", { sessionID: session.engineRef, status: { type: "busy" } }); };
    await prompt("first"); const first = events.find((event) => event.type === "continuation_requested"); assert.ok(first?.type === "continuation_requested");
    await fake.sendEvent("session.idle", { sessionID: session.engineRef }); await prompt("second");
    assert.equal((await session.startContinuation!(first.key, [], settings)).status, "accepted");
    await new Promise<void>((resolve) => setImmediate(resolve)); await new Promise<void>((resolve) => setImmediate(resolve));
    const offers = events.filter((event) => event.type === "continuation_requested"); assert.equal(offers.length, 2);
    assert.notEqual(offers[0]?.key, offers[1]?.key);
  } finally { await session.shutdown(); }
});

test("prompt submission failure does not report a turn as accepted", async () => {
  fake.reset();
  const events: EngineEvent[] = [];
  const host = { emit: (event: EngineEvent) => events.push(event), log() {}, fail(reason: string) { throw new Error(reason); }, now: () => "2026-01-01T00:00:00Z" };
  const session = await opencodeEngine.start(params, host);
  try {
    const result = await session.startTurn([{ inputId: "input", text: "fail-prompt", attachments: [] }], settings);
    assert.equal(result.status, "unknown");
    assert.equal(fake.calls.filter((call) => call.method === "prompt").length, 1);
    assert.equal(events.some((event) => event.type === "turn_finished"), false);
  } finally {
    await session.shutdown();
  }
});

test("a bare 1.x /compact uses the native summarize request and completes after admission", async () => {
  fake.reset(); const events: EngineEvent[] = []; const finished = Promise.withResolvers<void>();
  const host = { emit(event: EngineEvent) { events.push(event); if (event.type === "turn_finished") finished.resolve(); }, log() {}, fail(reason: string) { throw new Error(reason); }, now: () => "2026-01-01T00:00:00Z" };
  const session = await opencodeEngine.start(params, host); const gate = fake.holdPrompt();
  try {
    const starting = session.startTurn([{ inputId: "i", text: "/compact", attachments: [] }], settings); await gate.reached;
    assert.equal(events.length, 0); assert.equal(fake.calls.filter((call) => call.method === "prompt").length, 0);
    const summarize = fake.calls.find((call) => call.method === "summarize")?.args as { sessionID: string; providerID: string; modelID: string; auto: boolean };
    assert.deepEqual(summarize, { sessionID: session.engineRef, providerID: "test", modelID: "model", auto: false });
    gate.release(); assert.equal((await starting).status, "accepted"); await finished.promise;
    assert.equal(events.filter((event) => event.type === "item_completed" && event.item.type === "compaction").length, 1);
    assert.equal(events.filter((event) => event.type === "turn_finished" && event.outcome.type === "done").length, 1);
  } finally { gate.release(); await session.shutdown(); }
});

test("shutdown releases a stalled 1.x compaction admission without a late acceptance", async () => {
  fake.reset(); const events: EngineEvent[] = [];
  const host = { emit(event: EngineEvent) { events.push(event); }, log() {}, fail(reason: string) { throw new Error(reason); }, now: () => "2026-01-01T00:00:00Z" };
  const session = await opencodeEngine.start(params, host); const gate = fake.holdPrompt(true);
  try {
    const starting = session.startTurn([{ inputId: "i", text: "/compact", attachments: [] }], settings); let settled = false; void starting.then(() => { settled = true; }); await gate.reached;
    await session.shutdown(); await new Promise<void>((resolve) => setImmediate(resolve)); assert.equal(settled, true); assert.equal((await starting).status, "unknown");
    const count = events.length; gate.release(); await new Promise<void>((resolve) => setImmediate(resolve));
    assert.equal(events.length, count); assert.equal(events.filter((event) => event.type === "turn_finished").length, 0);
  } finally { gate.release(); await session.shutdown(); }
});

test("a definite prompt rejection is declined and permits a later turn", async () => {
  fake.reset();
  const host = { emit(_event: EngineEvent) {}, log() {}, fail(reason: string) { throw new Error(reason); }, now: () => "2026-01-01T00:00:00Z" };
  const session = await opencodeEngine.start(params, host);
  try {
    assert.equal((await session.startTurn([{ inputId: "i", text: "reject-prompt", attachments: [] }], settings)).status, "declined");
    assert.equal((await session.startTurn([{ inputId: "i", text: "hold", attachments: [] }], settings)).status, "accepted");
  } finally { await session.shutdown(); }
});

test("an uncertain steer cannot be silently resent as a later turn", async () => {
  fake.reset(); const finished = Promise.withResolvers<void>();
  const host = { emit(event: EngineEvent) { if (event.type === "turn_finished") finished.resolve(); }, log() {}, fail(reason: string) { throw new Error(reason); }, now: () => "2026-01-01T00:00:00Z" };
  const session = await opencodeEngine.start(params, host);
  try {
    const turn = await session.startTurn([{ inputId: "i", text: "hold", attachments: [] }], settings);
    assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("turn not admitted");
    await fake.sendEvent("session.status", { sessionID: session.engineRef, status: { type: "busy" } });
    await new Promise<void>((resolve) => setImmediate(resolve));
    assert.equal((await session.steer(turn.turnId, [{ inputId: "s", text: "fail-prompt", attachments: [] }])).status, "unknown");
    await session.interrupt(turn.turnId); await finished.promise;
    assert.equal((await session.startTurn([{ inputId: "n", text: "hold again", attachments: [] }], settings)).status, "declined");
  } finally { await session.shutdown(); }
});

test("an uncertain steer followed by native idle terminates the turn visibly", async () => {
  fake.reset(); const events: EngineEvent[] = []; const finished = Promise.withResolvers<void>();
  const host = { emit(event: EngineEvent) { events.push(event); if (event.type === "turn_finished") finished.resolve(); }, log() {}, fail(reason: string) { throw new Error(reason); }, now: () => "2026-01-01T00:00:00Z" };
  const session = await opencodeEngine.start(params, host);
  try {
    const turn = await session.startTurn([{ inputId: "i", text: "hold", attachments: [] }], settings);
    assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("turn not admitted");
    await fake.sendEvent("session.status", { sessionID: session.engineRef, status: { type: "busy" } }); await new Promise<void>((resolve) => setImmediate(resolve));
    assert.equal((await session.steer(turn.turnId, [{ inputId: "unknown", text: "fail-prompt", attachments: [] }])).status, "unknown");
    await fake.sendEvent("session.idle", { sessionID: session.engineRef });
    await new Promise<void>((resolve) => setImmediate(resolve));
    const terminal = events.find((event) => event.type === "turn_finished");
    assert.equal(terminal?.type === "turn_finished" && terminal.outcome.type, "failed");
    assert.equal(events.filter((event) => event.type === "steer_updated").length, 0);
  } finally { await session.shutdown(); }
});

test("idle before an uncertain steer reply is reconciled after the reply", async () => {
  fake.reset(); const events: EngineEvent[] = []; const finished = Promise.withResolvers<void>();
  const host = { emit(event: EngineEvent) { events.push(event); if (event.type === "turn_finished") finished.resolve(); }, log() {}, fail(reason: string) { throw new Error(reason); }, now: () => "2026-01-01T00:00:00Z" };
  const session = await opencodeEngine.start(params, host);
  try {
    const turn = await session.startTurn([{ inputId: "i", text: "hold", attachments: [] }], settings);
    assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("turn not admitted");
    await fake.sendEvent("session.status", { sessionID: session.engineRef, status: { type: "busy" } }); await new Promise<void>((resolve) => setImmediate(resolve));
    const gate = fake.holdPrompt();
    try {
      const steering = session.steer(turn.turnId, [{ inputId: "unknown", text: "fail-prompt", attachments: [] }]); await gate.reached;
      await fake.sendEvent("session.idle", { sessionID: session.engineRef }); gate.release();
      assert.equal((await steering).status, "unknown"); await finished.promise;
      const terminal = events.find((event) => event.type === "turn_finished");
      assert.equal(terminal?.type === "turn_finished" && terminal.outcome.type, "failed");
      assert.equal(events.filter((event) => event.type === "steer_updated").length, 0);
    } finally { gate.release(); }
  } finally { await session.shutdown(); }
});

test("native activity after an early idle supersedes it before an uncertain steer reply", async () => {
  fake.reset(); const events: EngineEvent[] = []; const finished = Promise.withResolvers<void>();
  const host = { emit(event: EngineEvent) { events.push(event); if (event.type === "turn_finished") finished.resolve(); }, log() {}, fail(reason: string) { throw new Error(reason); }, now: () => "2026-01-01T00:00:00Z" };
  const session = await opencodeEngine.start(params, host);
  try {
    const turn = await session.startTurn([{ inputId: "i", text: "hold", attachments: [] }], settings);
    assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("turn not admitted");
    await fake.sendEvent("session.status", { sessionID: session.engineRef, status: { type: "busy" } }); await new Promise<void>((resolve) => setImmediate(resolve));
    const gate = fake.holdPrompt();
    try {
      const steering = session.steer(turn.turnId, [{ inputId: "unknown", text: "fail-prompt", attachments: [] }]); await gate.reached;
      await fake.sendEvent("session.idle", { sessionID: session.engineRef });
      await fake.sendEvent("session.status", { sessionID: session.engineRef, status: { type: "busy" } });
      gate.release(); assert.equal((await steering).status, "unknown");
      await new Promise<void>((resolve) => setImmediate(resolve));
      assert.equal(events.filter((event) => event.type === "turn_finished").length, 0);
      await fake.sendEvent("session.idle", { sessionID: session.engineRef }); await finished.promise;
      const terminal = events.find((event) => event.type === "turn_finished");
      assert.equal(terminal?.type === "turn_finished" && terminal.outcome.type, "failed");
    } finally { gate.release(); }
  } finally { await session.shutdown(); }
});

test("busy supersedes an uncertain steer's deferred idle callback", async () => {
  fake.reset(); const events: EngineEvent[] = []; const finished = Promise.withResolvers<void>();
  const host = { emit(event: EngineEvent) { events.push(event); if (event.type === "turn_finished") finished.resolve(); }, log() {}, fail(reason: string) { throw new Error(reason); }, now: () => "2026-01-01T00:00:00Z" };
  const session = await opencodeEngine.start(params, host);
  try {
    const turn = await session.startTurn([{ inputId: "i", text: "hold", attachments: [] }], settings);
    assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("turn not admitted");
    await fake.sendEvent("session.status", { sessionID: session.engineRef, status: { type: "busy" } }); await new Promise<void>((resolve) => setImmediate(resolve));
    const prompt = fake.holdPrompt();
    try {
      const steering = session.steer(turn.turnId, [{ inputId: "unknown", text: "fail-prompt", attachments: [] }]); await prompt.reached;
      await fake.sendEvent("session.idle", { sessionID: session.engineRef }); prompt.release();
      assert.equal((await steering).status, "unknown");
      await fake.sendEvent("session.status", { sessionID: session.engineRef, status: { type: "busy" } }); await new Promise<void>((resolve) => setImmediate(resolve));
      assert.equal(events.filter((event) => event.type === "turn_finished").length, 0);
      await fake.sendEvent("session.idle", { sessionID: session.engineRef }); await finished.promise;
      const terminal = events.find((event) => event.type === "turn_finished");
      assert.equal(terminal?.type === "turn_finished" && terminal.outcome.type, "failed");
      assert.equal(events.filter((event) => event.type === "steer_updated").length, 0);
    } finally { prompt.release(); }
  } finally { await session.shutdown(); }
});

test("busy supersedes an in-flight idle reconciliation for an accepted steer", async () => {
  fake.reset(); const events: EngineEvent[] = []; const finished = Promise.withResolvers<void>();
  const host = { emit(event: EngineEvent) { events.push(event); if (event.type === "turn_finished") finished.resolve(); }, log() {}, fail(reason: string) { throw new Error(reason); }, now: () => "2026-01-01T00:00:00Z" };
  const session = await opencodeEngine.start(params, host);
  try {
    const turn = await session.startTurn([{ inputId: "i", text: "hold", attachments: [] }], settings);
    assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("turn not admitted");
    await fake.sendEvent("session.status", { sessionID: session.engineRef, status: { type: "busy" } }); await new Promise<void>((resolve) => setImmediate(resolve));
    const prompt = fake.holdPrompt(); const status = fake.holdStatus();
    try {
      const steering = session.steer(turn.turnId, [{ inputId: "steer", text: "unread-steer", attachments: [] }]); await prompt.reached;
      fake.setNativeStatus(session.engineRef, "idle"); await fake.sendEvent("session.idle", { sessionID: session.engineRef });
      prompt.release(); assert.equal((await steering).status, "accepted"); await status.reached;
      await fake.sendEvent("session.status", { sessionID: session.engineRef, status: { type: "busy" } });
      status.release(); await new Promise<void>((resolve) => setImmediate(resolve));
      assert.equal(events.filter((event) => event.type === "turn_finished").length, 0);
      await fake.sendEvent("session.idle", { sessionID: session.engineRef }); await finished.promise;
      const terminal = events.find((event) => event.type === "turn_finished");
      assert.equal(terminal?.type === "turn_finished" && terminal.outcome.type, "done");
    } finally { prompt.release(); status.release(); }
  } finally { await session.shutdown(); }
});

test("a queued busy event overtakes an idle status snapshot during steer reconciliation", async () => {
  fake.reset(); const events: EngineEvent[] = []; const finished = Promise.withResolvers<void>();
  const host = { emit(event: EngineEvent) { events.push(event); if (event.type === "turn_finished") finished.resolve(); }, log() {}, fail(reason: string) { throw new Error(reason); }, now: () => "2026-01-01T00:00:00Z" };
  const session = await opencodeEngine.start(params, host);
  try {
    const turn = await session.startTurn([{ inputId: "i", text: "hold", attachments: [] }], settings);
    assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("turn not admitted");
    await fake.sendEvent("session.status", { sessionID: session.engineRef, status: { type: "busy" } }); await new Promise<void>((resolve) => setImmediate(resolve));
    assert.equal((await session.steer(turn.turnId, [{ inputId: "steer", text: "unread-steer", attachments: [] }])).status, "accepted");
    await new Promise<void>((resolve) => setImmediate(resolve));
    fake.setNativeStatus(session.engineRef, "idle"); const status = fake.holdStatus(true);
    try {
      const idle = fake.sendEvent("session.idle", { sessionID: session.engineRef }); await status.reached;
      fake.setNativeStatus(session.engineRef, "busy"); const busy = fake.sendEvent("session.status", { sessionID: session.engineRef, status: { type: "busy" } });
      await new Promise<void>((resolve) => setImmediate(resolve)); status.release(); await Promise.all([idle, busy]);
      await new Promise<void>((resolve) => setImmediate(resolve));
      assert.equal(events.filter((event) => event.type === "turn_finished" || event.type === "steer_updated").length, 0);
      fake.setNativeStatus(session.engineRef, "idle"); await fake.sendEvent("session.idle", { sessionID: session.engineRef }); await finished.promise;
      const terminal = events.find((event) => event.type === "turn_finished"); assert.equal(terminal?.type === "turn_finished" && terminal.outcome.type, "done");
    } finally { status.release(); }
  } finally { await session.shutdown(); }
});

test("an older idle status response cannot overtake a newer reconciliation", async () => {
  fake.reset(); const events: EngineEvent[] = []; const finished = Promise.withResolvers<void>();
  const host = { emit(event: EngineEvent) { events.push(event); if (event.type === "turn_finished") finished.resolve(); }, log() {}, fail(reason: string) { throw new Error(reason); }, now: () => "2026-01-01T00:00:00Z" };
  const session = await opencodeEngine.start(params, host);
  try {
    const turn = await session.startTurn([{ inputId: "i", text: "hold", attachments: [] }], settings);
    assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("turn not admitted");
    await fake.sendEvent("session.status", { sessionID: session.engineRef, status: { type: "busy" } }); await new Promise<void>((resolve) => setImmediate(resolve));
    assert.equal((await session.steer(turn.turnId, [{ inputId: "steer", text: "unread-steer", attachments: [] }])).status, "accepted");
    await new Promise<void>((resolve) => setImmediate(resolve));
    fake.setNativeStatus(session.engineRef, "idle"); const first = fake.holdStatus(true);
    try {
      await fake.sendEvent("session.idle", { sessionID: session.engineRef }); await first.reached;
      fake.setNativeStatus(session.engineRef, "busy"); const second = fake.holdStatus(true);
      try {
        await fake.sendEvent("session.status", { sessionID: session.engineRef, status: { type: "idle" } }); await second.reached;
        first.release(); await new Promise<void>((resolve) => setImmediate(resolve));
        assert.equal(events.filter((event) => event.type === "turn_finished" || event.type === "steer_updated").length, 0);
        second.release(); await new Promise<void>((resolve) => setImmediate(resolve));
        assert.equal(events.filter((event) => event.type === "turn_finished").length, 0);
        fake.setNativeStatus(session.engineRef, "idle"); await fake.sendEvent("session.idle", { sessionID: session.engineRef }); await finished.promise;
        const terminal = events.find((event) => event.type === "turn_finished"); assert.equal(terminal?.type === "turn_finished" && terminal.outcome.type, "done");
      } finally { second.release(); }
    } finally { first.release(); }
  } finally { await session.shutdown(); }
});

test("newer idle reconciliation can finish while the superseded read is stalled", async () => {
  fake.reset(); const events: EngineEvent[] = [];
  const host = { emit(event: EngineEvent) { events.push(event); }, log() {}, fail(reason: string) { throw new Error(reason); }, now: () => "2026-01-01T00:00:00Z" };
  const session = await opencodeEngine.start(params, host);
  try {
    const turn = await session.startTurn([{ inputId: "i", text: "hold", attachments: [] }], settings);
    assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("turn not admitted");
    await fake.sendEvent("session.status", { sessionID: session.engineRef, status: { type: "busy" } }); await new Promise<void>((resolve) => setImmediate(resolve));
    const prompt = fake.holdPrompt(); fake.setNativeStatus(session.engineRef, "idle"); const first = fake.holdStatus(true);
    try {
      const steering = session.steer(turn.turnId, [{ inputId: "steer", text: "unread-steer", attachments: [] }]); await prompt.reached;
      await fake.sendEvent("session.idle", { sessionID: session.engineRef }); prompt.release();
      assert.equal((await steering).status, "accepted"); await first.reached;
      const second = fake.holdStatus(true);
      try {
        await fake.sendEvent("session.idle", { sessionID: session.engineRef }); await second.reached;
        second.release(); await new Promise<void>((resolve) => setImmediate(resolve));
        const settled = events.findIndex((event) => event.type === "steer_updated");
        const terminal = events.findIndex((event) => event.type === "turn_finished");
        assert.ok(settled >= 0 && terminal > settled);
      } finally { second.release(); }
    } finally { first.release(); prompt.release(); }
  } finally { await session.shutdown(); }
});

test("steer message reconciliation keeps the event reader available for newer activity", async () => {
  fake.reset(); const events: EngineEvent[] = []; const finished = Promise.withResolvers<void>();
  const host = { emit(event: EngineEvent) { events.push(event); if (event.type === "turn_finished") finished.resolve(); }, log() {}, fail(reason: string) { throw new Error(reason); }, now: () => "2026-01-01T00:00:00Z" };
  const session = await opencodeEngine.start(params, host);
  try {
    const turn = await session.startTurn([{ inputId: "i", text: "hold", attachments: [] }], settings);
    assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("turn not admitted");
    await fake.sendEvent("session.status", { sessionID: session.engineRef, status: { type: "busy" } }); await new Promise<void>((resolve) => setImmediate(resolve));
    assert.equal((await session.steer(turn.turnId, [{ inputId: "steer", text: "unread-steer", attachments: [] }])).status, "accepted");
    await new Promise<void>((resolve) => setImmediate(resolve));
    const call = fake.calls.filter((entry) => entry.method === "prompt").at(-1)?.args as { messageID: string };
    fake.setNativeStatus(session.engineRef, "idle"); const status = fake.holdStatus(true);
    try {
      const idle = fake.sendEvent("session.idle", { sessionID: session.engineRef }); await status.reached;
      const message = fake.sendEvent("message.updated", { sessionID: session.engineRef, info: { id: call.messageID, sessionID: session.engineRef, role: "user", time: {} } });
      fake.setNativeStatus(session.engineRef, "busy"); const busy = fake.sendEvent("session.status", { sessionID: session.engineRef, status: { type: "busy" } });
      await new Promise<void>((resolve) => setImmediate(resolve)); status.release(); await Promise.all([idle, message, busy]);
      await new Promise<void>((resolve) => setImmediate(resolve)); assert.equal(events.filter((event) => event.type === "turn_finished").length, 0);
      fake.setNativeStatus(session.engineRef, "idle"); await fake.sendEvent("session.idle", { sessionID: session.engineRef }); await finished.promise;
      const terminal = events.find((event) => event.type === "turn_finished"); assert.equal(terminal?.type === "turn_finished" && terminal.outcome.type, "done");
    } finally { status.release(); }
  } finally { await session.shutdown(); }
});

test("accepted steers settle before the turn finishes, including unread cancellation", async () => {
  for (const read of [true, false]) {
    fake.reset(); const events: EngineEvent[] = []; const finished = Promise.withResolvers<void>();
    const host = { emit(event: EngineEvent) { events.push(event); if (event.type === "turn_finished") finished.resolve(); }, log() {}, fail(reason: string) { throw new Error(reason); }, now: () => "2026-01-01T00:00:00Z" };
    const session = await opencodeEngine.start(params, host);
    try {
      const turn = await session.startTurn([{ inputId: "i", text: "hold", attachments: [] }], settings);
      assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("turn not admitted");
      await fake.sendEvent("session.status", { sessionID: session.engineRef, status: { type: "busy" } });
      await new Promise<void>((resolve) => setImmediate(resolve));
      const result = await session.steer(turn.turnId, [{ inputId: "steer-a", text: "unread-steer", attachments: [] }, { inputId: "steer-b", text: "", attachments: [] }]);
      assert.equal(result.status, "accepted");
      if (read) {
        const call = fake.calls.filter((entry) => entry.method === "prompt").at(-1)?.args as { messageID: string };
        await fake.sendEvent("message.updated", { sessionID: session.engineRef, info: { id: call.messageID, sessionID: session.engineRef, role: "user", time: { created: 1 }, agent: "build", model: { providerID: "test", modelID: "model" } } });
      }
      await session.interrupt(turn.turnId); await finished.promise;
      const settled = events.findIndex((event) => event.type === "steer_updated");
      const ended = events.findIndex((event) => event.type === "turn_finished");
      assert.ok(settled >= 0 && settled < ended);
      const event = events[settled]; assert.equal(event?.type, "steer_updated");
      if (event?.type === "steer_updated") { assert.deepEqual(event.inputIds, ["steer-a", "steer-b"]); assert.equal(event.status.type, read ? "completed" : "cancelled"); }
      assert.equal(events.filter((event) => event.type === "steer_updated").length, 1);
    } finally { await session.shutdown(); }
  }
});

test("an unread accepted steer is cancelled when the native turn idles normally", async () => {
  fake.reset(); const events: EngineEvent[] = [];
  const host = { emit(event: EngineEvent) { events.push(event); }, log() {}, fail(reason: string) { throw new Error(reason); }, now: () => "2026-01-01T00:00:00Z" };
  const session = await opencodeEngine.start(params, host);
  try {
    const turn = await session.startTurn([{ inputId: "i", text: "hold", attachments: [] }], settings);
    assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("turn not admitted");
    await fake.sendEvent("session.status", { sessionID: session.engineRef, status: { type: "busy" } });
    await new Promise<void>((resolve) => setImmediate(resolve));
    assert.equal((await session.steer(turn.turnId, [{ inputId: "unread", text: "unread-steer", attachments: [] }])).status, "accepted");
    fake.setNativeStatus(session.engineRef, "idle");
    await fake.sendEvent("session.idle", { sessionID: session.engineRef });
    await new Promise<void>((resolve) => setImmediate(resolve));
    const settled = events.findIndex((event) => event.type === "steer_updated" && event.status.type === "cancelled");
    const ended = events.findIndex((event) => event.type === "turn_finished" && event.outcome.type === "done");
    assert.ok(settled >= 0 && settled < ended);
  } finally { await session.shutdown(); }
});

test("idle observed before a steer reply is reconciled after acceptance", async () => {
  fake.reset(); const events: EngineEvent[] = [];
  const host = { emit(event: EngineEvent) { events.push(event); }, log() {}, fail(reason: string) { throw new Error(reason); }, now: () => "2026-01-01T00:00:00Z" };
  const session = await opencodeEngine.start(params, host);
  try {
    const turn = await session.startTurn([{ inputId: "i", text: "hold", attachments: [] }], settings);
    assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("turn not admitted");
    await fake.sendEvent("session.status", { sessionID: session.engineRef, status: { type: "busy" } }); await new Promise<void>((resolve) => setImmediate(resolve));
    const gate = fake.holdPrompt(); const steering = session.steer(turn.turnId, [{ inputId: "steer-early-idle", text: "unread-steer", attachments: [] }]); await gate.reached;
    fake.setNativeStatus(session.engineRef, "idle"); await fake.sendEvent("session.idle", { sessionID: session.engineRef });
    gate.release(); assert.equal((await steering).status, "accepted"); await new Promise<void>((resolve) => setImmediate(resolve));
    const settled = events.findIndex((event) => event.type === "steer_updated" && event.status.type === "cancelled");
    const ended = events.findIndex((event) => event.type === "turn_finished" && event.outcome.type === "done");
    assert.ok(settled >= 0 && settled < ended);
  } finally { await session.shutdown(); }
});

test("a steer observed before its reply remains unknown after an early turn failure", async () => {
  fake.reset(); const events: EngineEvent[] = []; const finished = Promise.withResolvers<void>();
  const host = { emit(event: EngineEvent) { events.push(event); if (event.type === "turn_finished") finished.resolve(); }, log() {}, fail(reason: string) { throw new Error(reason); }, now: () => "2026-01-01T00:00:00Z" };
  const session = await opencodeEngine.start(params, host);
  try {
    const turn = await session.startTurn([{ inputId: "i", text: "hold", attachments: [] }], settings);
    assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("turn not admitted");
    await fake.sendEvent("session.status", { sessionID: session.engineRef, status: { type: "busy" } });
    await new Promise<void>((resolve) => setImmediate(resolve));
    const gate = fake.holdPrompt(true); const steering = session.steer(turn.turnId, [{ inputId: "steer-early", text: "unread-steer", attachments: [] }]);
    await gate.reached;
    const call = fake.calls.filter((entry) => entry.method === "prompt").at(-1)?.args as { messageID: string };
    await fake.sendEvent("message.updated", { sessionID: session.engineRef, info: { id: call.messageID, sessionID: session.engineRef, role: "user", time: { created: 1 }, agent: "build", model: { providerID: "test", modelID: "model" } } });
    await fake.sendEvent("session.error", { sessionID: session.engineRef, error: { name: "UnknownError", data: { message: "synthetic" } } });
    await finished.promise;
    assert.equal(events.filter((event) => event.type === "turn_finished" && event.outcome.type === "failed").length, 1);
    assert.equal(events.filter((event) => event.type === "steer_updated").length, 0);
    const count = events.length; gate.release(); assert.equal((await steering).status, "unknown"); await new Promise<void>((resolve) => setImmediate(resolve));
    assert.equal(events.length, count);
  } finally { await session.shutdown(); }
});

test("turn usage uses the last owned step and ignores malformed or unrelated usage", async () => {
  fake.reset(); const events: EngineEvent[] = []; const finished = Promise.withResolvers<void>();
  const host = { emit(event: EngineEvent) { events.push(event); if (event.type === "turn_finished") finished.resolve(); }, log() {}, fail(reason: string) { throw new Error(reason); }, now: () => "2026-01-01T00:00:00Z" };
  const session = await opencodeEngine.start(params, host);
  try {
    const turn = await session.startTurn([{ inputId: "i", text: "hold", attachments: [] }], settings);
    assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("turn not admitted");
    await new Promise<void>((resolve) => setImmediate(resolve));
    const prompt = fake.calls.filter((entry) => entry.method === "prompt").at(-1)?.args as { messageID: string };
    const step = (id: string, messageID: string, input: number) => ({ id, sessionID: session.engineRef, messageID, type: "step-finish", reason: "stop", cost: 0, tokens: { input, output: 8, reasoning: 2, cache: { read: 3, write: 4 } } });
    await fake.sendEvent("message.part.updated", { sessionID: session.engineRef, part: step("owned-step", "assistant-owned", 7) });
    await fake.sendEvent("message.updated", { sessionID: session.engineRef, info: { id: "assistant-owned", sessionID: session.engineRef, role: "assistant", parentID: prompt.messageID, time: {} } });
    await fake.sendEvent("message.updated", { sessionID: session.engineRef, info: { id: "assistant-other", sessionID: session.engineRef, role: "assistant", parentID: "foreign", time: {} } });
    await fake.sendEvent("message.part.updated", { sessionID: session.engineRef, part: step("other-step", "assistant-other", 100) });
    await fake.sendEvent("message.part.updated", { sessionID: session.engineRef, part: step("bad-step", "assistant-owned", -1) });
    await fake.sendEvent("session.idle", { sessionID: session.engineRef }); await finished.promise;
    const usage = events.filter((event) => event.type === "token_usage");
    assert.deepEqual(usage, [{ type: "token_usage", turnId: turn.turnId, usage: { usedTokens: 22, inputTokens: 14, cachedInputTokens: 3, outputTokens: 8, reasoningOutputTokens: 2 } }]);
    assert.ok(events.indexOf(usage[0]!) < events.findIndex((event) => event.type === "turn_finished"));
  } finally { await session.shutdown(); }
});

test("compaction emits one completed OpenCode item before the turn ends", async () => {
  fake.reset(); const events: EngineEvent[] = []; const finished = Promise.withResolvers<void>();
  const host = { emit(event: EngineEvent) { events.push(event); if (event.type === "turn_finished") finished.resolve(); }, log() {}, fail(reason: string) { throw new Error(reason); }, now: () => "2026-01-01T00:00:00Z" };
  const session = await opencodeEngine.start(params, host);
  try {
    const turn = await session.startTurn([{ inputId: "i", text: "hold", attachments: [] }], settings);
    assert.equal(turn.status, "accepted"); await new Promise<void>((resolve) => setImmediate(resolve));
    await fake.sendEvent("session.compacted", { sessionID: session.engineRef });
    await fake.sendEvent("session.compacted", { sessionID: session.engineRef });
    await fake.sendEvent("session.idle", { sessionID: session.engineRef }); await finished.promise;
    const items = events.filter((event) => event.type === "item_completed" && event.item.type === "compaction");
    assert.equal(items.length, 1); const compacted = items[0]; assert.equal(compacted?.type, "item_completed");
    if (compacted?.type === "item_completed" && compacted.item.type === "compaction") {
      assert.equal(compacted.item.status, "completed"); assert.equal(compacted.item.driver, "opencode");
      assert.equal(compacted.item.summary, "Context compacted");
      assert.equal(compacted.item.beforeTokenCount, undefined); assert.equal(compacted.item.afterTokenCount, undefined);
      assert.ok(events.indexOf(compacted) < events.findIndex((event) => event.type === "turn_finished"));
    }
  } finally { await session.shutdown(); }
});

test("usage respects native step order, unresolved ownership, and compaction", async () => {
  for (const scenario of ["delayed-owner", "unresolved-owner", "compaction"] as const) {
    fake.reset(); const events: EngineEvent[] = []; const finished = Promise.withResolvers<void>();
    const host = { emit(event: EngineEvent) { events.push(event); if (event.type === "turn_finished") finished.resolve(); }, log() {}, fail(reason: string) { throw new Error(reason); }, now: () => "2026-01-01T00:00:00Z" };
    const session = await opencodeEngine.start(params, host);
    try {
      const turn = await session.startTurn([{ inputId: "i", text: "hold", attachments: [] }], settings);
      assert.equal(turn.status, "accepted"); await new Promise<void>((resolve) => setImmediate(resolve));
      const prompt = fake.calls.filter((entry) => entry.method === "prompt").at(-1)?.args as { messageID: string };
      const info = (id: string) => ({ id, sessionID: session.engineRef, role: "assistant", parentID: prompt.messageID, time: {} });
      const step = (id: string, messageID: string, input: number) => ({ id, sessionID: session.engineRef, messageID, type: "step-finish", reason: "stop", cost: 0, tokens: { input, output: 0, reasoning: 0, cache: { read: 0, write: 0 } } });
      if (scenario !== "delayed-owner") await fake.sendEvent("message.updated", { sessionID: session.engineRef, info: info("old") });
      await fake.sendEvent("message.part.updated", { sessionID: session.engineRef, part: step("step-old", "old", 10) });
      if (scenario !== "compaction") {
        if (scenario === "delayed-owner") await fake.sendEvent("message.updated", { sessionID: session.engineRef, info: info("new") });
        await fake.sendEvent("message.part.updated", { sessionID: session.engineRef, part: step("step-new", "new", 20) });
        if (scenario === "delayed-owner") await fake.sendEvent("message.updated", { sessionID: session.engineRef, info: info("old") });
      } else await fake.sendEvent("session.compacted", { sessionID: session.engineRef });
      await fake.sendEvent("session.idle", { sessionID: session.engineRef }); await finished.promise;
      const usage = events.find((event) => event.type === "token_usage");
      if (scenario === "delayed-owner") assert.equal(usage?.type === "token_usage" && usage.usage.usedTokens, 20);
      else assert.equal(usage, undefined, scenario);
    } finally { await session.shutdown(); }
  }
});

test("later compaction invalidates intervening and replayed usage", async () => {
  for (const replay of [false, true]) {
    fake.reset(); const events: EngineEvent[] = []; const finished = Promise.withResolvers<void>();
    const host = { emit(event: EngineEvent) { events.push(event); if (event.type === "turn_finished") finished.resolve(); }, log() {}, fail(reason: string) { throw new Error(reason); }, now: () => "2026-01-01T00:00:00Z" };
    const session = await opencodeEngine.start(params, host);
    try {
      const turn = await session.startTurn([{ inputId: "i", text: "hold", attachments: [] }], settings);
      assert.equal(turn.status, "accepted"); await new Promise<void>((resolve) => setImmediate(resolve));
      const prompt = fake.calls.filter((entry) => entry.method === "prompt").at(-1)?.args as { messageID: string };
      const info = { id: "assistant", sessionID: session.engineRef, role: "assistant", parentID: prompt.messageID, time: {} };
      const step = { id: "step", sessionID: session.engineRef, messageID: "assistant", type: "step-finish", reason: "stop", cost: 0, tokens: { input: 20, output: 0, reasoning: 0, cache: { read: 0, write: 0 } } };
      await fake.sendEvent("session.compacted", { sessionID: session.engineRef });
      if (!replay) await fake.sendEvent("message.updated", { sessionID: session.engineRef, info });
      await fake.sendEvent("message.part.updated", { sessionID: session.engineRef, part: step });
      await fake.sendEvent("session.compacted", { sessionID: session.engineRef });
      if (replay) {
        await fake.sendEvent("message.part.updated", { sessionID: session.engineRef, part: step });
        await fake.sendEvent("message.updated", { sessionID: session.engineRef, info });
      }
      await fake.sendEvent("session.idle", { sessionID: session.engineRef }); await finished.promise;
      assert.equal(events.some((event) => event.type === "token_usage"), false, `replay=${replay}`);
      assert.equal(events.filter((event) => event.type === "item_completed" && event.item.type === "compaction").length, 1);
    } finally { await session.shutdown(); }
  }
});

test("context usage includes the model input limit from the catalog", async () => {
  fake.reset(); fake.setModelLimits({ input: 1000, context: 2000 });
  const events: EngineEvent[] = []; const finished = Promise.withResolvers<void>();
  const host = { emit(event: EngineEvent) { events.push(event); if (event.type === "turn_finished") finished.resolve(); }, log() {}, fail(reason: string) { throw new Error(reason); }, now: () => "2026-01-01T00:00:00Z" };
  const session = await opencodeEngine.start(params, host);
  try {
    const turn = await session.startTurn([{ inputId: "i", text: "hello", attachments: [] }], settings);
    assert.equal(turn.status, "accepted"); await finished.promise;
    const usage = events.find((event) => event.type === "token_usage");
    assert.equal(usage?.type === "token_usage" && usage.usage.maxTokens, 1000);
  } finally { await session.shutdown(); }
});

test("a steer is declined after native completion while usage catalog is pending", async () => {
  fake.reset(); const gate = fake.holdProvider(); const events: EngineEvent[] = [];
  const host = { emit(event: EngineEvent) { events.push(event); }, log() {}, fail(reason: string) { throw new Error(reason); }, now: () => "2026-01-01T00:00:00Z" };
  const session = await opencodeEngine.start(params, host);
  try {
    const turn = await session.startTurn([{ inputId: "i", text: "hello", attachments: [] }], settings);
    assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("turn not admitted");
    await gate.reached;
    assert.equal((await session.steer(turn.turnId, [{ inputId: "late", text: "unread-steer", attachments: [] }])).status, "declined");
    assert.equal(fake.calls.filter((call) => call.method === "prompt").length, 1);
  } finally { gate.release(); await session.shutdown(); }
});

test("native activity during a usage lookup invalidates the previous idle", async () => {
  fake.reset(); const gate = fake.holdProvider(); const events: EngineEvent[] = []; const finished = Promise.withResolvers<void>();
  const host = { emit(event: EngineEvent) { events.push(event); if (event.type === "turn_finished") finished.resolve(); }, log() {}, fail(reason: string) { throw new Error(reason); }, now: () => "2026-01-01T00:00:00Z" };
  const session = await opencodeEngine.start(params, host);
  try {
    const turn = await session.startTurn([{ inputId: "i", text: "hello", attachments: [] }], settings);
    assert.equal(turn.status, "accepted"); await gate.reached;
    await fake.sendEvent("session.status", { sessionID: session.engineRef, status: { type: "busy" } });
    gate.release(); await new Promise<void>((resolve) => setImmediate(resolve));
    assert.equal(events.filter((event) => event.type === "turn_finished").length, 0);
    await fake.sendEvent("session.idle", { sessionID: session.engineRef }); await finished.promise;
    const terminal = events.find((event) => event.type === "turn_finished");
    assert.equal(terminal?.type === "turn_finished" && terminal.outcome.type, "done");
  } finally { gate.release(); await session.shutdown(); }
});

test("an old catalog lookup cannot settle a later idle generation", async () => {
  fake.reset(); const first = fake.holdProvider(); const events: EngineEvent[] = []; const finished = Promise.withResolvers<void>();
  const host = { emit(event: EngineEvent) { events.push(event); if (event.type === "turn_finished") finished.resolve(); }, log() {}, fail(reason: string) { throw new Error(reason); }, now: () => "2026-01-01T00:00:00Z" };
  const session = await opencodeEngine.start(params, host);
  try {
    const turn = await session.startTurn([{ inputId: "i", text: "hello", attachments: [] }], settings);
    assert.equal(turn.status, "accepted"); await first.reached;
    await fake.sendEvent("session.status", { sessionID: session.engineRef, status: { type: "busy" } });
    const second = fake.holdProvider();
    try {
      await fake.sendEvent("session.idle", { sessionID: session.engineRef }); await second.reached;
      first.release(); await new Promise<void>((resolve) => setImmediate(resolve));
      assert.equal(events.filter((event) => event.type === "turn_finished").length, 0);
      second.release(); await finished.promise;
      assert.equal(events.filter((event) => event.type === "turn_finished").length, 1);
    } finally { second.release(); }
  } finally { first.release(); await session.shutdown(); }
});

test("interrupt during a usage catalog lookup never finishes as done", async () => {
  fake.reset(); const gate = fake.holdProvider(); const events: EngineEvent[] = []; const finished = Promise.withResolvers<void>();
  const host = { emit(event: EngineEvent) { events.push(event); if (event.type === "turn_finished") finished.resolve(); }, log() {}, fail(reason: string) { throw new Error(reason); }, now: () => "2026-01-01T00:00:00Z" };
  const session = await opencodeEngine.start(params, host); const abort = fake.holdAbort(session.engineRef);
  try {
    const turn = await session.startTurn([{ inputId: "i", text: "hello", attachments: [] }], settings);
    assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("turn not admitted");
    await gate.reached;
    const stopping = session.interrupt(turn.turnId); await abort.reached; abort.release(); await stopping;
    gate.release(); await finished.promise;
    const terminal = events.find((event) => event.type === "turn_finished");
    assert.equal(terminal?.type === "turn_finished" && terminal.outcome.type, "interrupted");
  } finally { abort.release(); gate.release(); await session.shutdown(); }
});

test("a provider failure is not delayed by a stalled usage catalog", async () => {
  fake.reset(); const gate = fake.holdProvider(); const events: EngineEvent[] = []; const finished = Promise.withResolvers<void>();
  const host = { emit(event: EngineEvent) { events.push(event); if (event.type === "turn_finished") finished.resolve(); }, log() {}, fail(reason: string) { throw new Error(reason); }, now: () => "2026-01-01T00:00:00Z" };
  const session = await opencodeEngine.start(params, host);
  try {
    const turn = await session.startTurn([{ inputId: "i", text: "hello", attachments: [] }], settings); assert.equal(turn.status, "accepted");
    await gate.reached;
    await fake.sendEvent("session.error", { sessionID: session.engineRef, error: { name: "UnknownError", data: { message: "synthetic" } } });
    await finished.promise;
    const terminal = events.find((event) => event.type === "turn_finished"); assert.equal(terminal?.type === "turn_finished" && terminal.outcome.type, "failed");
    const count = events.length; gate.release(); await new Promise<void>((resolve) => setImmediate(resolve)); assert.equal(events.length, count);
  } finally { gate.release(); await session.shutdown(); }
});

test("a late steer success during descendant cleanup remains unknown after failure", async () => {
  fake.reset(); const events: EngineEvent[] = [];
  const host = { emit(event: EngineEvent) { events.push(event); }, log() {}, fail(reason: string) { throw new Error(reason); }, now: () => "2026-01-01T00:00:00Z" };
  const session = await opencodeEngine.start(params, host); fake.setChildren(session.engineRef, ["child-1"]);
  const child = fake.holdAbort("child-1");
  try {
    const turn = await session.startTurn([{ inputId: "i", text: "hold", attachments: [] }], settings);
    assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("turn not admitted");
    await fake.sendEvent("session.status", { sessionID: session.engineRef, status: { type: "busy" } });
    await new Promise<void>((resolve) => setImmediate(resolve));
    const gate = fake.holdPrompt(true);
    try {
      const steering = session.steer(turn.turnId, [{ inputId: "late-steer", text: "unread-steer", attachments: [] }]); await gate.reached;
      const stopping = session.interrupt(turn.turnId); await child.reached;
      await fake.sendEvent("session.error", { sessionID: session.engineRef, error: { name: "UnknownError", data: { message: "synthetic" } } });
      await new Promise<void>((resolve) => setImmediate(resolve));
      gate.release(); assert.equal((await steering).status, "unknown");
      assert.equal(events.filter((event) => event.type === "turn_finished").length, 0);
      child.release(); await stopping;
      await fake.sendEvent("session.status", { sessionID: session.engineRef, status: { type: "idle" } });
      await new Promise<void>((resolve) => setImmediate(resolve));
      assert.equal(events.filter((event) => event.type === "steer_updated").length, 0);
      assert.equal(events.filter((event) => event.type === "turn_finished" && event.outcome.type === "failed").length, 1);
      const count = events.length; await new Promise<void>((resolve) => setImmediate(resolve)); assert.equal(events.length, count);
    } finally { gate.release(); }
  } finally { child.release(); await session.shutdown(); }
});

test("a terminal provider failure invalidates a stalled steer submission", async () => {
  fake.reset(); const events: EngineEvent[] = [];
  const host = { emit(event: EngineEvent) { events.push(event); }, log() {}, fail(reason: string) { throw new Error(reason); }, now: () => "2026-01-01T00:00:00Z" };
  const session = await opencodeEngine.start(params, host);
  const gate = fake.holdPrompt();
  try {
    // Release the first submission, then install a separate barrier for steering.
    const start = session.startTurn([{ inputId: "i", text: "hold", attachments: [] }], settings); await gate.reached; gate.release();
    const turn = await start; assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("turn not admitted");
    await fake.sendEvent("session.status", { sessionID: session.engineRef, status: { type: "busy" } }); await new Promise<void>((resolve) => setImmediate(resolve));
    const steerGate = fake.holdPrompt();
    try {
      const steering = session.steer(turn.turnId, [{ inputId: "stalled", text: "unread-steer", attachments: [] }]); await steerGate.reached;
      await fake.sendEvent("session.error", { sessionID: session.engineRef, error: { name: "UnknownError", data: { message: "synthetic" } } });
      await new Promise<void>((resolve) => setImmediate(resolve));
      assert.ok(events.some((event) => event.type === "turn_finished" && event.outcome.type === "failed"));
      assert.equal((await steering).status, "unknown");
    } finally { steerGate.release(); }
  } finally { gate.release(); await session.shutdown(); }
});

test("a server crash cancels an unread accepted steer before turn failure", async () => {
  fake.reset(); const events: EngineEvent[] = []; const failures: string[] = [];
  const host = { emit(event: EngineEvent) { events.push(event); }, log() {}, fail(reason: string) { failures.push(reason); }, now: () => "2026-01-01T00:00:00Z" };
  const session = await opencodeEngine.start(params, host);
  try {
    const turn = await session.startTurn([{ inputId: "i", text: "hold", attachments: [] }], settings);
    assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("turn not admitted");
    await fake.sendEvent("session.status", { sessionID: session.engineRef, status: { type: "busy" } });
    await new Promise<void>((resolve) => setImmediate(resolve));
    assert.equal((await session.steer(turn.turnId, [{ inputId: "steer-crash", text: "unread-steer", attachments: [] }])).status, "accepted");
    fake.crashServer(0);
    const settled = events.findIndex((event) => event.type === "steer_updated"); const ended = events.findIndex((event) => event.type === "turn_finished");
    assert.ok(settled >= 0 && settled < ended);
    const event = events[settled]; assert.ok(event?.type === "steer_updated" && event.status.type === "cancelled");
    assert.deepEqual(failures, ["OpenCode server exited"]);
  } finally { await session.shutdown(); }
});
