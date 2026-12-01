import { afterEach, expect, it } from "vitest";
import { AtomRegistry } from "effect/reactivity";
import { WORKTREE_CLEANUP_OFF } from "@goat/contracts";
import { GOAT2_ENVIRONMENT_ID } from "./environment";
import { cleanupReadyAtom, cleanupReportAtom, installCleanupPort, type CleanupPort } from "./worktreeCleanup";
import { serverEnvironment } from "../state/server";

const preview = { id: "p", plannedCount: 3, startedAt: "2026-11-30T00:00:00Z", seenAt: null, activatesAt: null, requiresConfirmation: false };
const report = { trigger: "automatic" as const, startedAt: preview.startedAt, finishedAt: preview.startedAt, counts: { removed: 0, kept: 0, failed: 0 }, entries: [], omittedCount: 0, bytesFreed: 0, worktreePreview: preview };
afterEach(() => installCleanupPort(null));
it("bridges the live preview, permissions and both v1 commands", async () => {
  const calls: unknown[] = [];
  let emit: ((f: { ready: boolean; report: typeof report | null }) => void) | undefined;
  const port: CleanupPort = {
    watch: (cb) => { emit = cb; cb({ ready: true, report }); return () => { emit = undefined; }; },
    respond: async (input) => { calls.push(input); },
    update: async (patch) => { calls.push(patch); },
  };
  installCleanupPort(port);
  const registry = AtomRegistry.make();
  const stop = registry.subscribe(cleanupReportAtom, () => {});
  expect(registry.get(cleanupReadyAtom)).toBe(true);
  expect(registry.get(cleanupReportAtom)).toMatchObject({ _tag: "Success", value: { worktreePreview: preview } });
  expect(registry.get(serverEnvironment.respondWorktreeCleanupPreview.permissionAtom(GOAT2_ENVIRONMENT_ID))).toBe(true);
  expect((await serverEnvironment.respondWorktreeCleanupPreview.run(registry, { environmentId: GOAT2_ENVIRONMENT_ID, input: { previewId: "p", response: "confirm" } }))._tag).toBe("Success");
  expect((await serverEnvironment.updateSettings.run(registry, { environmentId: GOAT2_ENVIRONMENT_ID, input: { patch: { storageCleanup: WORKTREE_CLEANUP_OFF } } }))._tag).toBe("Success");
  expect(calls).toEqual([{ previewId: "p", response: "confirm" }, WORKTREE_CLEANUP_OFF]);
  emit?.({ ready: true, report: null });
  expect(registry.get(cleanupReportAtom)).toMatchObject({ _tag: "Success", value: null });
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
  installCleanupPort({ watch: (cb) => { cb({ ready: true, report }); return () => {}; }, respond: async () => {}, update: async () => {} });
  expect(registry.get(cleanupReadyAtom)).toBe(true);
  expect(registry.get(cleanupReportAtom)).toMatchObject({ _tag: "Success", value: { worktreePreview: preview } });
  stop(); stopReady(); registry.dispose();
});
