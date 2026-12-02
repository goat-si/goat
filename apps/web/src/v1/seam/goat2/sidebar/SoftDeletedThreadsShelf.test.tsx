// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../../../../i18n/index.ts";
import {
  computeRetentionRemaining,
  SoftDeletedThreadsShelf,
  type SoftDeletedThreadReceipt,
  type SoftDeletedThreadsShelfProps,
} from "./SoftDeletedThreadsShelf.tsx";

const NOW_MS = Date.parse("2026-12-02T12:00:00.000Z");

const SAMPLE_RECEIPTS: ReadonlyArray<SoftDeletedThreadReceipt> = [
  {
    receiptId: "rec-1",
    threadId: "thread-7d",
    title: "Refactor fleet adapter",
    projectName: "goat-core",
    deletedAt: "2026-12-02T12:00:00.000Z",
    expiresAt: "2026-12-09T12:00:00.000Z",
  },
  {
    receiptId: "rec-2",
    threadId: "thread-today",
    title: "Quick smoke test",
    projectName: "goat-web",
    deletedAt: "2026-11-26T00:00:00.000Z",
    expiresAt: "2026-12-02T20:00:00.000Z",
  },
  {
    receiptId: "rec-3",
    threadId: "thread-expired",
    title: null,
    deletedAt: "2026-11-20T00:00:00.000Z",
    expiresAt: "2026-11-27T00:00:00.000Z",
  },
];

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

function mountShelf(overrides: Partial<SoftDeletedThreadsShelfProps> = {}) {
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  const onRestore = overrides.onRestore ?? vi.fn();
  const onDeletePermanently = overrides.onDeletePermanently ?? vi.fn();

  const props: SoftDeletedThreadsShelfProps = {
    receipts: SAMPLE_RECEIPTS,
    nowMs: NOW_MS,
    onRestore,
    onDeletePermanently,
    ...overrides,
  };

  act(() => {
    root.render(<SoftDeletedThreadsShelf {...props} />);
  });

  const unmount = () => {
    act(() => {
      root.unmount();
    });
    container.remove();
  };
  cleanups.push(unmount);

  return { container, onRestore, onDeletePermanently, unmount };
}

describe("computeRetentionRemaining", () => {
  it("computes days remaining, < 1 day expiring today, expired, and invalid timestamps cleanly", () => {
    expect(computeRetentionRemaining("2026-12-09T12:00:00.000Z", NOW_MS)).toEqual({ status: "days", days: 7 });
    expect(computeRetentionRemaining("2026-12-03T12:00:00.000Z", NOW_MS)).toEqual({ status: "days", days: 1 });
    expect(computeRetentionRemaining("2026-12-02T20:00:00.000Z", NOW_MS)).toEqual({ status: "expiring_today", days: 0 });
    expect(computeRetentionRemaining("2026-12-02T12:00:00.000Z", NOW_MS)).toEqual({ status: "expired", days: 0 });
    expect(computeRetentionRemaining("not-a-date", NOW_MS)).toEqual({ status: "unknown", days: null });
  });
});

