import { afterEach, expect, it, vi } from "vitest";
import { AtomRegistry } from "effect/reactivity";
import { ThreadId } from "@goat2/contracts";
import { threadWorkspaceNeedsAttention } from "../../components/chat/ThreadWorkspaceBanner";
import { serverEnvironment } from "../state/server";
import { GOAT2_ENVIRONMENT_ID } from "./environment";
import { installWorkspaceRestorePort, type WorkspaceRestorePort } from "./workspaceRestore";
import { describeGoat2WorkspaceRecovery } from "./WorkspaceRestoreBanner";

const id = ThreadId.make("thread-1");
const status = { threadId: id, state: "missing" as const, worktreePath: "/work/tree", branch: "topic", snapshot: null };
const restored = { threadId: id, worktreePath: "/work/tree", branch: "topic", headSha: "abc", restoredFrom: "branch" as const, setupScript: "none" as const };
const success = (value: object) => ({ type: "command_result" as const, reqId: "r", ok: true, value });
const unavailable = { type: "command_result" as const, reqId: "r", ok: false, error: { code: "unavailable" as const, reason: "not_available", message: "Not available", retryable: false } };
afterEach(() => installWorkspaceRestorePort(null));

it("maps the host status to the lifted query", async () => {
  installWorkspaceRestorePort({ status: async () => success({ threadWorkspaceStatus: status }), restore: async () => success({ threadWorkspaceRestore: restored }) });
  const registry = AtomRegistry.make();
  const atom = serverEnvironment.threadWorkspaceStatus({ environmentId: GOAT2_ENVIRONMENT_ID, input: { threadId: id } });
  const stop = registry.subscribe(atom, () => {});
  await vi.waitFor(() => expect(registry.get(atom)).toMatchObject({ _tag: "Success", value: status }));
  expect(threadWorkspaceNeedsAttention(status)).toBe(true);
  stop(); registry.dispose();
});

it("maps not_available to no data without retrying", async () => {
  const read = vi.fn(async () => unavailable);
  installWorkspaceRestorePort({ status: read, restore: async () => unavailable });
  const registry = AtomRegistry.make();
  const atom = serverEnvironment.threadWorkspaceStatus({ environmentId: GOAT2_ENVIRONMENT_ID, input: { threadId: id } });
  const stop = registry.subscribe(atom, () => {});
  await vi.waitFor(() => expect(registry.get(atom)).toMatchObject({ _tag: "Success", value: null }));
  expect(threadWorkspaceNeedsAttention(null)).toBe(false);
  expect(read).toHaveBeenCalledTimes(1);
  stop(); registry.dispose();
});

it("attaches after the port is installed and clears stale data when removed", async () => {
  const registry = AtomRegistry.make();
  const atom = serverEnvironment.threadWorkspaceStatus({ environmentId: GOAT2_ENVIRONMENT_ID, input: { threadId: id } });
  const stop = registry.subscribe(atom, () => {});
  installWorkspaceRestorePort({ status: async () => success({ threadWorkspaceStatus: status }), restore: async () => unavailable });
  await vi.waitFor(() => expect(registry.get(atom)).toMatchObject({ _tag: "Success", value: status }));
  installWorkspaceRestorePort(null);
  expect(registry.get(atom)._tag).toBe("Initial");
  stop(); registry.dispose();
});

it("returns restore success and exposes conflict details to the banner", async () => {
  const port: WorkspaceRestorePort = { status: async () => unavailable, restore: async () => success({ threadWorkspaceRestore: restored }) };
  installWorkspaceRestorePort(port);
  const registry = AtomRegistry.make();
  const target = { environmentId: GOAT2_ENVIRONMENT_ID, input: { threadId: id, mode: "restore" as const } };
  expect(await serverEnvironment.restoreThreadWorkspace.run(registry, target)).toMatchObject({ _tag: "Success", value: restored });
  installWorkspaceRestorePort({ ...port, restore: async () => ({ type: "command_result", reqId: "r", ok: false, error: { code: "conflict", reason: "snapshot_conflict", message: "Snapshot conflicts", retryable: false } }) });
  const failure = await serverEnvironment.restoreThreadWorkspace.run(registry, target);
  expect(failure._tag).toBe("Failure");
  if (failure._tag === "Failure") expect(String(failure.cause)).toContain("Snapshot conflicts");
  registry.dispose();
});

it("waits for an open connection and fetches missing-worktree status immediately on open (D31 item 2)", async () => {
  let open = false;
  const openListeners = new Set<() => void>();
  const read = vi.fn(async () => success({ threadWorkspaceStatus: status }));
  installWorkspaceRestorePort({
    status: read,
    restore: async () => unavailable,
    isOpen: () => open,
    subscribeOpen: (listener) => {
      openListeners.add(listener);
      return () => openListeners.delete(listener);
    },
  });
  const registry = AtomRegistry.make();
  const atom = serverEnvironment.threadWorkspaceStatus({ environmentId: GOAT2_ENVIRONMENT_ID, input: { threadId: id } });
  const stop = registry.subscribe(atom, () => {});
  expect(read).not.toHaveBeenCalled();
  expect(registry.get(atom)._tag).toBe("Initial");

  open = true;
  for (const listener of openListeners) listener();
  await vi.waitFor(() => expect(registry.get(atom)).toMatchObject({ _tag: "Success", value: status }));
  expect(read).toHaveBeenCalledTimes(1);
  stop();
  registry.dispose();
});

it("omits the false auto-recreate-on-send sentence from GOAT 2 banner copy (D31 item 3)", () => {
  const missing = describeGoat2WorkspaceRecovery({ state: "missing", worktreePath: "/work/tree", branch: "topic", recreatable: true });
  expect(missing.inPlace).toBe(true);
  expect(missing.body).toContain("Recreate rebuilds it from topic");
  expect(missing.body).not.toMatch(/Sending a message/i);

  const cleaned = describeGoat2WorkspaceRecovery({ state: "cleaned", worktreePath: "/work/tree", branch: "topic", recreatable: true });
  expect(cleaned.inPlace).toBe(true);
  expect(cleaned.body).toContain("Restore brings back its files");
  expect(cleaned.body).not.toMatch(/Sending a message/i);

  const nonRecreatable = describeGoat2WorkspaceRecovery({ state: "missing", worktreePath: "/ext/tree", branch: "topic", recreatable: false });
  expect(nonRecreatable.inPlace).toBe(false);
  expect(nonRecreatable.body).toContain("Put the folder back at /ext/tree");
});
