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
    const deletePrompt = threadConfirmationPrompt("delete", "Auth fix");
    expect(deletePrompt).toEqual({
      message: 'Delete thread "Auth fix"?\nYou can restore it from Recently deleted in Settings for 7 days.',
      variant: "destructive",
    });
    expect(deletePrompt.message.toLowerCase()).not.toContain("permanent");
    expect(threadConfirmationPrompt("archive", "   ").message).toBe('Archive thread "this thread"?');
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
      onConfirmed: onDelete,
    });
    expect(confirmDelete).toHaveBeenCalledWith(
      'Delete thread "Old thread"?\nYou can restore it from Recently deleted in Settings for 7 days.',
      { variant: "destructive" },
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
