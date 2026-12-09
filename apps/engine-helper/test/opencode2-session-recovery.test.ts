// OpenCode 2 session: child interruption, reconnect recovery of children and compaction, stale request guards,
// provider failure classification and external MCP server forwarding.
import assert from "node:assert/strict";
import { test } from "node:test";
import type { EngineEvent } from "../src/protocol.ts";
import { OpenCode2Session } from "../src/engines/opencode2/session.ts";
import { scriptedRuntime } from "./fakes/opencode2-session.ts";
import { settings, params, tick, hostFor, input } from "./fakes/opencode2-session-fixtures.ts";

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
