// Settings > Storage for another machine (R2 remote parity S4): HostClient + RemoteStorageCleanupRegistry wire
// routing, the host_status.remoteStorage gate, request keys held across unknown outcomes, and the run followed to
// its end on that machine's feed.
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ClientFrame, HostFrame, MachineRef } from "@goat2/contracts-rs";
import { HostClient } from "./client.ts";
import type { StorageCleanupFeed } from "@goat2/client";
import { memoryStorage } from "./outbox.ts";
import { REMOTE_STORAGE_RETRY_MS, type RemoteStorageCleanupFeed } from "./remoteStorageCleanup.ts";
import type { ConnectionState, Transport } from "./transport.ts";

const MAC_B: MachineRef = { nodeId: "node-mac-b", name: "Mac B" };

class ManualTransport implements Transport {
  state: ConnectionState = "open";
  readonly sent: ClientFrame[] = [];
  private stateListeners = new Set<(state: ConnectionState) => void>();
  private frameListeners = new Set<(frame: HostFrame) => void>();
  send(frame: ClientFrame): void {
    this.sent.push(frame);
  }
  onFrame(cb: (frame: HostFrame) => void): () => void {
    this.frameListeners.add(cb);
    return () => this.frameListeners.delete(cb);
  }
  onState(cb: (state: ConnectionState) => void): () => void {
    this.stateListeners.add(cb);
    return () => this.stateListeners.delete(cb);
  }
  close(): void {
    this.state = "closed";
    for (const cb of [...this.stateListeners]) cb("closed");
  }
  emit(frame: HostFrame): void {
    for (const cb of [...this.frameListeners]) cb(frame);
  }
  last<T extends ClientFrame["type"]>(type: T): Extract<ClientFrame, { type: T }> | undefined {
    return this.sent.filter((f): f is Extract<ClientFrame, { type: T }> => f.type === type).at(-1);
  }
  all<T extends ClientFrame["type"]>(type: T): Extract<ClientFrame, { type: T }>[] {
    return this.sent.filter((f): f is Extract<ClientFrame, { type: T }> => f.type === type);
  }
}

function setup(remoteStorage: boolean) {
  const transport = new ManualTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });
  const statusSubId = transport.last("subscribe_host_status")?.subId ?? "";
  transport.emit({
    type: "host_status",
    subId: statusSubId,
    pressure: { level: "ok", since: "2026-12-04T00:00:00.000Z", reasons: [] },
    disk: { level: "ok", availableBytes: 1, totalBytes: 2 },
    admission: { running: 0, waiting: 0, maxRuns: null },
    remoteSettings: true,
    storageCleanupBackground: true,
    ...(remoteStorage ? { remoteStorage: true } : {}),
  } as unknown as HostFrame);
  return { transport, client };
}

const run = (runId: string, number: number, state: "running" | "finished", error?: string) => ({
  runId,
  number,
  state,
  trigger: "manual",
  startedAt: "2026-12-07T00:00:00.000Z",
  checked: 0,
  total: 0,
  counts: { removed: 0, kept: 0, failed: 0 },
  ...(error ? { error } : {}),
});
const report = (runId: string) => ({
  runId,
  trigger: "manual",
  startedAt: "2026-12-07T00:00:00.000Z",
  finishedAt: "2026-12-07T00:00:01.000Z",
  entries: [],
  counts: { removed: 2, kept: 0, failed: 0 },
  omittedCount: 0,
  bytesFreed: 42,
});

async function flush() {
  for (let i = 0; i < 5; i += 1) await Promise.resolve();
}

afterEach(() => {
  vi.useRealTimers();
});

