import { afterEach, expect, it } from "vitest";
import { AtomRegistry } from "effect/reactivity";
import { WORKTREE_CLEANUP_OFF } from "@goat2/contracts";
import { GOAT2_ENVIRONMENT_ID } from "./environment";
import { cleanupReadyAtom, cleanupReportAtom, installCleanupPort, installStorageCleanupSettingsWrite, type CleanupPort } from "./worktreeCleanup.tsx";
import { serverEnvironment } from "./state/server";
import { goat2SettingsAtom } from "./providerPort";
import { FakeHost } from "./host/fakeHost";
import { demoWorld } from "./host/demoWorld";
import { HostClient } from "./host/client";
import { memoryStorage } from "./host/outbox";

const preview = { id: "p", plannedCount: 3, startedAt: "2026-11-30T00:00:00Z", seenAt: null, activatesAt: null, requiresConfirmation: false };
const report = { trigger: "automatic" as const, startedAt: preview.startedAt, finishedAt: preview.startedAt, counts: { removed: 0, kept: 0, failed: 0 }, entries: [], omittedCount: 0, bytesFreed: 0, worktreePreview: preview };
afterEach(() => { installCleanupPort(null); installStorageCleanupSettingsWrite(null); });
it("bridges the live preview, permissions and both v1 commands", async () => {
  const calls: unknown[] = [];
  let emit: ((f: { ready: boolean; report: typeof report | null }) => void) | undefined;
  const port: CleanupPort = {
    watch: (cb) => { emit = cb; cb({ ready: true, report }); return () => { emit = undefined; }; },
    respond: async (input) => { calls.push(input); },
  };
  installCleanupPort(port);
  installStorageCleanupSettingsWrite(async (patch) => { calls.push(patch); });
  const registry = AtomRegistry.make();
  const stop = registry.subscribe(cleanupReportAtom, () => {});
  expect(registry.get(cleanupReadyAtom)).toBe(true);
  expect(registry.get(cleanupReportAtom)).toMatchObject({ _tag: "Success", value: { worktreePreview: preview } });
  expect(registry.get(serverEnvironment.respondWorktreeCleanupPreview.permissionAtom(GOAT2_ENVIRONMENT_ID))).toBe(true);
  for (const previewId of ["replaced", "p"]) {
    await serverEnvironment.respondWorktreeCleanupPreview.run(registry, { environmentId: GOAT2_ENVIRONMENT_ID, input: { previewId, response: "seen" } });
  }
  expect((await serverEnvironment.respondWorktreeCleanupPreview.run(registry, { environmentId: GOAT2_ENVIRONMENT_ID, input: { previewId: "p", response: "confirm" } }))._tag).toBe("Success");
  expect((await serverEnvironment.updateSettings.run(registry, { environmentId: GOAT2_ENVIRONMENT_ID, input: { patch: { storageCleanup: WORKTREE_CLEANUP_OFF } } }))._tag).toBe("Success");
  expect(calls).toEqual([{ previewId: "p", response: "seen" }, { previewId: "p", response: "confirm" }, WORKTREE_CLEANUP_OFF]);
  emit?.({ ready: true, report: null });
  expect(registry.get(cleanupReportAtom)).toMatchObject({ _tag: "Success", value: null });
  stop();
  registry.dispose();
});
it("shows one running confirm per preview, and a replaced client never leaves it running", async () => {
  const calls: unknown[] = [];
  const quietPort: CleanupPort = {
    watch: (cb) => { cb({ ready: true, report }); return () => {}; },
    respond: (input) => { calls.push(input); return new Promise<void>(() => {}); }, // a client that never answers
  };
  installCleanupPort(quietPort);
  const registry = AtomRegistry.make();
  const running = serverEnvironment.worktreeCleanupConfirming({ environmentId: GOAT2_ENVIRONMENT_ID, input: { previewId: "p" } });
  const stop = registry.subscribe(running, () => {});
  const confirm = () => void serverEnvironment.respondWorktreeCleanupPreview.run(registry, { environmentId: GOAT2_ENVIRONMENT_ID, input: { previewId: "p", response: "confirm" } });
  confirm();
  await Promise.resolve();
  expect(registry.get(running)).toBe(true);
  confirm();
  await Promise.resolve();
  expect(calls).toHaveLength(1);
  installCleanupPort({ ...quietPort });
  expect(registry.get(running)).toBe(false);
  stop();
  registry.dispose();
});
it("keeps showing a newer run when a replaced client's confirm answers late", async () => {
  const answers: Array<() => void> = [];
  const port = (): CleanupPort => ({
    watch: (cb) => { cb({ ready: true, report }); return () => {}; },
    respond: () => new Promise<void>((resolve) => { answers.push(resolve); }),
  });
  installCleanupPort(port());
  const registry = AtomRegistry.make();
  const running = serverEnvironment.worktreeCleanupConfirming({ environmentId: GOAT2_ENVIRONMENT_ID, input: { previewId: "p" } });
  const stop = registry.subscribe(running, () => {});
  const confirm = () => serverEnvironment.respondWorktreeCleanupPreview.run(registry, { environmentId: GOAT2_ENVIRONMENT_ID, input: { previewId: "p", response: "confirm" } });
  const first = confirm();
  await Promise.resolve();
  installCleanupPort(port());
  const second = confirm();
  await Promise.resolve();
  expect(answers).toHaveLength(2);
  answers[0]?.();
  await first;
  expect(registry.get(running)).toBe(true);
  answers[1]?.();
  await second;
  expect(registry.get(running)).toBe(false);
  stop();
  registry.dispose();
});
it("refuses commands when the host has not advertised cleanup", async () => {
  installCleanupPort(null);
  const registry = AtomRegistry.make();
  expect(registry.get(cleanupReadyAtom)).toBe(false);
  expect(registry.get(serverEnvironment.respondWorktreeCleanupPreview.permissionAtom(GOAT2_ENVIRONMENT_ID))).toBe(false);
  expect((await serverEnvironment.respondWorktreeCleanupPreview.run(registry, { environmentId: GOAT2_ENVIRONMENT_ID, input: { previewId: "p", response: "seen" } }))._tag).toBe("Failure");
  registry.dispose();
});
it("attaches a report watcher when the host port is installed after mount", () => {
  const registry = AtomRegistry.make();
  const stop = registry.subscribe(cleanupReportAtom, () => {});
  const stopReady = registry.subscribe(cleanupReadyAtom, () => {});
  expect(registry.get(cleanupReadyAtom)).toBe(false);
  installCleanupPort({ watch: (cb) => { cb({ ready: true, report }); return () => {}; }, respond: async () => {} });
  expect(registry.get(cleanupReadyAtom)).toBe(true);
  expect(registry.get(cleanupReportAtom)).toMatchObject({ _tag: "Success", value: { worktreePreview: preview } });
  stop(); stopReady(); registry.dispose();
});
it("writes settings while the cleanup report feed is not ready", async () => {
  const fake = new FakeHost(demoWorld());
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  installStorageCleanupSettingsWrite(async (patch) => {
    const result = await client.updateStorageCleanupSettings(patch);
    if (!result.ok) throw new Error(result.error?.message);
  });
  const registry = AtomRegistry.make();
  let settingsLive = false;
  const stopSettings = client.watchSettings((settings) => { settingsLive = settings !== null; });
  try {
    await expect.poll(() => client.getSnapshot().connection).toBe("open");
    await expect.poll(() => settingsLive).toBe(true);
    expect(registry.get(cleanupReadyAtom)).toBe(false);
    const result = await serverEnvironment.updateSettings.run(registry, { environmentId: GOAT2_ENVIRONMENT_ID, input: { patch: { storageCleanup: WORKTREE_CLEANUP_OFF } } });
    expect(result._tag).toBe("Success");
    expect(fake.received).toContainEqual(expect.objectContaining({ type: "update_settings", storageCleanup: WORKTREE_CLEANUP_OFF }));
    expect(registry.get(goat2SettingsAtom).storageCleanup).toMatchObject(WORKTREE_CLEANUP_OFF);
  } finally { stopSettings(); registry.dispose(); client.close(); }
});
