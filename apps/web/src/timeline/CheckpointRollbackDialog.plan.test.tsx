// @vitest-environment jsdom
// Part 2-02 §3.1: the rollback dialog previews a checkpoint restore with checkpoint_restore dryRun, warns when the
// restore safety gate refuses, and applies exactly the previewed plan (a stale plan previews again).
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import type { CheckpointRestoreAnswer, CheckpointRestorePlan, CheckpointRestoreRefusal } from "@goat2/contracts-rs";
import { CheckpointRollbackDialog } from "./CheckpointRollbackDialog.tsx";

const { refresh, client } = vi.hoisted(() => ({
  refresh: vi.fn(),
  client: {
    getSnapshot: () => ({ connection: "open", state: { cards: { a: { id: "a" } } } }),
    checkpointRestorePlan: () => true,
    checkpointRestore: vi.fn(),
  },
}));
vi.mock("../host/HostProvider.tsx", () => ({ useOptionalHostClient: () => client }));
vi.mock("../state/checkpointRollback.ts", () => ({ refreshThreadCheckpoints: refresh, formatCheckpointTargetLabel: (turn: number) => `Turn ${turn}` }));
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const plan = (over: Partial<CheckpointRestorePlan> = {}): CheckpointRestorePlan => ({
  checkpointId: "turn:1",
  targetCommit: "a".repeat(40),
  created: [{ path: "src/new.ts" }],
  modified: [{ path: "src/app.ts" }, { path: "logo.png", isBinary: true }],
  deleted: [{ path: "notes.md" }],
  unifiedDiff: "diff --git a/src/app.ts b/src/app.ts\n--- a/src/app.ts\n+++ b/src/app.ts\n@@ -1 +1 @@\n-now\n+then\n",
  dirtyConflicts: ["notes.md"],
  planHash: "1".repeat(64),
  ...over,
});
const planned = (p: CheckpointRestorePlan): CheckpointRestoreAnswer => ({ status: "planned", plan: p });

async function open(onConfirmRestore: (hash?: string) => unknown) {
  refresh.mockReset().mockResolvedValue({ externalEditCount: 0, externalEditPaths: [], truncated: false });
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  await act(async () => {
    root.render(<CheckpointRollbackDialog request={{ threadId: "a", turn: 1, source: "checkpoint-item" }} isWorking={false} busy={false} onClose={() => {}} onConfirmRestore={onConfirmRestore as never} />);
  });
  return { close: async () => { await act(async () => root.unmount()); host.remove(); } };
}

const confirmButton = () => document.querySelector<HTMLButtonElement>("[data-checkpoint-confirm-restore]")!;

it("previews the plan with a dry run, shows the diff on demand and applies exactly that plan", async () => {
  client.checkpointRestore.mockReset().mockResolvedValue(planned(plan()));
  const onConfirm = vi.fn();
  const dialog = await open(onConfirm);
  try {
    expect(client.checkpointRestore).toHaveBeenCalledWith({ threadId: "a", checkpointId: "turn:1", dryRun: true });
    expect(document.querySelector("[data-checkpoint-restore-summary]")?.textContent).toBe("1 new · 2 changed · 1 removed");
    const files = document.querySelector("[data-checkpoint-restore-files]")!.textContent ?? "";
    expect(files).toContain("src/new.ts");
    expect(files).toContain("logo.pngBinary");
    expect(document.querySelector("[data-checkpoint-restore-conflicts]")?.textContent).toBe("1 file edited outside GOAT will be overwritten");
    expect(document.querySelector("[data-checkpoint-restore-diff]")).toBeNull();
    await act(async () => { document.querySelector<HTMLButtonElement>("[data-checkpoint-restore-diff-toggle]")!.click(); });
    expect(document.querySelector("[data-checkpoint-restore-diff]")?.textContent).toContain("+then");
    expect(confirmButton().disabled).toBe(false);
    await act(async () => { confirmButton().click(); });
    expect(onConfirm).toHaveBeenCalledWith("1".repeat(64));
  } finally { await dialog.close(); }
});

it("shows the restore safety gate's refusal and keeps file restore disabled", async () => {
  const restoreBlocked: CheckpointRestoreRefusal = { reason: "notIsolatedWorktree", message: "File restore needs this thread's own isolated worktree.", alternatives: ["transcriptOnlyRewind", "isolatedWorktreeFork"] };
  client.checkpointRestore.mockReset().mockResolvedValue(planned(plan({ restoreBlocked })));
  const dialog = await open(vi.fn());
  try {
    const blocked = document.querySelector("[data-checkpoint-restore-blocked]");
    expect(blocked?.getAttribute("role")).toBe("alert");
    expect(blocked?.textContent).toBe(restoreBlocked.message);
    expect(confirmButton().disabled).toBe(true);
  } finally { await dialog.close(); }
});

it("previews again when the working tree changed since the preview and then applies the fresh plan", async () => {
  client.checkpointRestore.mockReset()
    .mockResolvedValueOnce(planned(plan()))
    .mockResolvedValueOnce(planned(plan({ planHash: "2".repeat(64) })));
  const onConfirm = vi.fn().mockResolvedValueOnce({ stale: true }).mockResolvedValueOnce(undefined);
  const dialog = await open(onConfirm);
  try {
    await act(async () => { confirmButton().click(); });
    expect(client.checkpointRestore).toHaveBeenCalledTimes(2);
    expect(document.querySelector("[data-checkpoint-restore-stale]")?.textContent).toBe("Files changed since the preview. Review the updated plan.");
    await act(async () => { confirmButton().click(); });
    expect(onConfirm).toHaveBeenLastCalledWith("2".repeat(64));
  } finally { await dialog.close(); }
});

it("keeps a blocked plan's restore disabled through a reconnect whose host status comes late", async () => {
  const restoreBlocked: CheckpointRestoreRefusal = { reason: "notIsolatedWorktree", message: "File restore needs this thread's own isolated worktree.", alternatives: ["transcriptOnlyRewind"] };
  client.checkpointRestore.mockReset().mockResolvedValue(planned(plan({ restoreBlocked })));
  const watchers = new Set<() => void>();
  let served: boolean | null = true;
  const live = client as typeof client & { watchHostStatus?: (cb: () => void) => () => void };
  live.watchHostStatus = (cb) => { watchers.add(cb); return () => { watchers.delete(cb); }; };
  const flag = vi.spyOn(client, "checkpointRestorePlan").mockImplementation((() => served) as never);
  const say = (next: boolean | null) => act(async () => { served = next; for (const cb of [...watchers]) cb(); });
  const onConfirm = vi.fn();
  const dialog = await open(onConfirm);
  try {
    expect(confirmButton().disabled).toBe(true);
    await say(null);
    expect(document.querySelector("[data-checkpoint-restore-blocked]")).not.toBeNull();
    expect(confirmButton().disabled).toBe(true);
    await say(true);
    expect(document.querySelector("[data-checkpoint-restore-blocked]")).not.toBeNull();
    expect(confirmButton().disabled).toBe(true);
    // A full card sync can drop the thread's card for a moment.
    const cards = vi.spyOn(client, "getSnapshot").mockReturnValue({ connection: "open", state: { cards: {} } } as never);
    await say(null);
    await say(true);
    expect(document.querySelector("[data-checkpoint-restore-blocked]")).not.toBeNull();
    expect(confirmButton().disabled).toBe(true);
    cards.mockRestore();
    expect(onConfirm).not.toHaveBeenCalled();
  } finally {
    await dialog.close();
    flag.mockRestore();
    delete live.watchHostStatus;
  }
});
