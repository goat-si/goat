import { EnvironmentId, ProjectId } from "@goat2/contracts";
import { describe, expect, it, vi } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { defaultSelection, startableSelection } from "../providers/ModelChip.tsx";
import { knownRemoteThread, selectionForMachine, waitForRemoteThread } from "./newThreadRemote.ts";
import { __resetNewThreadDraftForTests, applyNewThreadDefault, beginNewThreadDraft, readNewThreadDraft, resetNewThreadWorkspace, setNewThreadWorkspace, targetNewThread, targetNewThreadMachine } from "../newThreadDraft.ts";
import { threadKey } from "../host/threadIdentity.ts";

describe("remote new-thread selection", () => {
  it("drops a selection from a different machine and blocks until its catalog arrives", () => {
    const picked = { machine: "", selection: { instanceId: "local", model: "local-model" } };
    const loading = selectionForMachine(picked, "remote", null, true);
    expect(loading).toBeNull();
    expect(startableSelection(loading, null, null).ok).toBe(false);
    const remote = demoProviderEntries("2026-12-01T00:00:00Z");
    const selected = selectionForMachine(picked, "remote", remote, true);
    expect(selected).toEqual(defaultSelection(remote));
    expect(startableSelection(picked.selection, remote, null).ok).toBe(false);
  });

  it("preserves a compatible current or saved model when switching to a remote machine whose catalog offers it", () => {
    const remote = demoProviderEntries("2026-12-01T00:00:00Z");
    const validOnBoth = { instanceId: "codex", model: "gpt-6.1-sol" };
    const enabled = { ...validOnBoth, options: [{ id: "persistenceMode", value: true }] };
    expect(selectionForMachine({ machine: ":0", selection: enabled }, ":0", remote, false)).toEqual(enabled);
    expect(selectionForMachine({ machine: ":0", selection: enabled }, "studio:1", remote, true)).toEqual({ ...validOnBoth, options: [] });
    // While the remote catalog is still loading, block (never trust the local pick yet).
    expect(selectionForMachine({ machine: ":0", selection: validOnBoth }, "studio:1", null, true)).toBeNull();
    // Once the remote catalog arrives with codex/gpt-6.1-sol enabled, preserve it instead of dropping to Choose a model.
    expect(selectionForMachine({ machine: ":0", selection: validOnBoth }, "studio:1", remote, true)).toEqual(validOnBoth);
    // Also preserve a saved default when nothing was explicitly picked locally.
    expect(selectionForMachine(null, "studio:1", remote, true, validOnBoth)).toEqual(validOnBoth);
    // Drop a saved default that is unavailable on the remote machine.
    expect(selectionForMachine(null, "studio:1", remote, true, { instanceId: "local-only", model: "missing" })).toBeNull();
    // Fall back to a startable saved default when a prior machine's picked model is unavailable on the next machine.
    expect(selectionForMachine({ machine: "other:0", selection: { instanceId: "other-only", model: "missing" } }, "studio:1", remote, true, validOnBoth)).toEqual(validOnBoth);
  });

  it("opens only a card published for the selected remote machine", () => {
    const remote = { nodeId: "studio", name: "Studio" };
    const card = { machine: remote } as ThreadCard;
    expect(knownRemoteThread({}, "thread", remote)).toBe(false);
    expect(knownRemoteThread({ [threadKey("thread", { nodeId: "other" })]: { ...card, machine: { nodeId: "other", name: "Other" } } }, "thread", remote)).toBe(false);
    expect(knownRemoteThread({ thread: card }, "thread", remote)).toBe(false);
    expect(knownRemoteThread({ [threadKey("thread", remote)]: card }, "thread", remote)).toBe(true);
  });

  it("cancels a remote card wait when a newer draft opens after the accepted start reset", async () => {
    vi.useFakeTimers();
    try {
      const machine = { nodeId: "studio", name: "Studio" };
      beginNewThreadDraft({ intent: "explicit", machine });
      resetNewThreadWorkspace();
      const cards: Record<string, ThreadCard> = {};
      const onReady = vi.fn();
      const pending = waitForRemoteThread(() => cards, "thread", machine, () => true, onReady);
      beginNewThreadDraft({ intent: "explicit", machine: null });
      cards[threadKey("thread", machine)] = { machine } as ThreadCard;
      await vi.advanceTimersByTimeAsync(250);
      await expect(pending).resolves.toBeNull();
      expect(onReady).not.toHaveBeenCalled();
      for (const choose of [
        () => targetNewThread({ environmentId: EnvironmentId.make(machine.nodeId), projectId: ProjectId.make("other") }),
        () => setNewThreadWorkspace({ branch: "other" }),
        () => { targetNewThreadMachine(null); targetNewThreadMachine(machine); },
        null,
      ]) {
        resetNewThreadWorkspace();
        const timedOut = vi.fn();
        const result = waitForRemoteThread(() => ({}), "thread", machine, () => true, undefined, timedOut);
        applyNewThreadDefault(readNewThreadDraft().generation, { kind: "remote", source: "hub", ...machine });
        setNewThreadWorkspace({ branch: "default" }, "auto");
        choose?.();
        await vi.advanceTimersByTimeAsync(8000);
        await expect(result).resolves.toBeNull();
        expect(timedOut).toHaveBeenCalledTimes(choose ? 0 : 1);
      }
    } finally {
      vi.useRealTimers();
      __resetNewThreadDraftForTests();
    }
  });

  it("waits for a matching remote card and stops after eight seconds or unmount", async () => {
    vi.useFakeTimers();
    try {
      const remote = { nodeId: "studio", name: "Studio" };
      let cards: Record<string, ThreadCard> = {};
      const pending = waitForRemoteThread(() => cards, "thread", remote, () => true);
      await vi.advanceTimersByTimeAsync(500);
      cards = { [threadKey("thread", remote)]: { machine: remote } as ThreadCard };
      await vi.advanceTimersByTimeAsync(250);
      await expect(pending).resolves.toBe(threadKey("thread", remote));

      const onTimeout = vi.fn();
      const missing = waitForRemoteThread(() => ({}), "thread", remote, () => true, undefined, onTimeout);
      await vi.advanceTimersByTimeAsync(8000);
      await expect(missing).resolves.toBeNull();
      expect(onTimeout).toHaveBeenCalledOnce();

      let mounted = true;
      const cancelled = waitForRemoteThread(() => ({}), "thread", remote, () => mounted, undefined, onTimeout);
      mounted = false;
      await vi.advanceTimersByTimeAsync(250);
      await expect(cancelled).resolves.toBeNull();
      expect(onTimeout).toHaveBeenCalledOnce();
    } finally {
      vi.useRealTimers();
    }
  });
});