describe("SoftDeletedThreadsShelf", () => {
  it("renders retention countdowns, restores active receipts, and disables restore on expired receipts", () => {
    const onRestore = vi.fn();
    const { container } = mountShelf({ onRestore });

    expect(container.querySelector("[data-soft-deleted-count]")?.textContent).toBe("3");
    expect(container.querySelector('[data-soft-deleted-retention="thread-7d"]')?.textContent).toBe("goat-core · 7 days left");
    expect(container.querySelector('[data-soft-deleted-retention="thread-today"]')?.textContent).toBe("goat-web · < 1 day left");
    expect(container.querySelector('[data-soft-deleted-retention="thread-expired"]')?.textContent).toBe("Expired");
    expect(container.querySelector('[data-soft-deleted-item="thread-expired"]')?.textContent).toContain("Untitled thread");

    const restoreBtn = container.querySelector<HTMLButtonElement>('[data-soft-deleted-restore="thread-7d"]');
    expect(restoreBtn?.getAttribute("aria-label")).toBe("Restore Refactor fleet adapter");
    expect(restoreBtn?.disabled).toBe(false);

    const expiredRestoreBtn = container.querySelector<HTMLButtonElement>('[data-soft-deleted-restore="thread-expired"]');
    expect(expiredRestoreBtn?.disabled).toBe(true);

    act(() => {
      restoreBtn?.click();
    });
    expect(onRestore).toHaveBeenCalledWith("thread-7d");
  });

  it("guards permanent deletion behind a keyboard-accessible two-step confirmation with Cancel and Escape", () => {
    const onDeletePermanently = vi.fn();
    const { container } = mountShelf({ onDeletePermanently });

    // First click opens inline confirmation and does NOT immediately delete.
    act(() => {
      container.querySelector<HTMLButtonElement>('[data-soft-deleted-delete="thread-7d"]')?.click();
    });
    expect(onDeletePermanently).not.toHaveBeenCalled();

    const confirmGroup = container.querySelector<HTMLElement>('[data-soft-deleted-confirm="thread-7d"]');
    expect(confirmGroup).not.toBeNull();
    expect(confirmGroup?.textContent).toContain("Delete permanently?");

    // Escape cancels confirmation cleanly.
    act(() => {
      confirmGroup?.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(container.querySelector('[data-soft-deleted-confirm="thread-7d"]')).toBeNull();
    expect(onDeletePermanently).not.toHaveBeenCalled();

    // Open again and cancel via Cancel button.
    act(() => {
      container.querySelector<HTMLButtonElement>('[data-soft-deleted-delete="thread-7d"]')?.click();
    });
    act(() => {
      container.querySelector<HTMLButtonElement>('[data-soft-deleted-cancel-delete="thread-7d"]')?.click();
    });
    expect(container.querySelector('[data-soft-deleted-confirm="thread-7d"]')).toBeNull();

    // Open again and confirm permanent delete.
    act(() => {
      container.querySelector<HTMLButtonElement>('[data-soft-deleted-delete="thread-7d"]')?.click();
    });
    const confirmBtn = container.querySelector<HTMLButtonElement>('[data-soft-deleted-confirm-delete="thread-7d"]');
    expect(confirmBtn?.getAttribute("aria-label")).toBe("Confirm permanent deletion of Refactor fleet adapter");
    act(() => {
      confirmBtn?.click();
    });
    expect(onDeletePermanently).toHaveBeenCalledWith("thread-7d");
  });

  it("supports collapsible toggle, empty, loading, busy, and error states", () => {
    const { container: emptyContainer } = mountShelf({ receipts: [] });
    expect(emptyContainer.querySelector("[data-soft-deleted-empty]")?.textContent).toContain("No recently deleted threads");
    expect(emptyContainer.querySelector("[data-soft-deleted-empty]")?.textContent).toContain("7 days");

    const toggle = emptyContainer.querySelector<HTMLButtonElement>("[data-soft-deleted-toggle]");
    expect(toggle?.getAttribute("aria-expanded")).toBe("true");
    act(() => {
      toggle?.click();
    });
    expect(toggle?.getAttribute("aria-expanded")).toBe("false");
    expect(emptyContainer.querySelector("[data-soft-deleted-panel]")).toBeNull();

    const { container: loadingContainer } = mountShelf({ receipts: [], loading: true });
    expect(loadingContainer.querySelector('[role="status"][data-soft-deleted-loading]')?.textContent).toContain(
      "Loading deleted threads",
    );

    const { container: busyErrContainer } = mountShelf({
      pendingThreadId: "thread-7d",
      error: "Failed to restore snapshot from disk",
    });
    expect(busyErrContainer.querySelector('[role="alert"][data-soft-deleted-error]')?.textContent).toContain(
      "Failed to restore snapshot from disk",
    );
    const busyRow = busyErrContainer.querySelector<HTMLElement>('[data-soft-deleted-item="thread-7d"]');
    expect(busyRow?.getAttribute("aria-busy")).toBe("true");
    expect(busyRow?.querySelector<HTMLButtonElement>('[data-soft-deleted-restore="thread-7d"]')?.disabled).toBe(true);
    expect(busyRow?.querySelector<HTMLButtonElement>('[data-soft-deleted-restore="thread-7d"]')?.textContent).toBe("Restoring…");
    expect(busyRow?.querySelector<HTMLButtonElement>('[data-soft-deleted-delete="thread-7d"]')?.disabled).toBe(true);
  });

  it("renders Korean translations via webT() without one-sided accent bars", () => {
    setWebLocaleForTest("ko");
    const { container } = mountShelf();
    expect(container.textContent).toContain("최근 삭제됨");
    expect(container.textContent).toContain("7일 남음");
    expect(container.textContent).toContain("1일 미만 남음");
    expect(container.textContent).toContain("만료됨");
    expect(container.textContent).toContain("복원");
    expect(container.innerHTML).not.toContain("border-left:");
  });
});
