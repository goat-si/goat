import { describe, expect, it, vi } from "vitest";
import type { StorageMeasurement } from "@goat2/contracts-rs";
import { HostClient } from "./client.ts";
import { memoryStorage } from "./outbox.ts";
import type { ConnectionState, Transport } from "./transport.ts";
import type { ClientFrame, HostFrame } from "./wire.ts";

class ScriptedTransport implements Transport {
  state: ConnectionState = "open";
  sent: ClientFrame[] = [];
  private frames = new Set<(frame: HostFrame) => void>();
  private states = new Set<(state: ConnectionState) => void>();
  send(frame: ClientFrame) { this.sent.push(frame); }
  onFrame(cb: (frame: HostFrame) => void) { this.frames.add(cb); return () => { this.frames.delete(cb); }; }
  onState(cb: (state: ConnectionState) => void) { this.states.add(cb); return () => { this.states.delete(cb); }; }
  emit(frame: HostFrame) { for (const cb of this.frames) cb(frame); }
  close() { this.state = "closed"; for (const cb of this.states) cb("closed"); }
}

describe("storage measurement client", () => {
  it("sends a read and returns the host's typed measurement", async () => {
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const pending = client.measureStorage("scan-key");
    const frame = transport.sent.find((f) => f.type === "measure_storage");
    expect(frame).toMatchObject({ type: "measure_storage", clientRequestId: "scan-key" });
    if (!frame || frame.type !== "measure_storage") throw new Error("missing measurement request");
    const measurement: StorageMeasurement = { status: "partial", categories: { logs: 120 }, threads: { t1: 40 }, totalBytes: 120, recoverableBytes: null };
    transport.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { storageMeasurement: measurement } });
    expect((await pending).value?.storageMeasurement).toEqual(measurement);
    client.close();
  });

  it("reports unknown, old, supported and disconnected capability states", () => {
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const values: (boolean | null)[] = [];
    const stop = client.watchStorageMeasureCapability((value) => values.push(value));
    const sub = transport.sent.find((f) => f.type === "subscribe_host_status");
    if (!sub || sub.type !== "subscribe_host_status") throw new Error("missing status subscription");
    expect(values.at(-1)).toBeNull();
    transport.emit({ type: "host_status", subId: sub.subId } as HostFrame);
    expect(values.at(-1)).toBe(false);
    transport.emit({ type: "host_status", subId: sub.subId, storageMeasure: true } as HostFrame);
    expect(values.at(-1)).toBe(true);
    transport.close();
    expect(values.at(-1)).toBeNull();
    stop(); client.close();
  });

  it("returns a retryable read timeout", async () => {
    vi.useFakeTimers();
    try {
      const transport = new ScriptedTransport();
      const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
      client.commandTimeoutMs = 10;
      const pending = client.measureStorage();
      await vi.advanceTimersByTimeAsync(10);
      expect(await pending).toMatchObject({ ok: false, error: { code: "timeout", retryable: true } });
      client.close();
    } finally { vi.useRealTimers(); }
  });

  it("passes a host refusal through to the caller", async () => {
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const pending = client.measureStorage();
    const frame = transport.sent.find((f) => f.type === "measure_storage");
    if (!frame || frame.type !== "measure_storage") throw new Error("missing measurement request");
    const error = { code: "unavailable" as const, reason: "not_available", message: "Measurement unavailable", retryable: false };
    transport.emit({ type: "command_result", reqId: frame.reqId, ok: false, error });
    expect(await pending).toMatchObject({ ok: false, error });
    client.close();
  });

  it("sends compact_storage, watches storageCompact, and waits a minute for the pass", async () => {
    vi.useFakeTimers();
    try {
      const transport = new ScriptedTransport();
      const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
      const values: (boolean | null)[] = [];
      const stop = client.watchStorageCompactCapability((value) => values.push(value));
      const sub = transport.sent.find((f) => f.type === "subscribe_host_status");
      if (!sub || sub.type !== "subscribe_host_status") throw new Error("missing status subscription");
      transport.emit({ type: "host_status", subId: sub.subId, storageMeasure: true } as HostFrame);
      expect(values.at(-1)).toBe(false);
      transport.emit({ type: "host_status", subId: sub.subId, storageCompact: true } as HostFrame);
      expect(values.at(-1)).toBe(true);
      const pending = client.compactStorage("compact-key");
      const frame = transport.sent.find((f) => f.type === "compact_storage");
      expect(frame).toMatchObject({ type: "compact_storage", clientRequestId: "compact-key" });
      if (!frame || frame.type !== "compact_storage") throw new Error("missing compaction request");
      expect(frame).not.toHaveProperty("dryRun");
      // Longer than the default 15 s command bound: the host works ten seconds and may finish a large thread.
      await vi.advanceTimersByTimeAsync(30_000);
      const compaction = { dryRun: false, candidates: 1, threadsCompacted: 1, threadsSkipped: 0, threadsFailed: 0, remaining: 0, logBytesBefore: 9, logBytesAfter: 3, blobsPacked: 2, blobBytesPacked: 8, looseFilesRemoved: 2, looseBytesRemoved: 8, packBytes: 5 };
      transport.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { storageCompaction: compaction } });
      expect((await pending).value?.storageCompaction).toEqual(compaction);
      const lost = client.compactStorage();
      await vi.advanceTimersByTimeAsync(60_000);
      expect(await lost).toMatchObject({ ok: false });
      stop(); client.close();
    } finally { vi.useRealTimers(); }
  });
});
