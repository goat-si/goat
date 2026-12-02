// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { SidebarThreadUndoNotice } from "./SidebarThreadUndoNotice.tsx";
import { clearSidebarUndo, pushSidebarUndo } from "./sidebarUndoStore.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;
let container: HTMLDivElement | null = null;

afterEach(() => {
  if (root) {
    act(() => root?.unmount());
    root = null;
  }
  container?.remove();
  container = null;
  clearSidebarUndo();
  vi.useRealTimers();
});

function mountNotice(): HTMLDivElement {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  act(() => {
    root?.render(<SidebarThreadUndoNotice />);
  });
  return container;
}

describe("SidebarThreadUndoNotice", () => {
  it("renders nothing when no undo action is active", () => {
    const host = mountNotice();
    expect(host.querySelector("[data-sidebar-undo-notice]")).toBeNull();
  });

  it("renders an accessible role=status notice and executes Undo on click", async () => {
    const onUndo = vi.fn();
    const host = mountNotice();

    act(() => {
      pushSidebarUndo({
        kind: "archive",
        summary: "Archived Fix parser",
        onUndo,
        ttlMs: 0,
      });
    });

    const notice = host.querySelector<HTMLElement>('[role="status"][data-sidebar-undo-notice="archive"]');
    expect(notice).not.toBeNull();
    expect(notice?.textContent).toContain("Archived Fix parser");

    const undoButton = Array.from(host.querySelectorAll<HTMLButtonElement>('button[type="button"]')).find(
      (btn) => btn.textContent === "Undo",
    );
    expect(undoButton).toBeDefined();

    await act(async () => {
      undoButton?.click();
    });
    expect(onUndo).toHaveBeenCalledTimes(1);
    expect(host.querySelector("[data-sidebar-undo-notice]")).toBeNull();
  });

  it("dismisses without running Undo and supports auto-dismiss TTL", () => {
    vi.useFakeTimers();
    const onUndo = vi.fn();
    const host = mountNotice();

    act(() => {
      pushSidebarUndo({
        kind: "delete",
        summary: "Deleted Scratch",
        onUndo,
        ttlMs: 0,
      });
    });

    const dismissButton = host.querySelector<HTMLButtonElement>('button[type="button"][aria-label="Dismiss"]');
    expect(dismissButton).not.toBeNull();
    act(() => {
      dismissButton?.click();
    });
    expect(onUndo).not.toHaveBeenCalled();
    expect(host.querySelector("[data-sidebar-undo-notice]")).toBeNull();

    act(() => {
      pushSidebarUndo({
        kind: "hide",
        summary: "Hidden Old thread",
        onUndo,
        ttlMs: 3000,
      });
    });
    expect(host.querySelector('[data-sidebar-undo-notice="hide"]')).not.toBeNull();

    act(() => {
      vi.advanceTimersByTime(3000);
    });
    expect(host.querySelector("[data-sidebar-undo-notice]")).toBeNull();
  });

  it("surfaces undo failure cleanly instead of swallowing it and supports snooze and settle kinds", async () => {
    const failingUndo = vi.fn(async () => {
      throw new Error("host unavailable");
    });
    const host = mountNotice();

    act(() => {
      pushSidebarUndo({
        kind: "snooze",
        summary: "Snoozed Release notes",
        onUndo: failingUndo,
        ttlMs: 0,
      });
    });

    const notice = host.querySelector<HTMLElement>('[data-sidebar-undo-notice="snooze"]');
    expect(notice?.textContent).toContain("Snoozed Release notes");

    const undoButton = Array.from(host.querySelectorAll<HTMLButtonElement>('button[type="button"]')).find(
      (btn) => btn.textContent === "Undo",
    );
    await act(async () => {
      undoButton?.click();
    });
    expect(failingUndo).toHaveBeenCalledTimes(1);
    expect(host.querySelector('[role="alert"]')?.textContent).toContain("host unavailable");

    const dismissButton = host.querySelector<HTMLButtonElement>('button[aria-label="Dismiss"]');
    act(() => {
      dismissButton?.click();
    });
    expect(host.querySelector("[data-sidebar-undo-notice]")).toBeNull();

    act(() => {
      pushSidebarUndo({
        kind: "settle",
        summary: "Settled Backlog triage",
        onUndo: vi.fn(),
        ttlMs: 0,
      });
    });
    expect(host.querySelector('[data-sidebar-undo-notice="settle"]')).not.toBeNull();
  });
});
