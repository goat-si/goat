import { describe, expect, it, vi } from "vitest";
import { HostClient } from "./client.ts";
import type { StorageCleanupFeed } from "@goat2/client";
import { demoWorld } from "./demoWorld.ts";
import { FakeHost } from "./fakeHost.ts";
import { memoryStorage } from "./outbox.ts";

// v1 WORKTREE_CLEANUP_OFF (storageCleanupSettings.ts:105 @ 916b5ccc1b2).
const off = { worktreeKeepRecent: null, worktreeAfterDays: null, worktreeSettledAfterDays: null, worktreeOnArchive: false, worktreeOnDelete: false, worktreeOnMerge: false, worktreeUnchanged: false } as const;

function setup(world = demoWorld()) {
  const fake = new FakeHost(world, { now: () => "2026-11-30T12:00:00.000Z" });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  const feeds: StorageCleanupFeed[] = [];
  const stop = client.watchStorageCleanup((feed) => feeds.push(feed));
  return { fake, client, feeds, stop };
}
function cleanupWorld(requiresConfirmation = false) {
  const world = demoWorld();
  world.cleanupPreview = { requiresConfirmation };
  return world;
}

describe("C5-37 storage cleanup feed", () => {
  it.each([false, true])("marks the preview seen with confirmation=%s and confirms cleanup", async (requiresConfirmation) => {
    vi.useFakeTimers();
    const { fake, client, feeds, stop } = setup(cleanupWorld(requiresConfirmation));
    try {
      await vi.advanceTimersByTimeAsync(0);
      expect(feeds.at(-1)?.ready).toBe(true);
      expect(feeds.at(-1)?.report?.worktreePreview).toEqual({ id: "preview-demo", plannedCount: 3, startedAt: "2026-11-30T12:00:00.000Z", seenAt: null, activatesAt: null, requiresConfirmation });
      expect(fake.received).toContainEqual(expect.objectContaining({ type: "subscribe_storage_cleanup" }));
      const seen = client.respondWorktreeCleanupPreview({ previewId: "preview-demo", response: "seen" });
      await vi.advanceTimersByTimeAsync(0);
      expect((await seen).ok).toBe(true);
      expect(feeds.at(-1)?.report?.worktreePreview).toMatchObject({ seenAt: "2026-11-30T12:00:00.000Z", activatesAt: requiresConfirmation ? null : "2026-12-01T12:00:00.000Z" });
      expect(fake.received).toContainEqual(expect.objectContaining({ type: "respond_worktree_cleanup_preview", previewId: "preview-demo", response: "seen" }));
      const confirmed = client.respondWorktreeCleanupPreview({ previewId: "preview-demo", response: "confirm" });
      await vi.advanceTimersByTimeAsync(0);
      expect((await confirmed).ok).toBe(true);
      expect(feeds.at(-1)?.report?.worktreePreview).toBeUndefined();
    } finally { stop(); client.close(); vi.useRealTimers(); }
  });

  it("answers a stale preview with conflict / preview_changed and Turn off clears the preview through update_settings", async () => {
    vi.useFakeTimers();
    const { fake, client, feeds, stop } = setup(cleanupWorld());
    try {
      await vi.advanceTimersByTimeAsync(0);
      const stale = client.respondWorktreeCleanupPreview({ previewId: "old-preview", response: "confirm" });
      await vi.advanceTimersByTimeAsync(0);
      expect(await stale).toMatchObject({ ok: false, error: { code: "conflict", reason: "preview_changed" } });
      expect(feeds.at(-1)?.report?.worktreePreview?.id).toBe("preview-demo");
      // One rule off is a settings change, not Turn off: the preview stays.
      const partial = client.updateStorageCleanupSettings({ worktreeOnDelete: false });
      await vi.advanceTimersByTimeAsync(0);
      expect((await partial).ok).toBe(true);
      expect(feeds.at(-1)?.report?.worktreePreview?.id).toBe("preview-demo");
      const result = client.updateStorageCleanupSettings(off);
      await vi.advanceTimersByTimeAsync(0);
      expect((await result).ok).toBe(true);
      expect(fake.received).toContainEqual(expect.objectContaining({ type: "update_settings", storageCleanup: off }));
      expect(feeds.at(-1)?.report?.worktreePreview).toBeUndefined();
    } finally { stop(); client.close(); vi.useRealTimers(); }
  });

// Lane WC: a host with host_status.storageCleanupBackground answers a confirm once the run is accepted; the client's
  // answer then follows the run on the feed (no 15 s command bound, one run for repeated confirms), and an older host
  // gets no background field.
  it("takes a confirm at once on a host with background answers and answers after the run ends on the feed", async () => {
    vi.useFakeTimers();
    const { fake, client, feeds, stop } = setup(cleanupWorld());
    fake.serveCleanupRuns({ hold: true });
    try {
      await vi.advanceTimersByTimeAsync(0);
      let settled = false;
      const confirmed = client.respondWorktreeCleanupPreview({ previewId: "preview-demo", response: "confirm" }).then((r) => { settled = true; return r; });
      await vi.advanceTimersByTimeAsync(0);
      expect(fake.received).toContainEqual(expect.objectContaining({ type: "respond_worktree_cleanup_preview", response: "confirm", background: true }));
      expect(feeds.at(-1)?.run).toMatchObject({ state: "running", checked: 0, total: 3 });
      await vi.advanceTimersByTimeAsync(60_000);
      expect(settled).toBe(false);
      const again = client.respondWorktreeCleanupPreview({ previewId: "preview-demo", response: "confirm" });
      await vi.advanceTimersByTimeAsync(0);
      const runId = feeds.at(-1)?.run?.runId;
      fake.finishCleanupRun();
      await vi.advanceTimersByTimeAsync(0);
      expect(await confirmed).toMatchObject({ ok: true, value: { storageCleanupRun: { runId, state: "finished" }, storageCleanupReport: { runId, counts: { removed: 3 } } } });
      expect(await again).toMatchObject({ ok: true, value: { storageCleanupRun: { runId, state: "finished" } } });
      expect(feeds.at(-1)?.report?.worktreePreview).toBeUndefined();
      expect(feeds.at(-1)?.run).toMatchObject({ runId, state: "finished", checked: 3 });
    } finally { stop(); client.close(); vi.useRealTimers(); }
  });

  it("answers unknown_outcome when the connection drops while a confirmed background run goes", async () => {
    vi.useFakeTimers();
    const { fake, client, feeds, stop } = setup(cleanupWorld());
    fake.serveCleanupRuns({ hold: true });
    try {
      await vi.advanceTimersByTimeAsync(0);
      const confirmed = client.respondWorktreeCleanupPreview({ previewId: "preview-demo", response: "confirm" });
      await vi.advanceTimersByTimeAsync(0);
      expect(feeds.at(-1)?.run).toMatchObject({ state: "running" });
      fake.drop();
      await vi.advanceTimersByTimeAsync(0);
      expect(await confirmed).toMatchObject({ ok: false, error: { code: "unknown_outcome" } });
    } finally { stop(); client.close(); vi.useRealTimers(); }
  });

  it("keeps a run's end, so a later wait for it settles at once", async () => {
    vi.useFakeTimers();
    const { fake, client, stop } = setup(cleanupWorld());
    fake.serveCleanupRuns({ hold: true });
    try {
      await vi.advanceTimersByTimeAsync(0);
      const first = client.respondWorktreeCleanupPreview({ previewId: "preview-demo", response: "confirm" });
      await vi.advanceTimersByTimeAsync(0);
      fake.finishCleanupRun();
      await vi.advanceTimersByTimeAsync(0);
      expect((await first).ok).toBe(true);
      // The client keeps the ended run: a later wait for it settles at once, even with no run going.
      const ended = await (client as unknown as { waitForStorageCleanupRun(run: { runId: string; number: number }): Promise<{ state: string } | null> })
        .waitForStorageCleanupRun({ runId: "run-demo-1", number: 1 });
      expect(ended).toMatchObject({ state: "finished" });
    } finally { stop(); client.close(); vi.useRealTimers(); }
  });

  it("settles when the connection drops before the cleanup feed's first report", async () => {
    vi.useFakeTimers();
    const fake = new FakeHost(cleanupWorld(), { now: () => "2026-11-30T12:00:00.000Z" });
    fake.serveCleanupRuns({ hold: true });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    try {
      await vi.advanceTimersByTimeAsync(0);
      // No cleanup watcher yet: the waiter is the first, and the socket closes before the feed's first report.
      const confirmed = client.respondWorktreeCleanupPreview({ previewId: "preview-demo", response: "confirm" });
      for (let i = 0; i < 20 && !fake.received.some((f) => f.type === "subscribe_storage_cleanup"); i++) await Promise.resolve();
      expect(fake.received).toContainEqual(expect.objectContaining({ type: "subscribe_storage_cleanup" }));
      fake.drop();
      await vi.advanceTimersByTimeAsync(0);
      expect(await confirmed).toMatchObject({ ok: false, error: { code: "unknown_outcome" } });
    } finally { client.close(); vi.useRealTimers(); }
  });

  it("answers unknown_outcome when a later run shows up without this run's end", async () => {
    vi.useFakeTimers();
    const { fake, client, feeds, stop } = setup(cleanupWorld());
    fake.serveCleanupRuns({ hold: true });
    try {
      await vi.advanceTimersByTimeAsync(0);
      const confirmed = client.respondWorktreeCleanupPreview({ previewId: "preview-demo", response: "confirm" });
      await vi.advanceTimersByTimeAsync(0);
      expect(feeds.at(-1)?.run).toMatchObject({ runId: "run-demo-1", number: 1, state: "running" });
      fake.endCleanupRunUnseen();
      await vi.advanceTimersByTimeAsync(0);
      expect(feeds.at(-1)?.run).toMatchObject({ number: 2, state: "running" });
      expect(await confirmed).toMatchObject({ ok: false, error: { code: "unknown_outcome" } });
    } finally { stop(); client.close(); vi.useRealTimers(); }
  });

  it("settles when the host refuses the cleanup feed before its first report", async () => {
    vi.useFakeTimers();
    const fake = new FakeHost(cleanupWorld(), { now: () => "2026-11-30T12:00:00.000Z" });
    fake.serveCleanupRuns({ hold: true });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    try {
      await vi.advanceTimersByTimeAsync(0);
      const confirmed = client.respondWorktreeCleanupPreview({ previewId: "preview-demo", response: "confirm" });
      for (let i = 0; i < 20 && !fake.received.some((f) => f.type === "respond_worktree_cleanup_preview"); i++) await Promise.resolve();
      fake.refuseCleanupFeed();
      await vi.advanceTimersByTimeAsync(0);
      expect(fake.received).toContainEqual(expect.objectContaining({ type: "subscribe_storage_cleanup" }));
      expect(await confirmed).toMatchObject({ ok: false, error: { code: "unknown_outcome" } });
    } finally { client.close(); vi.useRealTimers(); }
  });

  it("sends no background field to an older host", async () => {
    vi.useFakeTimers();
    const { fake, client, stop } = setup(cleanupWorld());
    try {
      await vi.advanceTimersByTimeAsync(0);
      const confirmed = client.respondWorktreeCleanupPreview({ previewId: "preview-demo", response: "confirm" });
      await vi.advanceTimersByTimeAsync(0);
      expect((await confirmed).ok).toBe(true);
      const sent = fake.received.filter((f) => f.type === "respond_worktree_cleanup_preview");
      expect(sent).toHaveLength(1);
      expect(sent[0]).not.toHaveProperty("background");
    } finally { stop(); client.close(); vi.useRealTimers(); }
  });

  it("a host that does not serve storage cleanup refuses the subscription and the feed stays not ready", async () => {
    vi.useFakeTimers();
    const { fake, client, feeds, stop } = setup();
    try {
      await vi.advanceTimersByTimeAsync(0);
      expect(fake.received).toContainEqual(expect.objectContaining({ type: "subscribe_storage_cleanup" }));
      expect(feeds.every((feed) => !feed.ready && feed.report === null)).toBe(true);
      stop();
      // The refused subscription is gone: unmounting sends no unsubscribe for it.
      expect(fake.received.filter((f) => f.type === "unsubscribe")).toEqual([]);
      const respond = client.respondWorktreeCleanupPreview({ previewId: "x", response: "seen" });
      await vi.advanceTimersByTimeAsync(0);
      expect(await respond).toMatchObject({ ok: false, error: { reason: "not_available" } });
    } finally { stop(); client.close(); vi.useRealTimers(); }
  });
});
