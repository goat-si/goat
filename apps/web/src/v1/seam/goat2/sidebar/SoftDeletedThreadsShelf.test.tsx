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
  it("renders retention countdowns, restores by receiptId, and disables restore on expired receipts", () => {
    const onRestore = vi.fn();
    const { container } = mountShelf({ onRestore });

    expect(container.querySelector("[data-soft-deleted-count]")?.textContent).toBe("3");
    expect(container.querySelector('[data-soft-deleted-retention="rec-1"]')?.textContent).toBe("goat-core · 7 days left");
    expect(container.querySelector('[data-soft-deleted-retention="rec-2"]')?.textContent).toBe("goat-web · < 1 day left");
    expect(container.querySelector('[data-soft-deleted-retention="rec-3"]')?.textContent).toBe("Expired");
    expect(container.querySelector('[data-soft-deleted-item="rec-3"]')?.textContent).toContain("Untitled thread");

    const restoreBtn = container.querySelector<HTMLButtonElement>('[data-soft-deleted-restore="rec-1"]');
    expect(restoreBtn?.getAttribute("aria-label")).toBe("Restore Refactor fleet adapter");
    expect(restoreBtn?.disabled).toBe(false);

    const expiredRestoreBtn = container.querySelector<HTMLButtonElement>('[data-soft-deleted-restore="rec-3"]');
    expect(expiredRestoreBtn?.disabled).toBe(true);

    act(() => {
      restoreBtn?.click();
    });
    expect(onRestore).toHaveBeenCalledWith("rec-1");
  });

  it("guards permanent deletion behind a keyboard-accessible two-step confirmation with focus management, Cancel, and Escape", async () => {
    const onDeletePermanently = vi.fn();
    const { container } = mountShelf({ onDeletePermanently });

    // First click opens inline confirmation, moves focus to Cancel button, and does NOT delete.
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-soft-deleted-delete="rec-1"]')?.click();
      await Promise.resolve();
    });
    expect(onDeletePermanently).not.toHaveBeenCalled();

    const confirmGroup = container.querySelector<HTMLElement>('[data-soft-deleted-confirm="rec-1"]');
    expect(confirmGroup).not.toBeNull();
    expect(confirmGroup?.textContent).toContain("Delete permanently?");
    const cancelBtn = container.querySelector<HTMLButtonElement>('[data-soft-deleted-cancel-delete="rec-1"]');
    expect(document.activeElement).toBe(cancelBtn);

    // Escape cancels confirmation cleanly and restores focus to Delete button.
    await act(async () => {
      cancelBtn?.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
      await Promise.resolve();
    });
    expect(container.querySelector('[data-soft-deleted-confirm="rec-1"]')).toBeNull();
    expect(document.activeElement).toBe(
      container.querySelector<HTMLButtonElement>('[data-soft-deleted-delete="rec-1"]'),
    );
    expect(onDeletePermanently).not.toHaveBeenCalled();

    // Open again and cancel via Cancel button.
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-soft-deleted-delete="rec-1"]')?.click();
      await Promise.resolve();
    });
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-soft-deleted-cancel-delete="rec-1"]')?.click();
      await Promise.resolve();
    });
    expect(container.querySelector('[data-soft-deleted-confirm="rec-1"]')).toBeNull();

    // Open again and confirm permanent delete with receiptId.
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-soft-deleted-delete="rec-1"]')?.click();
      await Promise.resolve();
    });
    const confirmBtn = container.querySelector<HTMLButtonElement>('[data-soft-deleted-confirm-delete="rec-1"]');
    expect(confirmBtn?.getAttribute("aria-label")).toBe("Confirm permanent deletion of Refactor fleet adapter");
    act(() => {
      confirmBtn?.click();
    });
    expect(onDeletePermanently).toHaveBeenCalledWith("rec-1");
  });

  it("supports collapsible toggle, empty, loading, restore/delete busy labels, and error Retry/Dismiss", () => {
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

    const onRetry = vi.fn();
    const onDismissError = vi.fn();
    const { container: busyErrContainer } = mountShelf({
      pendingReceiptId: "rec-1",
      pendingAction: "restore",
      error: "Failed to restore snapshot from disk",
      onRetry,
      onDismissError,
    });
    expect(busyErrContainer.querySelector('[role="alert"][data-soft-deleted-error]')?.textContent).toContain(
      "Failed to restore snapshot from disk",
    );
    act(() => {
      busyErrContainer.querySelector<HTMLButtonElement>("[data-soft-deleted-retry]")?.click();
      busyErrContainer.querySelector<HTMLButtonElement>("[data-soft-deleted-dismiss-error]")?.click();
    });
    expect(onRetry).toHaveBeenCalledTimes(1);
    expect(onDismissError).toHaveBeenCalledTimes(1);

    const busyRow = busyErrContainer.querySelector<HTMLElement>('[data-soft-deleted-item="rec-1"]');
    expect(busyRow?.getAttribute("aria-busy")).toBe("true");
    expect(busyRow?.querySelector<HTMLButtonElement>('[data-soft-deleted-restore="rec-1"]')?.disabled).toBe(true);
    expect(busyRow?.querySelector<HTMLButtonElement>('[data-soft-deleted-restore="rec-1"]')?.textContent).toBe("Restoring…");
    expect(busyRow?.querySelector<HTMLButtonElement>('[data-soft-deleted-delete="rec-1"]')?.disabled).toBe(true);

    // Deleting busy action displays "Deleting…" on Delete button, not "Restoring…".
    const { container: deletingContainer } = mountShelf({
      pendingReceiptId: "rec-2",
      pendingAction: "delete",
    });
    expect(deletingContainer.querySelector<HTMLButtonElement>('[data-soft-deleted-restore="rec-2"]')?.textContent).toBe("Restore");
    expect(deletingContainer.querySelector<HTMLButtonElement>('[data-soft-deleted-delete="rec-2"]')?.textContent).toBe("Deleting…");
  });

  it("renders Korean translations via webT() without one-sided accent bars or sub-12px font sizes", () => {
    setWebLocaleForTest("ko");
    const { container } = mountShelf();
    expect(container.textContent).toContain("최근 삭제됨");
    expect(container.textContent).toContain("7일 남음");
    expect(container.textContent).toContain("1일 미만 남음");
    expect(container.textContent).toContain("만료됨");
    expect(container.textContent).toContain("복원");
    expect(container.innerHTML).not.toContain("border-left:");
    expect(container.innerHTML).not.toContain("font-size: 11px");
    expect(container.innerHTML).not.toContain("#2F6FED");
  });
});
