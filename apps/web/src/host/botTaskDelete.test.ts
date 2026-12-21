import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({ confirm: vi.fn(), toast: vi.fn(), notify: vi.fn() }));
vi.mock("../confirmDialog.ts", () => ({ confirmWithDialogFallback: mocks.confirm }));
vi.mock("../i18n/index.ts", () => ({ webT: (key: string) => key }));
vi.mock("../i18n/hostErrors.ts", () => ({ localizeHostError: (message: string) => message }));
vi.mock("../sidebar/threadDeleteUndoToast.ts", () => ({ showThreadDeletedUndoToast: mocks.toast, notifyDeleteReceiptsChanged: mocks.notify }));

import { deleteBotTask } from "./botTaskDelete.ts";
import type { ThreadCard } from "./wire.ts";

const card = { id: "task-1", title: "Task", status: "failed" } as ThreadCard;
const receipt = { receiptId: "receipt-1", threadId: "task-1" };
function client() {
  return { deleteThread: vi.fn().mockResolvedValue({ ok: true, value: { deleteReceipt: receipt } }), command: vi.fn().mockResolvedValue({ ok: true }), softDeleteReceipts: () => true };
}
beforeEach(() => vi.clearAllMocks());
describe("task deletion", () => {
  it("cancels without deleting", async () => {
    mocks.confirm.mockResolvedValueOnce(false);
    const c = client();
    expect((await deleteBotTask({ client: c as never, card, mode: "permanent" })).status).toBe("cancelled");
    expect(c.deleteThread).not.toHaveBeenCalled();
  });
  it("purges only the confirmed task receipt", async () => {
    mocks.confirm.mockResolvedValueOnce(true);
    const c = client();
    expect((await deleteBotTask({ client: c as never, card, mode: "permanent" })).status).toBe("deleted");
    expect(c.command).toHaveBeenCalledWith({ type: "purge_delete_receipt", receiptId: "receipt-1" });
  });
  it("rejects a different task receipt", async () => {
    mocks.confirm.mockResolvedValueOnce(true);
    const c = client();
    c.deleteThread.mockResolvedValueOnce({ ok: true, value: { deleteReceipt: { ...receipt, threadId: "other" } } });
    expect((await deleteBotTask({ client: c as never, card, mode: "permanent" })).status).toBe("error");
    expect(c.command).not.toHaveBeenCalled();
  });
  it("reports deletion failure without purging", async () => {
    mocks.confirm.mockResolvedValueOnce(true);
    const c = client();
    c.deleteThread.mockResolvedValueOnce({ ok: false, error: { message: "failed" } });
    expect((await deleteBotTask({ client: c as never, card, mode: "permanent" })).status).toBe("error");
    expect(c.command).not.toHaveBeenCalled();
  });
});

describe("task deletion guards", () => {
  it("does not queue a second mode for the same task", async () => {
    let resolve!: (value: boolean) => void;
    mocks.confirm.mockImplementationOnce(() => new Promise<boolean>((r) => { resolve = r; }));
    const c = client();
    const first = deleteBotTask({ client: c as never, card, mode: "recover" });
    expect((await deleteBotTask({ client: c as never, card, mode: "permanent" })).status).toBe("cancelled");
    expect(mocks.confirm).toHaveBeenCalledTimes(1);
    resolve(false);
    expect((await first).status).toBe("cancelled");
  });
  it("never permanently purges a remote task", async () => {
    const c = client();
    const remote = { ...card, machine: { nodeId: "peer", name: "Peer" } } as ThreadCard;
    expect((await deleteBotTask({ client: c as never, card: remote, mode: "permanent" })).status).toBe("error");
    expect(c.deleteThread).not.toHaveBeenCalled();
    expect(c.command).not.toHaveBeenCalled();
  });
  it("requires running work to stop first", async () => {
    const c = client();
    const running = { ...card, status: "running", activeRunId: "run" } as ThreadCard;
    expect((await deleteBotTask({ client: c as never, card: running, mode: "recover" })).status).toBe("stop");
    expect(c.deleteThread).not.toHaveBeenCalled();
  });
});
