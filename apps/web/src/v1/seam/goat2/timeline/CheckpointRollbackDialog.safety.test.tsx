// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { CheckpointRollbackDialog } from "./CheckpointRollbackDialog.tsx";

const { refresh, client } = vi.hoisted(() => ({ refresh: vi.fn(), client: { getSnapshot: () => ({ connection: "open" }) } }));
vi.mock("../../../../host/HostProvider.tsx", () => ({ useOptionalHostClient: () => client }));
vi.mock("../../state/checkpointRollback.ts", () => ({ refreshThreadCheckpoints: refresh, formatCheckpointTargetLabel: (turn: number) => `Turn ${turn}` }));
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

it("blocks restoration after a rejected safety check and permits it after a successful retry", async () => {
  refresh.mockReset().mockRejectedValueOnce(new Error("offline"));
  const host = document.createElement("div"); document.body.append(host);
  const root = createRoot(host);
  try {
    await act(async () => { root.render(<CheckpointRollbackDialog request={{ threadId: "a", turn: 1, source: "checkpoint-item", restoreSafety: { externalEditCount: 0, externalEditPaths: [], truncated: false } }} isWorking={false} busy={false} onClose={() => {}} onConfirmRestore={() => {}} />); });
    expect(document.body.textContent).toContain("Couldn't load checkpoints");
    expect(document.querySelector<HTMLButtonElement>("[data-checkpoint-confirm-restore]")?.disabled).toBe(true);
    refresh.mockResolvedValueOnce({ externalEditCount: 1, externalEditPaths: ["src/example.ts"], truncated: false });
    await act(async () => { document.querySelector<HTMLButtonElement>("[data-checkpoint-safety-retry]")!.click(); });
    expect(document.querySelector<HTMLButtonElement>("[data-checkpoint-confirm-restore]")?.disabled).toBe(false);
    expect(document.body.textContent).toContain("1 file edited outside GOAT");
  } finally { await act(async () => root.unmount()); host.remove(); }
});

it("does not let a response from a previous thread authorize the current dialog", async () => {
  let resolveOld!: (value: unknown) => void;
  refresh.mockReset().mockImplementationOnce(() => new Promise((resolve) => { resolveOld = resolve; })).mockRejectedValueOnce(new Error("offline"));
  const host = document.createElement("div"); document.body.append(host);
  const root = createRoot(host);
  const render = (threadId: string) => root.render(<CheckpointRollbackDialog request={{ threadId, turn: 1, source: "checkpoint-item" }} isWorking={false} busy={false} onClose={() => {}} onConfirmRestore={() => {}} />);
  try {
    await act(async () => { render("a"); });
    await act(async () => { render("b"); });
    await act(async () => { resolveOld({ externalEditCount: 0, externalEditPaths: [], truncated: false }); });
    expect(document.body.textContent).toContain("Couldn't load checkpoints");
    expect(document.querySelector<HTMLButtonElement>("[data-checkpoint-confirm-restore]")?.disabled).toBe(true);
  } finally { await act(async () => root.unmount()); host.remove(); }
});
