import { describe, expect, it } from "vitest";
import type { CacheSnapshot, StoragePort } from "@goat2/client";
import { HostClient } from "./client.ts";
import { Outbox, localStorageOutbox, memoryStorage, type OutboxEntry, type OutboxStorage } from "./outbox.ts";
import { buildPendingTimelineMessages } from "./pendingTimeline.ts";
import { readSendTrace, sendTraceDigest } from "./sendTrace.ts";
import { OfflineTransport } from "./transport.ts";
import type { ClientFrame, CommandBody, LogLine } from "./wire.ts";

let n = 0;
const ids = () => `id${++n}`;
const sentFrames = () => { const out: ClientFrame[] = []; return { out, send: (f: ClientFrame) => out.push(f) }; };
const toThread = () => "t1";

describe("outbox", () => {
  it("retains the remote machine and request key on retry after reload", () => {
    const store = memoryStorage();
    const machine = { nodeId: "remote-id", name: "remote" };
    const box = new Outbox(store, ids);
    const entry = box.add({ threadId: "t1", machine }, "hello", "steer");
    const sent = sentFrames();
    box.flush(toThread, sent.send);
    const reloaded = new Outbox(store, ids);
    reloaded.resend(entry.clientRequestId, true, toThread, sent.send);
    expect(sent.out).toHaveLength(2);
    for (const frame of sent.out) expect(frame).toMatchObject({ type: "send_input", threadId: "t1", machine, clientRequestId: entry.clientRequestId });
  });
  it("persists before sending and sends each entry once", () => {
    const store = memoryStorage();
    const box = new Outbox(store, ids);
    const e = box.add({ botId: "main" }, "hi", "followup");
    expect(store.saved[0]!.status).toBe("queued");
    const s = sentFrames();
    box.flush(toThread, (f) => { expect(store.saved[0]!.status).toBe("sending"); s.send(f); });
    box.flush(toThread, s.send);
    expect(s.out).toHaveLength(1);
    expect(s.out[0]).toMatchObject({ type: "send_input", clientRequestId: e.clientRequestId, threadId: "t1", text: "hi" });
  });
  it("turns sending into unconfirmed after a reload and never resends by itself", () => {
    const store = memoryStorage([{ clientRequestId: "c", target: { threadId: "t1" }, text: "x", mode: "followup", reqIds: ["r1"], status: "sending", error: null, createdAt: "" } satisfies OutboxEntry]);
    const box = new Outbox(store, ids);
    expect(box.list()[0]!.status).toBe("unconfirmed");
    const s = sentFrames();
    box.flush(toThread, s.send);
    expect(s.out).toHaveLength(0);
  });
  it("settles on command_result ok and is removed when input.accepted arrives (either order)", () => {
    const box = new Outbox(memoryStorage(), ids);
    const e = box.add({ threadId: "t1" }, "a", "followup");
    const s = sentFrames();
    box.flush(toThread, s.send);
    const reqId = (s.out[0] as { reqId: string }).reqId;
    box.onResult({ type: "command_result", reqId, ok: true });
    expect(box.list()[0]!.status).toBe("confirmed");
    box.onAccepted(new Set([e.clientRequestId]));
    expect(box.list()).toHaveLength(0);
    const e2 = box.add({ threadId: "t1" }, "b", "followup");
    box.flush(toThread, s.send);
    box.onAccepted(new Set([e2.clientRequestId]));
    box.onResult({ type: "command_result", reqId: (s.out[1] as { reqId: string }).reqId, ok: true });
    expect(box.list()).toHaveLength(0);
  });
  it("shows a failed reply and resends only on request with the same clientRequestId", () => {
    const box = new Outbox(memoryStorage(), ids);
    const e = box.add({ threadId: "t1" }, "a", "followup");
    const s = sentFrames();
    box.flush(toThread, s.send);
    box.onResult({ type: "command_result", reqId: (s.out[0] as { reqId: string }).reqId, ok: false, error: { code: "failed_precondition", reason: "steer_refused", message: "Refused", retryable: true } });
    expect(box.list()[0]).toMatchObject({ status: "failed", error: "Refused" });
    box.resend(e.clientRequestId, true, toThread, s.send);
    expect(s.out).toHaveLength(2);
    expect(s.out[1]).toMatchObject({ clientRequestId: e.clientRequestId });
    expect((s.out[1] as { reqId: string }).reqId).not.toBe((s.out[0] as { reqId: string }).reqId);
  });
  it("correlates a deduplicated reply that carries the old reqId after a resend", () => {
    const box = new Outbox(memoryStorage(), ids);
    const e = box.add({ threadId: "t1" }, "a", "followup");
    const s = sentFrames();
    box.flush(toThread, s.send);
    box.onDisconnect();
    expect(box.list()[0]!.status).toBe("unconfirmed");
    box.resend(e.clientRequestId, true, toThread, s.send);
    box.onResult({ type: "command_result", reqId: (s.out[0] as { reqId: string }).reqId, ok: true, value: { deduped: true } });
    expect(box.list()[0]!.status).toBe("confirmed");
  });
  it("Delete removes; reconnect does not resend unconfirmed, failed or confirmed", () => {
    const box = new Outbox(memoryStorage(), ids);
    const a = box.add({ threadId: "t1" }, "a", "followup");
    const s = sentFrames();
    box.flush(toThread, s.send);
    box.onDisconnect();
    box.flush(toThread, s.send);
    expect(s.out).toHaveLength(1);
    box.remove(a.clientRequestId);
    expect(box.list()).toHaveLength(0);
  });

  it("persists through a StoragePort and survives a store that is blocked, full or holds junk", () => {
    const data = new Map<string, string>();
    let full = false;
    const port: StoragePort = {
      getItem: (key) => data.get(key) ?? null,
      setItem: (key, value) => { if (full) throw new Error("QuotaExceededError"); data.set(key, value); },
      removeItem: (key) => { data.delete(key); },
    };
    const box = new Outbox(localStorageOutbox("k", () => port), ids);
    box.add({ threadId: "t1" }, "hello", "followup");
    expect(new Outbox(localStorageOutbox("k", () => port), ids).list().map((e) => e.text)).toEqual(["hello"]);
    full = true;
    box.add({ threadId: "t1" }, "kept in memory", "followup");
    expect(box.list()).toHaveLength(2);
    expect((JSON.parse(data.get("k") ?? "[]") as OutboxEntry[]).map((e) => e.text)).toEqual(["hello"]);
    data.set("k", "{nope");
    expect(new Outbox(localStorageOutbox("k", () => port), ids).list()).toEqual([]);
    expect(new Outbox(localStorageOutbox("k", () => { throw new Error("SecurityError"); }), ids).list()).toEqual([]);
  });

  it("preserves web trace -> storage -> listener -> send ordering and storage edge cases", () => {
    const order: string[] = [];
    let saved: OutboxEntry[] = [];
    const customStorage: OutboxStorage = {
      load: () => saved.map((e) => ({ ...e })),
      save: (entries) => {
        order.push(`save:${entries.map((e) => e.status).join(",")}`);
        saved = entries.map((e) => ({ ...e }));
      },
    };
    const box = new Outbox(customStorage, ids);
    order.length = 0;
    box.subscribe(() => order.push(`listen:${box.list().map((e) => e.status).join(",")}`));
    const entry = box.add({ threadId: "t1" }, "trace-check", "followup");
    const digest = sendTraceDigest(entry.clientRequestId);
    const stagesAfterAdd = readSendTrace()
      .filter((ev) => ev.requestDigest === digest)
      .map((ev) => ev.stage);
    expect(stagesAfterAdd).toEqual(["outbox_before_persist", "outbox_after_persist"]);
    expect(order).toEqual(["save:queued", "listen:queued"]);

    order.length = 0;
    const sent = sentFrames();
    box.flush(toThread, (frame) => {
      order.push(`send:${frame.type}`);
      sent.send(frame);
    });
    expect(order).toEqual(["save:sending", "listen:sending", "send:send_input"]);
    const stagesAfterFlush = readSendTrace()
      .filter((ev) => ev.requestDigest === digest)
      .map((ev) => ev.stage);
    expect(stagesAfterFlush).toEqual(["outbox_before_persist", "outbox_after_persist", "target_gate"]);

    // Valid non-array JSON and throwing custom storage preserve existing behavior
    const raw = new Map<string, string>([["k", "null"]]);
    const port: StoragePort = {
      getItem: (k) => raw.get(k) ?? null,
      setItem: (k, v) => { raw.set(k, v); },
      removeItem: (k) => { raw.delete(k); },
    };
    expect(() => new Outbox(localStorageOutbox("k", () => port), ids)).toThrow(TypeError);
    expect(
      () => new Outbox({ load: () => { throw new Error("boom"); }, save: () => {} }, ids),
    ).toThrow("boom");
  });

  it("preserves legacy Web CommandBody compatibility for non-clientRequestId frames", () => {
    // Compile-time guard: Web's wire.ts keeps legacy CommandBody variants usable by existing callers.
    const setPush: CommandBody<"set_push"> = { type: "set_push", coalesceMs: 300 };
    const subCleanup: CommandBody<"subscribe_storage_cleanup"> = {
      type: "subscribe_storage_cleanup",
      subId: "sub-1",
    };
    const liveInput: CommandBody<"live_view_input"> = {
      type: "live_view_input",
      threadId: "t1",
      surface: "browser",
      event: { type: "reload" },
    };
    expect([setPush.type, subCleanup.type, liveInput.type]).toEqual([
      "set_push",
      "subscribe_storage_cleanup",
      "live_view_input",
    ]);
  });

  it("tolerates malformed cached input.accepted lines with missing or null clientRequestId on HostClient init", () => {
    const outboxStore = memoryStorage([
      {
        clientRequestId: "c-valid",
        target: { threadId: "t1" },
        text: "confirmed in cache",
        mode: "followup",
        reqIds: ["r1"],
        status: "sending",
        error: null,
        createdAt: "2026-12-08T00:00:00.000Z",
      },
      {
        clientRequestId: "c-keep",
        target: { threadId: "t1" },
        text: "still pending",
        mode: "followup",
        reqIds: [],
        status: "queued",
        error: null,
        createdAt: "2026-12-08T00:00:01.000Z",
      },
    ]);
    const cachedSnapshot: CacheSnapshot = {
      cards: {},
      bots: {},
      lines: {
        t1: [
          { v: 1, seq: 1, at: "2026-12-08T00:00:00.000Z", type: "input.accepted", inputId: "i-missing" } as unknown as LogLine,
          { v: 1, seq: 2, at: "2026-12-08T00:00:00.000Z", type: "input.accepted", inputId: "i-null", clientRequestId: null } as unknown as LogLine,
          { v: 1, seq: 3, at: "2026-12-08T00:00:00.000Z", type: "input.accepted", inputId: "i-ok", from: { kind: "user" }, mode: "followup", text: "confirmed in cache", clientRequestId: "c-valid" } as unknown as LogLine,
        ],
      },
    };
    const client = new HostClient(new OfflineTransport(), {
      outbox: outboxStore,
      cache: { load: () => cachedSnapshot, save: () => {} },
      demo: null,
    });
    expect(client.getSnapshot().outbox.map((e) => e.clientRequestId)).toEqual(["c-keep"]);
    client.close();
  });

  it("marks payload_too_large as non-retryable across reloads and refuses resend (#5823)", () => {
    const store = memoryStorage();
    const box = new Outbox(store, ids);
    const e = box.add({ threadId: "t1" }, "x".repeat(70_000), "followup");
    const s = sentFrames();
    box.flush(toThread, s.send);
    box.onResult({
      type: "command_result",
      reqId: (s.out[0] as { reqId: string }).reqId,
      ok: false,
      error: {
        code: "invalid_request",
        reason: "payload_too_large",
        message: "message is larger than 64 KB",
        retryable: false,
      },
    });
    expect(box.list()[0]).toMatchObject({
      status: "failed",
      error: "message is larger than 64 KB",
      retryable: false,
    });
    box.resend(e.clientRequestId, true, toThread, s.send);
    expect(s.out).toHaveLength(1);
    const reloaded = new Outbox(store, ids);
    expect(reloaded.list()[0]?.retryable).toBe(false);
    reloaded.resend(e.clientRequestId, true, toThread, s.send);
    expect(s.out).toHaveLength(1);
    const pending = buildPendingTimelineMessages({
      starting: [],
      outbox: reloaded.list(),
      fenced: false,
      connection: "open",
      onRetry: () => {},
      onCopyToComposer: () => {},
      onDiscard: () => {},
    });
    expect(pending[0]?.outbox?.onRetry).toBeUndefined();
    expect(pending[0]?.outbox?.onCopyToComposer).toBeTypeOf("function");
    expect(pending[0]?.outbox?.onDiscard).toBeTypeOf("function");
  });
});
