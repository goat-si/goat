// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  showThreadDeletedUndoToast,
  subscribeDeleteReceiptsChanged,
} from "./threadDeleteUndoToast.ts";

const mocked = vi.hoisted(() => ({
  toastAdd: vi.fn((_opts: unknown) => "toast-del-1"),
  toastClose: vi.fn(),
}));

vi.mock("../../../components/ui/toast", () => ({
  toastManager: {
    add: mocked.toastAdd,
    close: mocked.toastClose,
  },
  stackedThreadToast: (input: unknown) => input,
}));

beforeEach(() => {
  mocked.toastAdd.mockClear();
  mocked.toastClose.mockClear();
});

afterEach(() => {
  vi.restoreAllMocks();
});

describe("showThreadDeletedUndoToast", () => {
  it("shows a 5s Undo toast that restores via restore_deleted_thread and notifies listeners", async () => {
    const command = vi.fn().mockResolvedValue({ ok: true, value: { threadId: "t-1" } });
    const onRestored = vi.fn();
    const changed = vi.fn();
    const unsub = subscribeDeleteReceiptsChanged(changed);

    showThreadDeletedUndoToast({
      client: { command },
      receipt: {
        receiptId: "del_undo_1",
        threadId: "t-1",
        title: "Design notes",
        deletedAt: "2026-12-03T06:00:00Z",
        expiresAt: "2026-12-10T06:00:00Z",
      },
      title: "Design notes",
      onRestored,
    });

    expect(mocked.toastAdd).toHaveBeenCalledTimes(1);
    const toastOpts = mocked.toastAdd.mock.calls[0]?.[0] as {
      title: string;
      timeout: number;
      actionProps: { children: string; onClick: () => void };
    };
    expect(toastOpts.title).toBe("Deleted Design notes");
    expect(toastOpts.timeout).toBe(5_000);
    expect(toastOpts.actionProps.children).toBe("Undo");

    // Clicking Undo twice sends restore_deleted_thread only once.
    toastOpts.actionProps.onClick();
    toastOpts.actionProps.onClick();
    await Promise.resolve();
    await Promise.resolve();

    expect(mocked.toastClose).toHaveBeenCalledWith("toast-del-1");
    expect(command).toHaveBeenCalledTimes(1);
    expect(command).toHaveBeenCalledWith({
      type: "restore_deleted_thread",
      receiptId: "del_undo_1",
    });
    expect(onRestored).toHaveBeenCalledWith("t-1");
    expect(changed).toHaveBeenCalledTimes(1);
    unsub();
  });

  it("raises an error toast when restore_deleted_thread fails", async () => {
    const command = vi.fn().mockResolvedValue({
      ok: false,
      error: { message: "Delete receipt has expired." },
    });

    showThreadDeletedUndoToast({
      client: { command },
      receipt: {
        receiptId: "del_expired",
        threadId: "t-2",
        title: "Old thread",
        deletedAt: "2026-11-20T06:00:00Z",
        expiresAt: "2026-11-27T06:00:00Z",
      },
    });

    const toastOpts = mocked.toastAdd.mock.calls[0]?.[0] as {
      actionProps: { onClick: () => void };
    };
    toastOpts.actionProps.onClick();
    await Promise.resolve();
    await Promise.resolve();

    expect(mocked.toastAdd).toHaveBeenCalledTimes(2);
    expect(mocked.toastAdd.mock.calls[1]?.[0]).toMatchObject({
      type: "error",
      title: "Failed to undo delete",
      description: "Delete receipt has expired.",
    });
  });
});
