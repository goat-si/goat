import { afterEach, describe, expect, it, vi } from "vitest";
import {
  completeConfirmDialogClose,
  confirmWithDialogFallback,
  isConfirmDialogActive,
  readConfirmDialogState,
  requestConfirmDialog,
  resetConfirmDialogForTests,
  respondToConfirmDialog,
  subscribeConfirmDialogHost,
} from "./confirmDialog";
import { resolveConfirmDialogCopy } from "./ConfirmDialogHost";
import { ensureLocalApi } from "../localApi";

afterEach(() => {
  resetConfirmDialogForTests();
  vi.restoreAllMocks();
});

describe("confirmDialog (GOAT 1 port + localApi wiring)", () => {
  it("returns undefined when no themed host is mounted", () => {
    expect(requestConfirmDialog("Delete thread?")).toBeUndefined();
    expect(isConfirmDialogActive()).toBe(false);
    expect(readConfirmDialogState()).toEqual({ status: "idle" });
  });

  it("queues confirmations, resolves confirm/cancel, and transitions through closing", async () => {
    const changes: string[] = [];
    const unsubscribe = subscribeConfirmDialogHost(() => changes.push(readConfirmDialogState().status));

    const first = requestConfirmDialog("Delete thread \"A\"?\nPermanent.", { variant: "destructive" });
    const second = requestConfirmDialog("Second confirm?", { initialFocus: "confirm" });
    expect(first).toBeDefined();
    expect(second).toBeDefined();
    expect(isConfirmDialogActive()).toBe(true);
    expect(readConfirmDialogState()).toEqual({
      status: "confirming",
      message: "Delete thread \"A\"?\nPermanent.",
      variant: "destructive",
      initialFocus: undefined,
    });

    respondToConfirmDialog(true);
    expect(await first).toBe(true);
    expect(readConfirmDialogState().status).toBe("closing");
    expect(isConfirmDialogActive()).toBe(true);

    completeConfirmDialogClose();
    expect(readConfirmDialogState()).toEqual({
      status: "confirming",
      message: "Second confirm?",
      variant: "default",
      initialFocus: "confirm",
    });

    respondToConfirmDialog(false);
    expect(await second).toBe(false);
    completeConfirmDialogClose();
    expect(readConfirmDialogState()).toEqual({ status: "idle" });
    expect(isConfirmDialogActive()).toBe(false);
    expect(changes).toEqual(["confirming", "closing", "confirming", "closing", "idle"]);

    unsubscribe();
  });

  it("cancels pending confirmations when the last mounted host unsubscribes", async () => {
    const unsubscribe = subscribeConfirmDialogHost(() => {});
    const pending = requestConfirmDialog("Still open?");
    expect(pending).toBeDefined();
    unsubscribe();
    expect(await pending).toBe(false);
    expect(readConfirmDialogState()).toEqual({ status: "idle" });
    expect(isConfirmDialogActive()).toBe(false);
  });

  it("routes localApi.dialogs.confirm through the mounted host instead of window.confirm", async () => {
    const unsubscribe = subscribeConfirmDialogHost(() => {});
    const pending = ensureLocalApi().dialogs.confirm("Close terminal?", { variant: "destructive" });
    expect(readConfirmDialogState()).toMatchObject({
      status: "confirming",
      message: "Close terminal?",
      variant: "destructive",
    });
    respondToConfirmDialog(true);
    expect(await pending).toBe(true);
    completeConfirmDialogClose();
    unsubscribe();
  });

  it("falls back to window.confirm when no themed host is mounted", async () => {
    const confirmSpy = vi.fn(() => true);
    const prevWindow = globalThis.window;
    Object.defineProperty(globalThis, "window", {
      value: { confirm: confirmSpy },
      configurable: true,
      writable: true,
    });
    try {
      expect(await confirmWithDialogFallback("Fallback?")).toBe(true);
      expect(confirmSpy).toHaveBeenCalledWith("Fallback?");
    } finally {
      Object.defineProperty(globalThis, "window", {
        value: prevWindow,
        configurable: true,
        writable: true,
      });
    }
  });

  it("splits confirmation copy into title and description", () => {
    expect(resolveConfirmDialogCopy("Delete thread \"X\"?\nThis permanently clears history.")).toEqual({
      title: "Delete thread \"X\"?",
      description: "This permanently clears history.",
    });
    expect(resolveConfirmDialogCopy("Proceed? All unsaved work is lost.")).toEqual({
      title: "Proceed?",
      description: "All unsaved work is lost.",
    });
    expect(resolveConfirmDialogCopy("No question mark")).toEqual({
      title: "Confirm action",
      description: "No question mark",
    });
  });
});
