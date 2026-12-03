import { describe, expect, it, vi } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { defaultSelection, startableSelection } from "../providers/ModelChip.tsx";
import { knownRemoteThread, selectionForMachine, waitForRemoteThread } from "./newThreadRemote.ts";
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

  it("opens only a card published for the selected remote machine", () => {
    const remote = { nodeId: "studio", name: "Studio" };
    const card = { machine: remote } as ThreadCard;
    expect(knownRemoteThread({}, "thread", remote)).toBe(false);
    expect(knownRemoteThread({ [threadKey("thread", { nodeId: "other" })]: { ...card, machine: { nodeId: "other", name: "Other" } } }, "thread", remote)).toBe(false);
    expect(knownRemoteThread({ thread: card }, "thread", remote)).toBe(false);
    expect(knownRemoteThread({ [threadKey("thread", remote)]: card }, "thread", remote)).toBe(true);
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

      const missing = waitForRemoteThread(() => ({}), "thread", remote, () => true);
      await vi.advanceTimersByTimeAsync(8000);
      await expect(missing).resolves.toBeNull();

      let mounted = true;
      const cancelled = waitForRemoteThread(() => ({}), "thread", remote, () => mounted);
      mounted = false;
      await vi.advanceTimersByTimeAsync(250);
      await expect(cancelled).resolves.toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });
});
