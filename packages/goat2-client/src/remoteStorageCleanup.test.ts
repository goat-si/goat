// Per-machine Settings > Storage cleanup feeds and runs shared by Web and the phone (Part 3 slice 5C).
import { describe, expect, it } from "vitest";
import type { ClientFrame, HostFrame, MachineRef, StorageCleanupRun } from "@goat2/contracts-rs";
import type { TimerPort } from "./ports.ts";
import {
  REMOTE_STORAGE_RETRY_MS,
  RemoteStorageCleanupRegistry,
  remoteStorageOutdatedError,
  type RemoteRunFrame,
  type RemoteStorageCleanupFeed,
  type RemoteStorageCommandResult,
} from "./remoteStorageCleanup.ts";

const MAC_B: MachineRef = { nodeId: "node-mac-b", name: "Mac B" };

function manualTimers() {
  const pending = new Map<number, { cb: () => void; ms: number }>();
  let next = 0;
  const port: TimerPort<number> = {
    setTimeout: (cb, ms) => {
      pending.set(++next, { cb, ms });
      return next;
    },
    clearTimeout: (handle) => {
      pending.delete(handle);
    },
  };
  const fire = () => {
    const entries = [...pending.values()];
    pending.clear();
    for (const timer of entries) timer.cb();
    return entries.map((timer) => timer.ms);
  };
  return { port, pending, fire };
}

function setup(answers: RemoteStorageCommandResult[] = [], capability: boolean | null = true) {
  const sent: ClientFrame[] = [];
  const commands: Array<{ frame: RemoteRunFrame; key: string }> = [];
  const timers = manualTimers();
  let counter = 0;
  let keys = 0;
  const registry = new RemoteStorageCleanupRegistry(
    {
      isOpen: () => true,
      capability: () => capability,
      send: (frame) => sent.push(frame),
      nextSubId: (prefix) => prefix + "-" + ++counter,
      newKey: () => "key-" + ++keys,
      command: async (frame, key) => {
        commands.push({ frame, key });
        const answer = answers.shift();
        if (!answer) throw new Error("no answer queued");
        return answer;
      },
    },
    timers.port,
  );
  return { registry, sent, commands, timers };
}

const frame = (value: unknown) => value as HostFrame;
const run = (runId: string, number: number, state: string) => ({ runId, number, state }) as unknown as StorageCleanupRun;

describe("RemoteStorageCleanupRegistry", () => {
  it("retries an unreachable machine's feed through the injected timer port", () => {
    const { registry, sent, timers } = setup();
    const feeds: RemoteStorageCleanupFeed[] = [];
    registry.watch(MAC_B, (feed) => feeds.push(feed));
    expect(sent).toEqual([{ type: "subscribe_storage_cleanup", subId: "remote-storage-node-mac-b-1", machine: MAC_B }]);
    registry.handleFrame(frame({ type: "error", subId: "remote-storage-node-mac-b-1", code: "remote_unreachable", message: "Mac B is away" }));
    expect(feeds.at(-1)).toEqual({ ready: false, report: null, run: null, refusal: "Mac B is away" });
    expect(timers.fire()).toEqual([REMOTE_STORAGE_RETRY_MS]);
    expect(sent.at(-1)).toEqual({ type: "subscribe_storage_cleanup", subId: "remote-storage-node-mac-b-2", machine: MAC_B });
  });

  it("cancels a pending retry when the last watcher leaves", () => {
    const { registry, timers } = setup();
    const stop = registry.watch(MAC_B, () => undefined);
    registry.handleFrame(frame({ type: "error", subId: "remote-storage-node-mac-b-1", code: "remote_restarted", message: "" }));
    expect(timers.pending.size).toBe(1);
    stop();
    expect(timers.pending.size).toBe(0);
  });

  it("answers a run once the machine's feed shows it finished, with that run's report", async () => {
    const { registry, commands } = setup([
      { type: "command_result", reqId: "r1", ok: true, value: { storageCleanupRun: run("run-1", 4, "running") } },
    ]);
    const stopFeed = registry.watch(MAC_B, () => undefined);
    const answer = registry.run(MAC_B);
    for (let i = 0; i < 5; i += 1) await Promise.resolve();
    expect(commands).toEqual([{ frame: { type: "run_storage_cleanup", background: true, machine: MAC_B }, key: "key-1" }]);
    expect(registry.hasPendingRun(MAC_B)).toBe(true);
    registry.handleFrame(frame({ type: "storage_cleanup_report", subId: "remote-storage-node-mac-b-1", report: { runId: "run-1" } }));
    registry.handleFrame(frame({ type: "storage_cleanup_run", subId: "remote-storage-node-mac-b-1", run: run("run-1", 4, "finished") }));
    await expect(answer).resolves.toEqual({
      type: "command_result",
      reqId: "r1",
      ok: true,
      value: { storageCleanupRun: run("run-1", 4, "finished"), storageCleanupReport: { runId: "run-1" } },
    });
    expect(registry.hasPendingRun(MAC_B)).toBe(false);
    stopFeed();
  });

  it("answers no_answer once a later run shows up, keeps the key and drops its own watch", async () => {
    const { registry, sent } = setup([
      { type: "command_result", reqId: "r1", ok: true, value: { storageCleanupRun: run("run-1", 4, "running") } },
    ]);
    const answer = registry.run(MAC_B);
    for (let i = 0; i < 5; i += 1) await Promise.resolve();
    expect(sent).toEqual([{ type: "subscribe_storage_cleanup", subId: "remote-storage-node-mac-b-1", machine: MAC_B }]);
    registry.handleFrame(frame({ type: "storage_cleanup_run", subId: "remote-storage-node-mac-b-1", run: run("run-2", 5, "running") }));
    await expect(answer).resolves.toMatchObject({ ok: false, error: { code: "unknown_outcome", reason: "no_answer" } });
    await Promise.resolve();
    expect(sent.at(-1)).toEqual({ type: "unsubscribe", subId: "remote-storage-node-mac-b-1" });
    expect(registry.hasPendingRun(MAC_B)).toBe(true);
  });

  it("keeps the request key across an open outcome so the retry dedupes", async () => {
    const lost: RemoteStorageCommandResult = {
      type: "command_result",
      reqId: "r1",
      ok: false,
      error: { code: "unknown_outcome", reason: "no_answer", message: "lost", retryable: true },
    };
    const refused: RemoteStorageCommandResult = {
      type: "command_result",
      reqId: "r2",
      ok: false,
      error: { code: "failed_precondition", reason: "busy", message: "busy", retryable: false },
    };
    const { registry, commands } = setup([lost, refused]);
    await registry.run(MAC_B);
    expect(registry.hasPendingRun(MAC_B)).toBe(true);
    await registry.run(MAC_B);
    expect(commands.map((c) => c.key)).toEqual(["key-1", "key-1"]);
    expect(registry.hasPendingRun(MAC_B)).toBe(false);
  });

  it("answers outdated without sending when the host lacks remoteStorage", async () => {
    const { registry, commands, sent } = setup([], false);
    await expect(registry.run(MAC_B)).resolves.toEqual({ type: "command_result", reqId: "", ok: false, error: remoteStorageOutdatedError(MAC_B) });
    registry.watch(MAC_B, () => undefined);
    expect(commands).toEqual([]);
    expect(sent).toEqual([]);
  });
});
