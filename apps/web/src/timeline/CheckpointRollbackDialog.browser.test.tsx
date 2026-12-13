import { createRoot } from "react-dom/client";
import "../index.css";
import "../lift-entry.css";
import { expect, it, vi } from "vitest";
import { userEvent } from "vitest/browser";
import { CheckpointRollbackDialog } from "./CheckpointRollbackDialog.tsx";
import { EditFromHereMenu } from "./EditFromHereMenu.tsx";
import { loadWebLocale, setWebLocaleForTest, t } from "../i18n/index.ts";

const { refresh, client } = vi.hoisted(() => ({ refresh: vi.fn(), client: { getSnapshot: () => ({ connection: "open" }) } }));
vi.mock("../host/HostProvider.tsx", () => ({
  useOptionalHostClient: () => client,
}));
vi.mock("../state/checkpointRollback.ts", () => ({
  refreshThreadCheckpoints: refresh,
  formatCheckpointTargetLabel: (turn: number) => `Turn ${turn}`,
}));

it("blocks stale safety on failure, retries, and ignores a response from a previous scope", async () => {
  let resolveOld!: (value: unknown) => void;
  refresh.mockReset();
  refresh.mockRejectedValueOnce(new Error("offline"));
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const request = { threadId: "a", turn: 1, source: "checkpoint-item" as const, restoreSafety: { externalEditCount: 0, externalEditPaths: [], truncated: false } };
  const render = (threadId: string) => root.render(<CheckpointRollbackDialog request={{ ...request, threadId }} isWorking={false} busy={false} onClose={() => {}} onConfirmRestore={() => {}} />);
  try {
    render("a");
    await vi.waitFor(() => expect(document.body.textContent).toContain("Couldn't load checkpoints"));
    expect(document.querySelector<HTMLButtonElement>("[data-checkpoint-confirm-restore]")?.disabled).toBe(true);
    refresh.mockImplementationOnce(() => new Promise((resolve) => { resolveOld = resolve; }));
    await userEvent.click(document.querySelector<HTMLButtonElement>("[data-checkpoint-safety-retry]")!);
    refresh.mockRejectedValueOnce(new Error("offline"));
    render("b");
    await vi.waitFor(() => expect(refresh).toHaveBeenCalledTimes(3));
    resolveOld({ externalEditCount: 0, externalEditPaths: [], truncated: false });
    await vi.waitFor(() => expect(document.body.textContent).toContain("Couldn't load checkpoints"));
    expect(document.querySelector<HTMLButtonElement>("[data-checkpoint-confirm-restore]")?.disabled).toBe(true);
    refresh.mockResolvedValueOnce({ externalEditCount: 1, externalEditPaths: ["src/example.ts"], truncated: false });
    await userEvent.click(document.querySelector<HTMLButtonElement>("[data-checkpoint-safety-retry]")!);
    await vi.waitFor(() => expect(document.querySelector<HTMLButtonElement>("[data-checkpoint-confirm-restore]")?.disabled).toBe(false));
    expect(document.body.textContent).toContain("1 file edited outside GOAT");
  } finally { root.unmount(); host.remove(); }
});

it("keeps destructive menu actions inert while copy and retry remain keyboard accessible", async () => {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const fork = vi.fn(), restore = vi.fn(), copy = vi.fn(), retry = vi.fn();
  const state = { request: { threadId: "a", turn: 1, source: "user-message" as const }, anchor: { x: 20, y: 20 }, canFork: true };
  const render = (checkpointPending: "checking" | "error") => root.render(<EditFromHereMenu state={state} busy={false} checkpointPending={checkpointPending} onForkAndEdit={fork} onRestoreFiles={restore} onCopyPrompt={copy} onRetry={retry} onClose={() => {}} />);
  try {
    render("checking");
    await vi.waitFor(() => expect(document.querySelector('[data-edit-from-here-option="copy"]')).not.toBeNull());
    const forkButton = document.querySelector<HTMLButtonElement>('[data-edit-from-here-option="fork"]')!;
    const restoreButton = document.querySelector<HTMLButtonElement>('[data-edit-from-here-option="restore"]')!;
    const revertButton = document.querySelector<HTMLButtonElement>('[data-edit-from-here-option="revert"]')!;
    expect(revertButton.getAttribute("aria-disabled")).toBe("true");
    await userEvent.click(revertButton, { force: true });
    expect(forkButton.getAttribute("aria-disabled")).toBe("true");
    expect(restoreButton.getAttribute("aria-disabled")).toBe("true");
    await userEvent.click(forkButton, { force: true });
    await userEvent.click(restoreButton, { force: true });
    expect(fork).not.toHaveBeenCalled();
    expect(restore).not.toHaveBeenCalled();
    render("error");
    await vi.waitFor(() => expect(document.body.textContent).toContain("Couldn't load checkpoints"));
    const retryButton = [...document.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')].find((button) => button.textContent === "Retry")!;
    retryButton.focus();
    await userEvent.keyboard("{Enter}");
    expect(retry).toHaveBeenCalledOnce();
    const copyButton = document.querySelector<HTMLButtonElement>('[data-edit-from-here-option="copy"]')!;
    copyButton.focus();
    await userEvent.keyboard("{Enter}");
    expect(copy).toHaveBeenCalledOnce();
  } finally { root.unmount(); host.remove(); }
});

it("renders localized dialog details at no less than 12px in English and Korean", async () => {
  refresh.mockReset().mockResolvedValue({ externalEditCount: 2, externalEditPaths: ["src/example.ts"], truncated: true });
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const request = { threadId: "a", turn: 1, source: "user-message" as const, messageText: "hello", filesSummary: { count: 2, additions: 3, deletions: 1 } };
  try {
    for (const locale of ["en", "ko"] as const) {
      await loadWebLocale(locale);
      setWebLocaleForTest(locale);
      root.render(<CheckpointRollbackDialog request={request} isWorking={false} busy={false} onClose={() => {}} onConfirmRestore={() => {}} onCopyToComposerOnly={() => {}} onInspectDiff={() => {}} />);
      await vi.waitFor(() => expect(document.querySelector('[data-checkpoint-external-edits-toggle]')).not.toBeNull());
      const dialog = document.querySelector<HTMLElement>('[data-checkpoint-rollback-dialog]')!;
      expect(dialog.textContent).toContain(t("rollback.dialog.titleTurn", { turn: 1 }, locale));
      expect(dialog.textContent).toContain(t("rollback.dialog.description", undefined, locale));
      expect(dialog.textContent).toContain(t("rollback.dialog.filePlural", { count: 2 }, locale));
      expect(dialog.textContent).toContain(t("rollback.dialog.copyOnly", undefined, locale));
      expect(dialog.textContent).toContain(t("rollback.dialog.restoreEdit", undefined, locale));
      const toggle = dialog.querySelector<HTMLButtonElement>('[data-checkpoint-external-edits-toggle]')!;
      if (toggle.getAttribute("aria-expanded") !== "true") await userEvent.click(toggle);
      expect(dialog.textContent).toContain(t("rollback.externalEdits.more", { count: 1 }, locale));
      for (const element of dialog.querySelectorAll<HTMLElement>("*")) {
        if (element.childNodes.length && element.textContent?.trim()) expect(parseFloat(getComputedStyle(element).fontSize)).toBeGreaterThanOrEqual(12);
      }
    }
  } finally { root.unmount(); host.remove(); setWebLocaleForTest(null); }
});