describe("Settings > Storage on another machine", () => {
  it("sends nothing for another machine to a home host without remoteStorage", async () => {
    const { transport, client } = setup(false);
    const feeds: RemoteStorageCleanupFeed[] = [];
    const stop = client.watchMachineStorageCleanup(MAC_B, (feed) => feeds.push(feed));
    expect(feeds.at(-1)?.ready).toBe(false);
    expect(feeds.at(-1)?.refusal).toContain("Mac B");
    const result = await client.runStorageCleanup(MAC_B);
    expect(result.ok).toBe(false);
    expect(result.error?.reason).toBe("remote_outdated");
    const direct = await client.command({ type: "run_storage_cleanup", background: true, machine: MAC_B });
    expect(direct.error?.reason).toBe("remote_outdated");
    expect(transport.all("subscribe_storage_cleanup").filter((f) => f.machine)).toHaveLength(0);
    expect(transport.all("run_storage_cleanup")).toHaveLength(0);
    stop();
  });

  it("routes the machine's feed apart from the local one and follows a remote run to its end", async () => {
    const { transport, client } = setup(true);
    const local: StorageCleanupFeed[] = [];
    const remote: StorageCleanupFeed[] = [];
    client.watchStorageCleanup((feed) => local.push(feed));
    client.watchStorageCleanup((feed) => remote.push(feed), MAC_B);
    const sub = transport.all("subscribe_storage_cleanup").find((f) => f.machine?.nodeId === MAC_B.nodeId);
    expect(sub).toBeDefined();
    transport.emit({ type: "storage_cleanup_report", subId: sub!.subId, report: null } as unknown as HostFrame);
    expect(remote.at(-1)?.ready).toBe(true);
    expect(local.every((feed) => !feed.ready)).toBe(true);

    const pending = client.runStorageCleanup(MAC_B);
    await flush();
    const frame = transport.last("run_storage_cleanup")!;
    expect(frame.machine).toEqual(MAC_B);
    expect(frame.background).toBe(true);
    transport.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { storageCleanupRun: run("r1", 1, "running") } } as unknown as HostFrame);
    await flush();
    transport.emit({ type: "storage_cleanup_report", subId: sub!.subId, report: report("r1") } as unknown as HostFrame);
    transport.emit({ type: "storage_cleanup_run", subId: sub!.subId, run: run("r1", 1, "finished") } as unknown as HostFrame);
    const result = await pending;
    expect(result.ok).toBe(true);
    expect(result.value?.storageCleanupReport?.bytesFreed).toBe(42);
    expect(local.every((feed) => feed.report === null)).toBe(true);
  });

  it("keeps the request key across an unknown outcome until the target answers", async () => {
    const { transport, client } = setup(true);
    const first = client.runStorageCleanup(MAC_B);
    await flush();
    const a = transport.last("run_storage_cleanup")!;
    transport.emit({ type: "command_result", reqId: a.reqId, ok: false, error: { code: "unknown_outcome", reason: "disconnected", message: "lost", retryable: true } } as unknown as HostFrame);
    expect((await first).error?.code).toBe("unknown_outcome");

    const second = client.runStorageCleanup(MAC_B);
    await flush();
    const b = transport.last("run_storage_cleanup")!;
    expect(b.clientRequestId).toBe(a.clientRequestId);
    transport.emit({ type: "command_result", reqId: b.reqId, ok: false, error: { code: "failed_precondition", reason: "no_rules", message: "no rules", retryable: false } } as unknown as HostFrame);
    expect((await second).ok).toBe(false);

    void client.runStorageCleanup(MAC_B);
    await flush();
    expect(transport.last("run_storage_cleanup")!.clientRequestId).not.toBe(a.clientRequestId);
  });

  it("answers unknown_outcome when the machine's feed drops during a run, then asks again", async () => {
    vi.useFakeTimers();
    const { transport, client } = setup(true);
    const feeds: StorageCleanupFeed[] = [];
    client.watchStorageCleanup((feed) => feeds.push(feed), MAC_B);
    const sub = transport.last("subscribe_storage_cleanup")!;
    transport.emit({ type: "storage_cleanup_report", subId: sub.subId, report: null } as unknown as HostFrame);
    const pending = client.runStorageCleanup(MAC_B);
    await flush();
    const frame = transport.last("run_storage_cleanup")!;
    transport.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { storageCleanupRun: run("r1", 1, "running") } } as unknown as HostFrame);
    await flush();
    transport.emit({ type: "error", subId: sub.subId, code: "remote_unreachable", message: "Mac B is offline or unreachable" } as HostFrame);
    const result = await pending;
    expect(result.error?.code).toBe("unknown_outcome");
    expect(result.error?.message).toContain("Mac B");
    expect(transport.all("subscribe_storage_cleanup")).toHaveLength(1);
    vi.advanceTimersByTime(REMOTE_STORAGE_RETRY_MS);
    const again = transport.all("subscribe_storage_cleanup");
    expect(again).toHaveLength(2);
    expect(again[1]?.machine).toEqual(MAC_B);

    // The run ended meanwhile; the next Delete now asks with the same key, and the target's dedupe answers with that
    // ended run instead of starting a second one.
    transport.emit({ type: "storage_cleanup_report", subId: again[1]!.subId, report: report("r1") } as unknown as HostFrame);
    transport.emit({ type: "storage_cleanup_run", subId: again[1]!.subId, run: run("r1", 1, "finished") } as unknown as HostFrame);
    const retry = client.runStorageCleanup(MAC_B);
    await flush();
    const second = transport.last("run_storage_cleanup")!;
    expect(second.clientRequestId).toBe(frame.clientRequestId);
    transport.emit({ type: "command_result", reqId: second.reqId, ok: true, value: { storageCleanupRun: run("r1", 1, "finished") } } as unknown as HostFrame);
    const settled = await retry;
    expect(settled.ok).toBe(true);
    // Its end is known now: a later Delete now is a new run with a new key.
    void client.runStorageCleanup(MAC_B);
    await flush();
    expect(transport.last("run_storage_cleanup")!.clientRequestId).not.toBe(frame.clientRequestId);
  });

  it("waits through a run state it does not know and ends only on finished", async () => {
    const { transport, client } = setup(true);
    client.watchStorageCleanup(() => {}, MAC_B);
    const sub = transport.last("subscribe_storage_cleanup")!;
    transport.emit({ type: "storage_cleanup_report", subId: sub.subId, report: null } as unknown as HostFrame);
    let done = false;
    const pending = client.runStorageCleanup(MAC_B).then((result) => {
      done = true;
      return result;
    });
    await flush();
    const frame = transport.last("run_storage_cleanup")!;
    transport.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { storageCleanupRun: { ...run("r1", 1, "running"), state: "[REDACTED]" } } } as unknown as HostFrame);
    await flush();
    transport.emit({ type: "storage_cleanup_run", subId: sub.subId, run: { ...run("r1", 1, "running"), state: "paused" } } as unknown as HostFrame);
    await flush();
    expect(done).toBe(false);
    transport.emit({ type: "storage_cleanup_run", subId: sub.subId, run: run("r1", 1, "finished") } as unknown as HostFrame);
    expect((await pending).ok).toBe(true);
  });
});

