import { describe, expect, it, vi } from "vitest";
import {
  runWithThreadConfirmation,
  shouldConfirmThreadAction,
  threadConfirmationPrompt,
  type ThreadConfirmationSettings,
} from "./threadConfirmations.ts";

describe("threadConfirmations (confirmThreadUnpin / confirmThreadArchive / confirmThreadDelete)", () => {
  const allOff: ThreadConfirmationSettings = {
    confirmThreadUnpin: false,
    confirmThreadArchive: false,
    confirmThreadDelete: false,
  };
  const allOn: ThreadConfirmationSettings = {
    confirmThreadUnpin: true,
    confirmThreadArchive: true,
    confirmThreadDelete: true,
  };

  it("evaluates each toggle independently", () => {
    expect(shouldConfirmThreadAction("unpin", allOff)).toBe(false);
    expect(shouldConfirmThreadAction("archive", allOff)).toBe(false);
    expect(shouldConfirmThreadAction("delete", allOff)).toBe(false);
    expect(shouldConfirmThreadAction("unpin", allOn)).toBe(true);
    expect(shouldConfirmThreadAction("archive", allOn)).toBe(true);
    expect(shouldConfirmThreadAction("delete", allOn)).toBe(true);
  });

  it("formats GOAT v1 confirmation prompts and destructive variant only for delete", () => {
    expect(threadConfirmationPrompt("unpin", "Auth fix")).toEqual({
      message: 'Unpin thread "Auth fix"?\nThis will move the thread out of your pinned section.',
      variant: "default",
    });
    expect(threadConfirmationPrompt("archive", "Auth fix")).toEqual({
      message: 'Archive thread "Auth fix"?',
      variant: "default",
    });
    const deletePrompt = threadConfirmationPrompt("delete", "Auth fix", { softDeleteReceipts: true });
    expect(deletePrompt).toEqual({
      message: 'Delete thread "Auth fix"?\nYou can restore it from Recently deleted in Settings for 7 days.',
      variant: "destructive",
      labels: { confirm: "Delete" },
    });
    expect(deletePrompt.message.toLowerCase()).not.toContain("permanent");
    expect(threadConfirmationPrompt("archive", "   ").message).toBe('Archive thread "this thread"?');
  });

  it("says a delete is permanent when the host has soft delete off, and promises recovery only when it said so", () => {
    expect(threadConfirmationPrompt("delete", "Auth fix", { softDeleteReceipts: false })).toEqual({
      message: 'Delete thread "Auth fix"?\nThis permanently clears conversation history for this thread.',
      variant: "destructive",
      labels: { confirm: "Delete" },
    });
    expect(threadConfirmationPrompt("delete", "Auth fix", { softDeleteReceipts: true }).message).toContain("for 7 days");
    // No status yet, or a host before softDeleteReceipts (it may run with soft delete off): no recovery promised.
    for (const unknown of [threadConfirmationPrompt("delete", "Auth fix", { softDeleteReceipts: null }), threadConfirmationPrompt("delete", "Auth fix", {})]) {
      expect(unknown).toEqual({
        message: 'Delete thread "Auth fix"?\nIt may be deleted permanently: this host has not said whether it keeps deleted threads for 7 days.',
        variant: "destructive",
        labels: { confirm: "Delete" },
      });
    }
  });

  it("names the other machine for a remote thread and promises no recovery this host cannot give", () => {
    const remote = threadConfirmationPrompt("delete", "Auth fix", { softDeleteReceipts: true, machine: { nodeId: "studio-node", name: "Studio" } });
    expect(remote.message).toBe(
      'Delete thread "Auth fix" on Studio?\nIt is deleted on Studio. Only Studio can restore it, from its Recently deleted list if it keeps one.',
    );
    expect(remote.message).not.toContain("7 days");
    // A machine with a blank name is still another machine: its node id is shown, and no local recovery is promised.
    for (const name of ["", "   "]) {
      const blank = threadConfirmationPrompt("delete", "Auth fix", { softDeleteReceipts: true, machine: { nodeId: "studio-node", name } });
      expect(blank.message).toBe(
        'Delete thread "Auth fix" on studio-node?\nIt is deleted on studio-node. Only studio-node can restore it, from its Recently deleted list if it keeps one.',
      );
    }
    expect(threadConfirmationPrompt("archive", "Auth fix", { machine: { nodeId: "studio-node", name: "Studio" } }).message).toBe('Archive thread "Auth fix" on Studio?');
  });

  it("executes immediately without calling confirmDialog when the toggle is false", () => {
    for (const action of ["unpin", "archive", "delete"] as const) {
      const confirm = vi.fn(async () => false);
      const onConfirmed = vi.fn();
      runWithThreadConfirmation({
        action,
        title: "Sprint notes",
        settings: allOff,
        confirm,
        onConfirmed,
      });
      expect(confirm).not.toHaveBeenCalled();
      expect(onConfirmed).toHaveBeenCalledTimes(1);
    }
  });

  it("asks confirmDialog when the toggle is true and only runs when confirmed", async () => {
    // 1. Delete confirmed -> runs with destructive variant
    const confirmDelete = vi.fn(async () => true);
    const onDelete = vi.fn();
    runWithThreadConfirmation({
      action: "delete",
      title: "Old thread",
      settings: allOn,
      confirm: confirmDelete,
      deleteContext: { softDeleteReceipts: true },
      onConfirmed: onDelete,
    });
    expect(confirmDelete).toHaveBeenCalledWith(
      'Delete thread "Old thread"?\nYou can restore it from Recently deleted in Settings for 7 days.',
      { variant: "destructive", labels: { confirm: "Delete" } },
    );
    expect(onDelete).not.toHaveBeenCalled();
    await Promise.resolve();
    expect(onDelete).toHaveBeenCalledTimes(1);

    // 2. Archive cancelled -> does NOT run
    const confirmArchive = vi.fn(async () => false);
    const onArchive = vi.fn();
    runWithThreadConfirmation({
      action: "archive",
      title: "Keep me",
      settings: allOn,
      confirm: confirmArchive,
      onConfirmed: onArchive,
    });
    expect(confirmArchive).toHaveBeenCalledWith('Archive thread "Keep me"?', undefined);
    await Promise.resolve();
    expect(onArchive).not.toHaveBeenCalled();

    // 3. Unpin confirmed -> runs
    const confirmUnpin = vi.fn(async () => true);
    const onUnpin = vi.fn();
    runWithThreadConfirmation({
      action: "unpin",
      title: "Pinned item",
      settings: allOn,
      confirm: confirmUnpin,
      onConfirmed: onUnpin,
    });
    expect(confirmUnpin).toHaveBeenCalledWith(
      'Unpin thread "Pinned item"?\nThis will move the thread out of your pinned section.',
      undefined,
    );
    await Promise.resolve();
    expect(onUnpin).toHaveBeenCalledTimes(1);
  });

  it("ignores re-entrant double-triggers while confirmation is in flight or dialog is active, and releases lock on settle/reject", async () => {
    const inFlight = new Set<string>();
    let resolveFirst!: (confirmed: boolean) => void;
    const confirm = vi.fn(
      () =>
        new Promise<boolean>((resolve) => {
          resolveFirst = resolve;
        }),
    );
    const onConfirmed = vi.fn();
    let dialogActive = false;

    // First click opens dialog and holds in-flight lock
    expect(
      runWithThreadConfirmation({
        action: "unpin",
        key: "t-1",
        title: "Pinned item",
        settings: allOn,
        confirm,
        isDialogActive: () => dialogActive,
        inFlight,
        onConfirmed,
      }),
    ).toBe(true);
    expect(confirm).toHaveBeenCalledTimes(1);

    // Rapid second click while pending is ignored (zero duplicate dialogs)
    expect(
      runWithThreadConfirmation({
        action: "unpin",
        key: "t-1",
        title: "Pinned item",
        settings: allOn,
        confirm,
        isDialogActive: () => dialogActive,
        inFlight,
        onConfirmed,
      }),
    ).toBe(false);
    expect(confirm).toHaveBeenCalledTimes(1);

    // Resolve first dialog -> executes once and clears in-flight lock
    resolveFirst(true);
    await Promise.resolve();
    await Promise.resolve();
    expect(onConfirmed).toHaveBeenCalledTimes(1);
    expect(inFlight.size).toBe(0);

    // While dialog is still closing (isDialogActive() === true), another click is ignored
    dialogActive = true;
    expect(
      runWithThreadConfirmation({
        action: "delete",
        key: "t-1",
        title: "Pinned item",
        settings: allOn,
        confirm,
        isDialogActive: () => dialogActive,
        inFlight,
        onConfirmed,
      }),
    ).toBe(false);
    expect(confirm).toHaveBeenCalledTimes(1);

    // Once idle again, a rejecting confirm releases the lock cleanly without unhandled rejection
    dialogActive = false;
    const rejectingConfirm = vi.fn(() => Promise.reject(new Error("dialog aborted")));
    expect(
      runWithThreadConfirmation({
        action: "delete",
        key: "t-1",
        title: "Pinned item",
        settings: allOn,
        confirm: rejectingConfirm,
        isDialogActive: () => false,
        inFlight,
        onConfirmed,
      }),
    ).toBe(true);
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
    expect(inFlight.size).toBe(0);
    expect(onConfirmed).toHaveBeenCalledTimes(1);
  });
});
