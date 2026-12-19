import { describe, it, expect, vi } from "@effect/vitest";
import { Effect, Fiber, Stream } from "effect";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { HOST_TYPES, makeGoat2Wire, scopeRemoteThreadCommand, Goat2WireError, Goat2ResultUnknownError, Goat2CommandError, Goat2ReadError, Goat2SubscriptionError, HOST_SILENCE_TIMEOUT_MS } from "./wire.ts";

const run = <A, E>(effect: Effect.Effect<A, E>) => Effect.runPromise(effect);
const scoped = <A, E>(f: (host: ReturnType<typeof makeHostDouble>, wire: Effect.Success<ReturnType<typeof makeGoat2Wire>>) => Effect.Effect<A, E>, host = makeHostDouble()) => Effect.scoped(Effect.gen(function*() { const wire = yield* makeGoat2Wire(host.socket); return yield* f(host, wire); }));
const body = { type: "rename_thread", threadId: "t", title: "A" } as const;

describe("phone wire", () => {
  it("reports both incompatible protocol directions", async () => {
    for (const [version, kind] of [[2, "server_too_new"], [0, "server_too_old"]] as const) {
      const hello = { type: "phone_hello", environmentId: "e", label: "l", phoneId: "abcdefghijklmnopqrstuvwxyz", hello: { protocolVersion: version, minProtocolVersion: version, capabilities: [], hostVersion: "v" } };
      const error = await run(scoped((_h, w) => Effect.flip(w.hello), makeHostDouble({ hello })));
      expect(error).toMatchObject({ kind });
    }
  });
  it("never processes a frame the losing socket delivers after its session closed (W4-2 resume race)", async () => {
    // A Pen socket keeps dispatching queued native frames until its native close event lands, so
    // a race loser can still emit after the supervisor released its lease and published the winner.
    const host = makeHostDouble();
    let loser: Effect.Success<ReturnType<typeof makeGoat2Wire>> | undefined;
    await run(Effect.scoped(Effect.gen(function*() {
      loser = yield* makeGoat2Wire(host.socket);
      yield* loser.hello;
    })));
    const frames = loser!.inboundFrames;
    const sent = host.sent.length;
    host.raw(JSON.stringify({ type: "ping", at: "late" }));
    host.raw(JSON.stringify({ type: "thread_event", subId: "s-late", threadId: "t", seq: 1 }));
    expect(loser!.inboundFrames).toBe(frames);
    expect(host.sent.length).toBe(sent);
  });
  it("closes an open but silent host", async () => {
    const host = makeHostDouble();
    const result = await run(Effect.scoped(Effect.gen(function*() {
      const wire = yield* makeGoat2Wire(host.socket, { silenceTimeoutMs: 30 } as never);
      yield* wire.hello;
      // discipline-allow: test-fixed-sleep lifted GOAT 1 test moved unchanged from packages/v1 (Stage 3 PR-4)
      return yield* Effect.race(Effect.flip(wire.closed), Effect.sleep("120 millis").pipe(Effect.as(null)));
    })));
    expect(result).toMatchObject({ code: 4000, reason: "host stopped responding" });
  });
  it("extends the silence deadline on every inbound frame", async () => {
    const host = makeHostDouble();
    const result = await run(Effect.scoped(Effect.gen(function*() {
      const wire = yield* makeGoat2Wire(host.socket, { silenceTimeoutMs: 100 });
      yield* wire.hello;
      for (let i = 0; i < 3; i++) {
        // discipline-allow: test-fixed-sleep lifted GOAT 1 test moved unchanged from packages/v1 (Stage 3 PR-4)
        yield* Effect.sleep("40 millis");
        host.push({ type: "ping", at: "now" });
        expect(wire.responsive).toBe(true);
      }
      return host.socket.readyState;
    })));
    expect(result).toBe(1);
    expect(host.sent.filter(frame => frame.type === "pong")).toHaveLength(3);
  });
  it("accepts hello and rejects a bad first frame or unsupported version", async () => {
    expect((await run(scoped((_h, w) => w.hello))).phoneId).toBe("abcdefghijklmnopqrstuvwxyz");
    for (const hello of [{ type: "ping", at: "now" }, { type: "phone_hello", environmentId: "e", label: "l", phoneId: "abcdefghijklmnopqrstuvwxyz", hello: { protocolVersion: 2, minProtocolVersion: 2, capabilities: [], hostVersion: "v" } }]) {
      const e = await run(scoped((_h, w) => Effect.flip(w.hello), makeHostDouble({ hello })));
      expect(e).toBeInstanceOf(Goat2WireError);
    }
  });
  it("rejects duplicate hello", async () => {
    const e = await run(scoped((h, w) => Effect.gen(function*() { const hello = yield* w.hello; h.push(hello); return yield* Effect.flip(w.closed); })));
    expect(e.reason).toContain("Duplicate");
  });
  it("correlates commands and replays deduplication using new reqIds", async () => {
    const result = await run(scoped((h, w) => Effect.gen(function*() {
      yield* w.command(body, { clientRequestId: "id" });
      yield* w.command(body, { clientRequestId: "id" });
      const conflict = yield* Effect.flip(w.command({ ...body, title: "B" }, { clientRequestId: "id" }));
      return { sent: h.sent, conflict };
    })));
    expect(result.conflict).toBeInstanceOf(Goat2CommandError);
    if (!(result.conflict instanceof Goat2CommandError)) throw result.conflict;
    expect(result.conflict.reason).toBe("idempotency_conflict");
    expect((result.sent[0] as any).reqId).not.toBe((result.sent[1] as any).reqId);
  });
  it("reports a command error and unknown outcome on close", async () => {
    const rejected = makeHostDouble({ command: () => ({ type: "command_result", ok: false, error: { code: "conflict", reason: "no", message: "No", retryable: false } }) });
    expect(await run(scoped((_h, w) => Effect.flip(w.command(body)), rejected))).toBeInstanceOf(Goat2CommandError);
    const host = makeHostDouble({ command: () => undefined });
    const result = await run(scoped((h, w) => Effect.gen(function*() { yield* w.hello; const fiber = yield* Effect.forkChild(Effect.flip(w.command(body))); yield* Effect.yieldNow; h.drop(); return yield* Fiber.join(fiber); }), host));
    expect(result).toBeInstanceOf(Goat2ResultUnknownError);
  });
  it("reads pages and reports request errors", async () => {
    const page = await run(scoped((_h, w) => w.read({ type: "read_page", threadId: "t", before: 3, limit: 2 })));
    expect(page.type).toBe("page");
    const host = makeHostDouble({ read: () => ({ type: "error", code: "no", message: "bad" }) });
    expect(await run(scoped((_h, w) => Effect.flip(w.read({ type: "read_page", threadId: "t", before: 3, limit: 2 })), host))).toBeInstanceOf(Goat2ReadError);
  });
  it("correlates commit reads and reports host errors", async () => {
    const list = { commits: [], truncated: false };
    const host = makeHostDouble({ read: (frame) => frame.type === "vcs_commits"
      ? { type: "vcs_commits", reqId: frame.reqId, threadId: frame.threadId, list }
      : undefined });
    const answer = await run(scoped((_h, w) => w.read({ type: "vcs_commits", threadId: "t", runId: "r" }), host));
    expect(answer).toMatchObject({ type: "vcs_commits", threadId: "t", list });
    expect(host.sent).toContainEqual(expect.objectContaining({ type: "vcs_commits", threadId: "t", runId: "r" }));
    const rejected = makeHostDouble({ read: () => ({ type: "error", code: "unknown_frame", message: "unsupported" }) });
    expect(await run(scoped((_h, w) => Effect.flip(w.read({ type: "vcs_commits", threadId: "t" })), rejected))).toMatchObject({ code: "unknown_frame" });
  });
  it("requires remote panel support and routes commit reads to the owning machine", () => {
    const body = { type: "vcs_commits", threadId: "goat2-remote:node:thread", runId: "run" } as const;
    expect(scopeRemoteThreadCommand(body)).toBeInstanceOf(Goat2CommandError);
    expect(scopeRemoteThreadCommand(body, { remotePanels: () => true })).toMatchObject({ threadId: "thread", runId: "run", machine: { nodeId: "node" } });
  });
  it("forwards a remote thread's op once the paired host's status opens its flag, reading every remote* flag", async () => {
    const fork = { type: "fork_thread", threadId: "goat2-remote:node:thread" } as const;
    const reorder = { type: "reorder_pinned_thread", threadId: "goat2-remote:node:thread", orderKey: "a" } as const;
    const result = await run(scoped((h, w) => Effect.gen(function*() {
      yield* w.hello;
      const before = [scopeRemoteThreadCommand(fork, w), scopeRemoteThreadCommand(reorder, w)];
      h.push({ type: "host_status", remoteSideChatFork: true, remoteMoreThreadCommands: true });
      yield* Effect.yieldNow;
      const after = [scopeRemoteThreadCommand(fork, w), scopeRemoteThreadCommand(reorder, w)];
      return { before, after, caps: w.remoteCapabilities() };
    })));
    for (const refused of result.before) expect(refused).toBeInstanceOf(Goat2CommandError);
    expect(result.after).toMatchObject([
      { type: "fork_thread", threadId: "thread", machine: { nodeId: "node" } },
      { type: "reorder_pinned_thread", threadId: "thread", orderKey: "a", machine: { nodeId: "node" } },
    ]);
    expect(result.caps).toMatchObject({ remoteSideChatFork: true, remoteMoreThreadCommands: true, remoteThreadCommands: false });
  });
  it("answers mobileRoutineCrud after the first host status instead of a permanent null (W2-B09)", async () => {
    const result = await run(scoped((h, w) => Effect.gen(function*() {
      yield* w.hello;
      const early = yield* Effect.forkChild(w.awaitMobileRoutineCrud());
      yield* Effect.yieldNow;
      const before = w.mobileRoutineCrud();
      h.push({ type: "host_status", mobileRoutineCrud: true });
      const answered = yield* Fiber.join(early);
      h.push({ type: "host_status" });
      yield* Effect.yieldNow;
      const older = yield* w.awaitMobileRoutineCrud();
      return { before, answered, older };
    })));
    expect(result).toEqual({ before: null, answered: true, older: false });
    const closed = await run(scoped((h, w) => Effect.gen(function*() {
      yield* w.hello;
      const waiting = yield* Effect.forkChild(w.awaitMobileRoutineCrud());
      yield* Effect.yieldNow;
      h.drop(1006, "gone");
      return yield* Fiber.join(waiting);
    })));
    expect(closed).toBeNull();
  });
  it("demultiplexes subscriptions, unsubscribes, and isolates errors", async () => {
    const result = await run(scoped((h, w) => Effect.gen(function*() {
      yield* w.hello;
      const first = yield* Effect.forkChild(Stream.runCollect(w.subscribe({ type: "subscribe_cards", after: null }).pipe(Stream.take(1))));
      const second = yield* Effect.forkChild(Effect.flip(Stream.runCollect(w.subscribe({ type: "subscribe_thread", threadId: "t", after: null }))));
      yield* Effect.yieldNow;
      const a = h.sent.find(x => x.type === "subscribe_cards")!;
      const b = h.sent.find(x => x.type === "subscribe_thread")!;
      if (!("subId" in a) || !("subId" in b)) throw new Error("subscriptions missing");
      h.push({ type: "error", subId: b.subId, code: "bad", message: "bad" });
      h.push({ type: "cards_reset", subId: a.subId, reason: "test", epoch: "e" });
      const value = yield* Fiber.join(first); const error = yield* Fiber.join(second);
      return { value, error, sent: h.sent, a: a.subId, b: b.subId };
    })));
    expect(Array.from(result.value)).toHaveLength(1);
    expect(result.error).toBeInstanceOf(Goat2SubscriptionError);
    expect(result.sent.filter(x => x.type === "unsubscribe").map(x => x.subId)).toEqual(expect.arrayContaining([result.a, result.b]));
  });
  it("keeps a thread subscription alive across an owner-stream fence and replay", async () => {
    const frames = await run(scoped((h, w) => Effect.gen(function*() {
      yield* w.hello;
      const fiber = yield* Effect.forkChild(Stream.runCollect(w.subscribe({ type: "subscribe_thread", threadId: "t", after: null }).pipe(Stream.take(2))));
      yield* Effect.yieldNow;
      const sub = h.sent.find(x => x.type === "subscribe_thread");
      if (!sub || !("subId" in sub)) throw new Error("missing thread subscription");
      h.push({ type: "error", subId: sub.subId, code: "owner_stream_lagged", message: "owners need replay" });
      h.push({ type: "browser_tab_owners_caught_up", subId: sub.subId, threadId: "t", ownerEpoch: "epoch" });
      return Array.from(yield* Fiber.join(fiber));
    })));
    expect(frames.map(frame => frame.type)).toEqual(["error", "browser_tab_owners_caught_up"]);
  });
  it("delivers scripted subscription frames and fails active streams on close", async () => {
    const host = makeHostDouble({ subscriptions: { subscribe_cards: [{ type: "card_removed", threadId: "t", cardSeq: 1 }] } });
    const outcome = await run(scoped((h, w) => Effect.gen(function*() {
      yield* w.hello;
      const one = yield* Stream.runCollect(w.subscribe({ type: "subscribe_cards", after: null }).pipe(Stream.take(1)));
      const active = yield* Effect.forkChild(Effect.flip(Stream.runCollect(w.subscribe({ type: "subscribe_thread", threadId: "t", after: null }))));
      yield* Effect.yieldNow;
      h.drop(4001, "gone");
      return { one, error: yield* Fiber.join(active) };
    }), host));
    expect(Array.from(outcome.one)[0]?.type).toBe("card_removed");
    expect(outcome.error).toMatchObject({ code: 4001, reason: "gone" });
  });
  it("closes the socket at scope exit", async () => {
    const host = makeHostDouble();
    await run(scoped((_h, w) => w.hello, host));
    expect(host.socket.readyState).toBe(3);
  });
  it("answers ping, ignores unknown frames and counts inbound", async () => {
    const result = await run(scoped((h, w) => Effect.gen(function*() { yield* w.hello; h.push({ type: "future" }); h.push({ type: "ping", at: "now" }); return { count: w.inboundFrames, sent: h.sent }; })));
    expect(result.count).toBe(3); expect(result.sent).toContainEqual({ type: "pong", at: "now" });
  });
  it("recognizes appearance_updated in HOST_TYPES and does not drop it on the wire", async () => {
    expect(HOST_TYPES.has("appearance_updated")).toBe(true);
    const result = await run(scoped((h, w) => Effect.gen(function*() {
      yield* w.hello;
      const fiber = yield* Effect.forkChild(Stream.runCollect(w.subscribe({ type: "subscribe_settings" }).pipe(Stream.take(1))));
      yield* Effect.yieldNow;
      const sub = h.sent.find(x => x.type === "subscribe_settings");
      if (!sub || !("subId" in sub)) throw new Error("missing subscribe_settings");
      // Unknown frame types are still dropped even with a matching subId.
      h.push({ type: "future_unknown_frame", subId: sub.subId });
      h.push({
        type: "appearance_updated",
        subId: sub.subId,
        appearance: { themeMode: "dark", customThemes: [] },
      });
      return Array.from(yield* Fiber.join(fiber));
    })));
    expect(result).toHaveLength(1);
    expect(result[0]).toMatchObject({
      type: "appearance_updated",
      appearance: { themeMode: "dark", customThemes: [] },
    });
  });
  it("delivers project_clones frames to their subscription", async () => {
    const result = await run(scoped((h, w) => Effect.gen(function*() {
      yield* w.hello;
      const fiber = yield* Effect.forkChild(Stream.runCollect(w.subscribe({ type: "subscribe_project_clones" }).pipe(Stream.take(1))));
      yield* Effect.yieldNow;
      const sub = h.sent.find(x => x.type === "subscribe_project_clones");
      if (!sub || !("subId" in sub)) throw new Error("missing subscribe_project_clones");
      h.push({ type: "project_clones", subId: sub.subId, clones: [] });
      return Array.from(yield* Fiber.join(fiber));
    })));
    expect(result).toEqual([expect.objectContaining({ type: "project_clones", clones: [] })]);
  });
  it("delivers setup approval refusals through thread events", async () => {
    expect(HOST_TYPES.has("thread_event")).toBe(true);
    const item = { type: "workspace_preparation", error: "approval required", canRetry: true, log: null,
      reason: "setup_script", setupScriptApproval: { name: "Setup", command: "make setup", digest: "a".repeat(64) } };
    const result = await run(scoped((h, w) => Effect.gen(function*() {
      yield* w.hello;
      const fiber = yield* Effect.forkChild(Stream.runCollect(w.subscribe({ type: "subscribe_thread", threadId: "t", after: null }).pipe(Stream.take(1))));
      yield* Effect.yieldNow;
      const sub = h.sent.find(x => x.type === "subscribe_thread");
      if (!sub || !("subId" in sub)) throw new Error("missing subscribe_thread");
      h.push({ type: "thread_event", subId: sub.subId, line: { event: { type: "item.completed", item } } });
      return Array.from(yield* Fiber.join(fiber));
    })));
    expect(result[0]).toMatchObject({ type: "thread_event", line: { event: { item } } });
  });
  it("rejects oversized and malformed input and oversized output", async () => {
    for (const input of ["not json", "[]", "x".repeat(8 * 1024 * 1024 + 1)]) {
      const e = await run(scoped((h, w) => Effect.gen(function*() { yield* w.hello; h.raw(input); return yield* Effect.flip(w.closed); })));
      expect(e.reason).toMatch(/JSON|object|exceeds/);
    }
    const e = await run(scoped((_h, w) => Effect.flip(w.send({ type: "terminal_input", terminalId: "x", data: "x".repeat(8 * 1024 * 1024) }))));
    expect(e).toBeInstanceOf(Goat2WireError);
  });
  it("registers and dispatches unscoped computer_use_state pushes without dropping early or live frames", async () => {
    const result = await run(scoped((h, w) => Effect.gen(function*() {
      yield* w.hello;
      // Push initial state before any watcher or stream subscribes (as host does on connect).
      h.push({ type: "computer_use_state", emergencyStopped: false });
      expect(w.computerUseState).toEqual({ type: "computer_use_state", emergencyStopped: false });

      const callbackFrames: Array<{ emergencyStopped: boolean; reason?: string; stoppedAt?: number }> = [];
      const stop = w.onComputerUseState(frame => {
        callbackFrames.push({
          emergencyStopped: frame.emergencyStopped,
          ...(frame.reason !== undefined ? { reason: frame.reason } : {}),
          ...(frame.stoppedAt !== undefined ? { stoppedAt: frame.stoppedAt } : {}),
        });
      });

      const streamFiber = yield* Effect.forkChild(
        Stream.runCollect(w.computerUseStates.pipe(Stream.take(3))),
      );
      yield* Effect.yieldNow;

      // Live emergency stop and resume transitions (unscoped: no reqId, no subId).
      h.push({ type: "computer_use_state", emergencyStopped: true, reason: "phone_emergency_stop", stoppedAt: 1733132500000 });
      h.push({ type: "computer_use_state", emergencyStopped: false });

      const streamFrames = Array.from(yield* Fiber.join(streamFiber));
      stop();

      // After unsubscribe, callback receives no further frames, while latest snapshot still updates.
      h.push({ type: "computer_use_state", emergencyStopped: true, reason: "later" });
      return { callbackFrames, streamFrames, latest: w.computerUseState };
    })));

    expect(result.callbackFrames).toEqual([
      { emergencyStopped: false },
      { emergencyStopped: true, reason: "phone_emergency_stop", stoppedAt: 1733132500000 },
      { emergencyStopped: false },
    ]);
    expect(result.streamFrames).toEqual([
      { type: "computer_use_state", emergencyStopped: false },
      { type: "computer_use_state", emergencyStopped: true, reason: "phone_emergency_stop", stoppedAt: 1733132500000 },
      { type: "computer_use_state", emergencyStopped: false },
    ]);
    expect(result.latest).toEqual({ type: "computer_use_state", emergencyStopped: true, reason: "later" });
  });
  it("fails active computerUseStates stream when the wire closes", async () => {
    const error = await run(scoped((h, w) => Effect.gen(function*() {
      yield* w.hello;
      const fiber = yield* Effect.forkChild(Effect.flip(Stream.runCollect(w.computerUseStates)));
      yield* Effect.yieldNow;
      h.drop(4001, "gone");
      return yield* Fiber.join(fiber);
    })));
    expect(error).toMatchObject({ code: 4001, reason: "gone" });
  });
  it("streams unsolicited notification_dismissed frames, buffers bounded early frames, and fails on wire close", async () => {
    const received = await run(scoped((h, w) => Effect.gen(function* () {
      yield* w.hello;
      // Frame arriving right after presence before the dismissal stream attaches is retained up to cap.
      h.push({
        type: "notification_dismissed",
        sequence: 1,
        threadId: "thr-1",
        reason: "thread_read",
        threadOpenAsks: 0,
        badgeCount: 2,
      });
      const fiber = yield* Effect.forkChild(
        Stream.runCollect(w.notificationDismissals.pipe(Stream.take(2))),
      );
      yield* Effect.yieldNow;
      h.push({
        type: "notification_dismissed",
        sequence: 2,
        threadId: "thr-2",
        requestId: "req-9",
        reason: "request_resolved",
        threadOpenAsks: 0,
        badgeCount: 1,
      });
      return Array.from(yield* Fiber.join(fiber));
    })));
    expect(received).toEqual([
      {
        type: "notification_dismissed",
        sequence: 1,
        threadId: "thr-1",
        reason: "thread_read",
        threadOpenAsks: 0,
        badgeCount: 2,
      },
      {
        type: "notification_dismissed",
        sequence: 2,
        threadId: "thr-2",
        requestId: "req-9",
        reason: "request_resolved",
        threadOpenAsks: 0,
        badgeCount: 1,
      },
    ]);

    const closeErr = await run(scoped((h, w) => Effect.gen(function* () {
      yield* w.hello;
      // Overflow the 32-frame early buffer before any subscriber attaches.
      for (let seq = 1; seq <= 35; seq++) {
        h.push({
          type: "notification_dismissed",
          sequence: seq,
          threadId: `thr-${seq}`,
          reason: "thread_read",
          threadOpenAsks: 0,
        });
      }
      expect(w.consumeNotificationDismissalsOverflow()).toBe(true);
      expect(w.consumeNotificationDismissalsOverflow()).toBe(false);
      const fiber = yield* Effect.forkChild(Effect.flip(Stream.runCollect(w.notificationDismissals)));
      yield* Effect.yieldNow;
      h.drop(4001, "closed");
      return yield* Fiber.join(fiber);
    })));
    expect(closeErr).toMatchObject({ code: 4001, reason: "closed" });
  });
  it("streams the host's phone_alert frames, keeps the ones before the reader attaches, and names the capability", async () => {
    const alert = (eventId: string) => ({
      type: "phone_alert" as const,
      eventId,
      kind: "needs_you" as const,
      threadId: "thr-1",
      requestId: "req-1",
      viaPush: false,
    });
    const received = await run(scoped((h, w) => Effect.gen(function* () {
      yield* w.hello;
      // Sent right after presence, before the phone's alert reader attaches: kept for it.
      h.push(alert("evt-1"));
      const fiber = yield* Effect.forkChild(Stream.runCollect(w.phoneAlerts.pipe(Stream.take(2))));
      yield* Effect.yieldNow;
      h.push(alert("evt-2"));
      return Array.from(yield* Fiber.join(fiber));
    })));
    expect(received.map((frame) => frame.eventId)).toEqual(["evt-1", "evt-2"]);
    expect(received[0]).toEqual(alert("evt-1"));
  });
  it("uses 90s default silence timeout, tracks awaitingReply, and dispatches thread_event_batch", async () => {
    expect(HOST_SILENCE_TIMEOUT_MS).toBe(90_000);
    const host = makeHostDouble({
      command: () => undefined,
      read: () => undefined,
    });
    const outcome = await run(
      scoped(
        (h, w) =>
          Effect.gen(function* () {
            yield* w.hello;
            const idleBefore = w.awaitingReply;

            const cmdFiber = yield* Effect.forkChild(w.command(body));
            yield* Effect.yieldNow;
            const duringCmd = w.awaitingReply;
            const cmdFrame = h.sent.find((f) => f.type === "rename_thread");
            if (!cmdFrame || !("reqId" in cmdFrame)) throw new Error("missing command frame");
            h.push({ type: "command_result", reqId: cmdFrame.reqId, ok: true });
            yield* Fiber.join(cmdFiber);
            const afterCmd = w.awaitingReply;

            const subFiber = yield* Effect.forkChild(
              Stream.runCollect(
                w.subscribe({ type: "subscribe_thread", threadId: "t-b", after: null, acceptBatches: true }).pipe(
                  Stream.take(1),
                ),
              ),
            );
            yield* Effect.yieldNow;
            const duringPendingSub = w.awaitingReply;
            const subFrame = h.sent.find((f) => f.type === "subscribe_thread");
            if (!subFrame || !("subId" in subFrame)) throw new Error("missing subscribe_thread");
            h.push({ type: "thread_event_batch", subId: subFrame.subId, threadId: "t-b", lines: [] });
            const received = Array.from(yield* Fiber.join(subFiber));
            const afterSubReply = w.awaitingReply;

            return { idleBefore, duringCmd, afterCmd, duringPendingSub, afterSubReply, received };
          }),
        host,
      ),
    );
    expect(outcome.idleBefore).toBe(false);
    expect(outcome.duringCmd).toBe(true);
    expect(outcome.afterCmd).toBe(false);
    expect(outcome.duringPendingSub).toBe(true);
    expect(outcome.afterSubReply).toBe(false);
    expect(outcome.received[0]?.type).toBe("thread_event_batch");
  });
  it("coalesces watchdog timers across inbound bursts without calling setTimeout/clearTimeout per frame", async () => {
    const setTimeoutSpy = vi.spyOn(globalThis, "setTimeout");
    const clearTimeoutSpy = vi.spyOn(globalThis, "clearTimeout");
    try {
      const host = makeHostDouble();
      await run(Effect.scoped(Effect.gen(function* () {
        const wire = yield* makeGoat2Wire(host.socket, { silenceTimeoutMs: 5_000 });
        yield* wire.hello;
        const setBefore = setTimeoutSpy.mock.calls.length;
        const clearBefore = clearTimeoutSpy.mock.calls.length;
        for (let i = 0; i < 50; i++) {
          host.push({ type: "future" });
        }
        expect(wire.inboundFrames).toBe(51);
        expect(setTimeoutSpy.mock.calls.length - setBefore).toBe(0);
        expect(clearTimeoutSpy.mock.calls.length - clearBefore).toBe(0);
      })));
    } finally {
      setTimeoutSpy.mockRestore();
      clearTimeoutSpy.mockRestore();
    }
  });
  it("dispatches usage, memory_status, and storage_cleanup_report subscription frames", async () => {
    const emptyAggregate = {
      eventCount: 0,
      inputTokens: 0,
      cacheReadTokens: 0,
      cacheWriteTokens: 0,
      outputTokens: 0,
      reasoningTokens: 0,
      totalTokens: 0,
      cacheHitRate: 0,
      estimatedCostUsd: 0,
      effectiveCostUsd: 0,
      pricedEventCount: 0,
      unpricedEventCount: 0,
    };
    const emptyBucket = (window: "today" | "week7d" | "month30d" | "quarter90d" | "all") => ({
      window,
      totals: emptyAggregate,
      byProvider: [],
      byModel: [],
      byDay: [],
      bySession: [],
    });
    const host = makeHostDouble({
      subscriptions: {
        subscribe_usage: [
          {
            type: "usage",
            snapshot: {
              generatedAt: "2026-12-01T12:00:00.000Z",
              today: emptyBucket("today"),
              week7d: emptyBucket("week7d"),
              month30d: emptyBucket("month30d"),
              quarter90d: emptyBucket("quarter90d"),
              all: emptyBucket("all"),
            },
          },
        ],
        subscribe_memory: [
          {
            type: "memory_status",
            status: {
              enabled: true,
              syncEnabled: false,
              deviceId: "dev-1",
              fileCount: 2,
              conflictCount: 0,
              tombstoneCount: 0,
              indexState: "ready",
              budget: {
                filesBytes: 1024,
                filesTargetBytes: 10_000,
                filesHardBytes: 20_000,
                historyBytes: 0,
                indexBytes: 0,
                syncJournalBytes: 0,
                syncJournalTargetBytes: 10_000,
                syncJournalHardBytes: 20_000,
                inboxOps: 0,
                inboxBytes: 0,
                overTarget: false,
                overHardCap: false,
              },
              sync: {
                enabled: false,
                protocolVersion: 1,
                localSeq: 0,
                journalOps: 0,
                journalBytes: 0,
                inboxOps: 0,
                snapshotNeeded: false,
                peers: [],
              },
              updatedAt: "2026-12-01T12:00:00.000Z",
            },
          },
        ],
        subscribe_storage_cleanup: [{ type: "storage_cleanup_report" }],
      },
    });
    const frames = await run(scoped((_h, w) => Effect.gen(function*() {
      const usage = yield* Stream.runCollect(w.subscribe({ type: "subscribe_usage" }).pipe(Stream.take(1)));
      const memory = yield* Stream.runCollect(w.subscribe({ type: "subscribe_memory" }).pipe(Stream.take(1)));
      const cleanup = yield* Stream.runCollect(w.subscribe({ type: "subscribe_storage_cleanup" }).pipe(Stream.take(1)));
      return {
        usage: Array.from(usage)[0],
        memory: Array.from(memory)[0],
        cleanup: Array.from(cleanup)[0],
      };
    }), host));
    expect(frames.usage?.type).toBe("usage");
    expect(frames.memory?.type).toBe("memory_status");
    expect(frames.cleanup?.type).toBe("storage_cleanup_report");
  });
  it("queries usage ledger snapshots via queryUsage and surfaces errors as Goat2CommandError", async () => {
    const emptyAggregate = {
      eventCount: 0,
      inputTokens: 0,
      cacheReadTokens: 0,
      cacheWriteTokens: 0,
      outputTokens: 0,
      reasoningTokens: 0,
      totalTokens: 0,
      cacheHitRate: 0,
      estimatedCostUsd: 0,
      effectiveCostUsd: 0,
      pricedEventCount: 0,
      unpricedEventCount: 0,
    };
    const emptyBucket = (window: "today" | "week7d" | "month30d" | "all") => ({
      window,
      totals: emptyAggregate,
      byProvider: [],
      byModel: [],
      byDay: [],
      bySession: [],
    });
    const okHost = makeHostDouble({
      queryUsage: () => ({
        type: "command_result",
        ok: true,
        value: {
          usageLedger: {
            generatedAt: "2026-12-01T12:00:00.000Z",
            today: emptyBucket("today"),
            week7d: emptyBucket("week7d"),
            month30d: emptyBucket("month30d"),
            all: emptyBucket("all"),
          },
        },
      }),
    });
    const snapshot = await run(scoped((_h, w) => w.queryUsage({ refresh: true }), okHost));
    expect(snapshot?.generatedAt).toBe("2026-12-01T12:00:00.000Z");

    const failHost = makeHostDouble({
      queryUsage: () => ({
        type: "command_result",
        ok: false,
        error: { code: "permission_denied", reason: "not_authorized", message: "denied", retryable: false },
      }),
    });
    const err = await run(scoped((_h, w) => Effect.flip(w.queryUsage({ refresh: false })), failHost));
    expect(err).toBeInstanceOf(Goat2CommandError);
    expect((err as Goat2CommandError).code).toBe("permission_denied");
    expect((err as Goat2CommandError).reason).toBe("not_authorized");
  });
  it("refuses a malformed usage ledger and keeps a missing one as unsupported (null)", async () => {
    // A ledger missing its buckets and rows: the wire type cannot say it, so the fixture is cast.
    const malformedValue = { usageLedger: { generatedAt: "2026-12-01T12:00:00.000Z", today: { window: "today" } } } as unknown as Record<string, never>;
    const malformedHost = makeHostDouble({
      queryUsage: () => ({ type: "command_result", ok: true, value: malformedValue }),
    });
    const err = await run(scoped((_h, w) => Effect.flip(w.queryUsage()), malformedHost));
    expect(err).toBeInstanceOf(Goat2WireError);
    expect((err as Goat2WireError).message).toBe("The host sent a malformed usage ledger.");

    const emptyHost = makeHostDouble({ queryUsage: () => ({ type: "command_result", ok: true, value: {} }) });
    expect(await run(scoped((_h, w) => w.queryUsage(), emptyHost))).toBeNull();
  });
});
