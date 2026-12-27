import { createRoot } from "react-dom/client";
import "../index.css";
import "../lift-entry.css";
import { expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import type { BranchSiblingInfo } from "@goat2/client";
import { BranchSwitcher, RewoundBranchBanner } from "./BranchSwitcher.tsx";
import { UserMessageInlineEditor } from "./UserMessageInlineEditor.tsx";
import { resolveLocalBranchRunId } from "./branchActions.ts";
import { projectGoat2Lines, qualifyHistoryId } from "./projectThread.ts";
import { loadWebLocale, setWebLocaleForTest, t } from "../i18n/index.ts";
import type { LogLine } from "../host/wire.ts";

const { preview, client } = vi.hoisted(() => ({
  preview: vi.fn(),
  client: { getSnapshot: () => ({ connection: "open" }) },
}));

vi.mock("../host/HostProvider.tsx", () => ({
  useOptionalHostClient: () => client,
}));

vi.mock("../state/checkpointPlanRestore.ts", () => ({
  previewCheckpointRestore: preview,
}));

it("switches between sibling branches and disables boundary or busy buttons", async () => {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const onSwitch = vi.fn();
  const info1: BranchSiblingInfo = {
    runId: "r2",
    index: 1,
    total: 2,
    siblings: ["r2", "r3"],
    prevRunId: null,
    nextRunId: "r3",
  };
  const info2: BranchSiblingInfo = {
    runId: "r3",
    index: 2,
    total: 2,
    siblings: ["r2", "r3"],
    prevRunId: "r2",
    nextRunId: null,
  };
  try {
    root.render(<BranchSwitcher info={info1} disabled={false} onSwitch={onSwitch} />);
    await vi.waitFor(() => expect(document.querySelector("[data-branch-counter]")?.textContent).toBe("1 / 2"));
    const prevBtn = document.querySelector<HTMLButtonElement>("[data-branch-prev]")!;
    const nextBtn = document.querySelector<HTMLButtonElement>("[data-branch-next]")!;
    expect(prevBtn.disabled).toBe(true);
    expect(nextBtn.disabled).toBe(false);
    await userEvent.click(nextBtn);
    expect(onSwitch).toHaveBeenCalledWith("r3");

    root.render(<BranchSwitcher info={info2} disabled={false} onSwitch={onSwitch} />);
    await vi.waitFor(() => expect(document.querySelector("[data-branch-counter]")?.textContent).toBe("2 / 2"));
    expect(document.querySelector<HTMLButtonElement>("[data-branch-prev]")?.disabled).toBe(false);
    expect(document.querySelector<HTMLButtonElement>("[data-branch-next]")?.disabled).toBe(true);
    await userEvent.click(document.querySelector<HTMLButtonElement>("[data-branch-prev]")!);
    expect(onSwitch).toHaveBeenCalledWith("r2");

    root.render(<BranchSwitcher info={info2} disabled={true} onSwitch={onSwitch} />);
    await vi.waitFor(() => expect(document.querySelector<HTMLButtonElement>("[data-branch-prev]")?.disabled).toBe(true));
  } finally {
    root.unmount();
    host.remove();
  }
});

it("renders rewound banner and returns to previous branch on click", async () => {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const onReturn = vi.fn();
  try {
    root.render(<RewoundBranchBanner rejoinRunId="r4" disabled={false} onReturn={onReturn} />);
    await vi.waitFor(() => expect(document.querySelector("[data-branch-rewound-banner]")).not.toBeNull());
    await userEvent.click(document.querySelector<HTMLButtonElement>("[data-branch-return-action]")!);
    expect(onReturn).toHaveBeenCalledWith("r4");
  } finally {
    root.unmount();
    host.remove();
  }
});

const plan = {
  checkpointId: "turn:1",
  targetCommit: "abc",
  planHash: "sha256:abc",
  created: [],
  modified: [{ path: "src/app.ts", isBinary: false }],
  deleted: [],
  dirtyConflicts: [],
  unifiedDiff: "",
};

function mountEditor() {
  const host = document.createElement("div");
  host.setAttribute("data-v1", "");
  document.body.append(host);
  const root = createRoot(host);
  const onConfirm = vi.fn().mockResolvedValue({ sent: true });
  const onRestoreFilesOnly = vi.fn().mockResolvedValue(undefined);
  const onCancel = vi.fn();
  const request = { threadId: "t1", targetRunId: "r2", messageId: "u2", messageText: "Original prompt", checkpointTurn: 1 };
  root.render(
    <UserMessageInlineEditor
      request={request}
      isWorking={false}
      busy={false}
      checkpointPending={null}
      onCancel={onCancel}
      onConfirm={onConfirm}
      onRestoreFilesOnly={onRestoreFilesOnly}
    />,
  );
  return {
    host, onConfirm, onRestoreFilesOnly, onCancel,
    dispose: () => { root.unmount(); host.remove(); },
  };
}

it.each(["en", "ko"] as const)("edits inline with opt-in file restore and localized %s copy", async (locale) => {
  preview.mockReset().mockResolvedValue({ status: "ready", plan });
  await loadWebLocale(locale);
  setWebLocaleForTest(locale);
  const { host, onConfirm, dispose } = mountEditor();
  try {
    await vi.waitFor(() => expect(host.querySelector("[data-user-message-editor]")).not.toBeNull());
    const textarea = host.querySelector("textarea")!;
    expect(textarea.getAttribute("aria-label")).toBe(t("editFromHere.editorLabel", undefined, locale));
    expect(textarea.value).toBe("Original prompt");
    expect(host.textContent).toContain(t("rollback.branch.sideEffectsNotice", undefined, locale));
    expect(host.textContent).toContain(t("editFromHere.restoreFilesToggle", undefined, locale));
    expect(host.querySelector("[data-restore-files-only]")?.textContent).toContain(t("editFromHere.restoreFilesOnly", undefined, locale));
    const send = host.querySelector<HTMLButtonElement>("[data-user-message-resend]")!;
    expect(send.textContent).toBe(t("editFromHere.resend", undefined, locale));
    const toggle = host.querySelector<HTMLElement>("[data-restore-files-toggle]")!;
    expect(toggle.getAttribute("aria-checked")).toBe("false");
    expect(preview).not.toHaveBeenCalled();
    await userEvent.clear(textarea);
    expect(send.disabled).toBe(true);
    await userEvent.type(textarea, "Edited branch prompt");
    await userEvent.click(toggle);
    await vi.waitFor(() => expect(preview).toHaveBeenCalledWith(client, "t1", 1));
    expect(toggle.getAttribute("aria-checked")).toBe("true");
    await vi.waitFor(() => expect(host.querySelector("[data-checkpoint-restore-preview]")?.textContent).toContain("src/app.ts"));
    expect(send.disabled).toBe(false);
    expect(send.textContent).toBe(t("editFromHere.restoreAndResend", undefined, locale));
    await userEvent.click(send);
    expect(onConfirm).toHaveBeenCalledWith({
      newText: "Edited branch prompt",
      restoreCheckpointTurn: 1,
      expectedPlanHash: "sha256:abc",
    });
  } finally {
    dispose();
    setWebLocaleForTest(null);
  }
});

it.each(["resend", "files only"])("re-previews a stale plan before retrying %s with the fresh hash", async (action) => {
  preview.mockReset().mockResolvedValueOnce({ status: "ready", plan })
    .mockResolvedValueOnce({ status: "ready", plan: { ...plan, planHash: "sha256:fresh" } });
  const { host, onConfirm, onRestoreFilesOnly, dispose } = mountEditor();
  try {
    const resend = action === "resend";
    const apply = resend ? onConfirm : onRestoreFilesOnly;
    apply.mockResolvedValueOnce({ stale: true });
    await vi.waitFor(() => expect(host.querySelector("[data-restore-files-toggle]")).not.toBeNull());
    await userEvent.click(host.querySelector<HTMLElement>("[data-restore-files-toggle]")!);
    const button = host.querySelector<HTMLButtonElement>(resend ? "[data-user-message-resend]" : "[data-restore-files-only]")!;
    await vi.waitFor(() => expect(button.disabled).toBe(false));
    const restore = host.querySelector<HTMLButtonElement>("[data-restore-files-only]")!;
    const cancel = host.querySelector<HTMLButtonElement>("[data-user-message-cancel]")!;
    const restoreBox = restore.getBoundingClientRect();
    const cancelBox = cancel.getBoundingClientRect();
    expect(restoreBox.right <= cancelBox.left || restoreBox.bottom <= cancelBox.top).toBe(true);
    expect(document.elementFromPoint(restoreBox.x + restoreBox.width / 2, restoreBox.y + restoreBox.height / 2)?.closest("button")).toBe(restore);
    if (!resend) await page.screenshot({ element: host, path: "../../../../.vitest/inline-restore-actions.png" });
    await userEvent.click(button);
    await vi.waitFor(() => expect(host.querySelector("[data-checkpoint-restore-stale]")).not.toBeNull());
    expect(preview).toHaveBeenCalledTimes(2);
    expect(preview).toHaveBeenLastCalledWith(client, "t1", 1);
    expect(apply).toHaveBeenCalledOnce();
    await userEvent.click(button);
    expect(apply.mock.calls).toEqual([plan.planHash, "sha256:fresh"].map((hash) => [
      resend ? { newText: "Original prompt", restoreCheckpointTurn: 1, expectedPlanHash: hash } : hash,
    ]));
    expect(resend ? onRestoreFilesOnly : onConfirm).not.toHaveBeenCalled();
  } finally { dispose(); }
});

it("supports keyboard retry and cancel but blocks both file actions on failed and blocked previews", async () => {
  preview.mockReset().mockResolvedValueOnce({ status: "error", message: "offline" })
    .mockResolvedValueOnce({ status: "ready", plan: { ...plan, restoreBlocked: { reason: "sharedWorkspace", message: "Shared workspace" } } });
  const { host, onConfirm, onRestoreFilesOnly, onCancel, dispose } = mountEditor();
  try {
    await vi.waitFor(() => expect(host.querySelector("[data-restore-files-toggle]")).not.toBeNull());
    await userEvent.click(host.querySelector<HTMLElement>("[data-restore-files-toggle]")!);
    const assertBlocked = () => {
      for (const selector of ["[data-user-message-resend]", "[data-restore-files-only]"]) {
        const button = host.querySelector<HTMLButtonElement>(selector)!;
        expect(button.disabled).toBe(true);
        button.click();
      }
      expect(onConfirm).not.toHaveBeenCalled();
      expect(onRestoreFilesOnly).not.toHaveBeenCalled();
    };
    await vi.waitFor(() => expect(host.querySelector("[data-checkpoint-restore-preview-retry]")).not.toBeNull());
    assertBlocked();
    host.querySelector<HTMLButtonElement>("[data-checkpoint-restore-preview-retry]")!.focus();
    await userEvent.keyboard("{Enter}");
    await vi.waitFor(() => expect(host.querySelector("[data-checkpoint-restore-blocked]")?.textContent).toBe("Shared workspace"));
    expect(preview).toHaveBeenCalledTimes(2);
    assertBlocked();
    host.querySelector<HTMLButtonElement>("[data-user-message-cancel]")!.focus();
    await userEvent.keyboard("{Enter}");
    expect(onCancel).toHaveBeenCalledOnce();
  } finally { dispose(); }
});

it("projects only active-branch items in projectGoat2Lines and exposes sibling metadata", () => {
  const at = "2026-12-16T00:00:00Z";
  const lines: LogLine[] = [
    { v: 1, seq: 1, at, type: "input.accepted", inputId: "in1", from: { kind: "user" }, mode: "steer", text: "Turn 1", clientRequestId: "c1" },
    { v: 1, seq: 2, at, type: "run.started", runId: "r1", inputIds: ["in1"], generation: 1, engineRef: null },
    { v: 1, seq: 3, at, type: "run.finished", runId: "r1", outcome: "completed" },
    { v: 1, seq: 4, at, type: "input.accepted", inputId: "in2", from: { kind: "user" }, mode: "steer", text: "Branch A prompt", clientRequestId: "c2" },
    { v: 1, seq: 5, at, type: "run.started", runId: "r2", inputIds: ["in2"], generation: 1, engineRef: null },
    { v: 1, seq: 6, at, type: "run.finished", runId: "r2", outcome: "completed" },
    { v: 5, seq: 7, at, type: "branch.switched", activeHeadRunId: "r1", previousHeadRunId: "r2", rewoundBeforeRunId: "r2", executionMode: "context_carryover" },
    { v: 1, seq: 8, at, type: "input.accepted", inputId: "in3", from: { kind: "user" }, mode: "steer", text: "Branch B prompt", clientRequestId: "c3" },
    { v: 1, seq: 9, at, type: "run.started", runId: "r3", inputIds: ["in3"], generation: 1, engineRef: null },
    { v: 1, seq: 10, at, type: "run.finished", runId: "r3", outcome: "completed" },
  ];
  const projected = projectGoat2Lines("t1", lines);
  const texts = projected.visibleTurnItems
    .filter((entry) => entry.item.type === "user_message")
    .map((entry) => (entry.item.type === "user_message" ? entry.item.text : ""));
  expect(texts).toEqual(["Turn 1", "Branch B prompt"]);
  expect(projected.branches.hasBranches).toBe(true);
  expect(projected.branches.siblingsByRunId.get("r3")).toEqual({
    runId: "r3",
    index: 2,
    total: 2,
    siblings: ["r2", "r3"],
    prevRunId: "r2",
    nextRunId: null,
  });
});

it("unwraps fork-qualified runIds for current thread and rejects inherited parent rows", () => {
  const composedRuns = new Map([
    [qualifyHistoryId("parent_t", "r_parent"), { sourceThreadId: "parent_t", originalRunId: "r_parent" }],
    [qualifyHistoryId("child_t", "r_child"), { sourceThreadId: "child_t", originalRunId: "r_child" }],
  ]);
  expect(resolveLocalBranchRunId("child_t", qualifyHistoryId("parent_t", "r_parent"), composedRuns)).toBeNull();
  expect(resolveLocalBranchRunId("child_t", qualifyHistoryId("child_t", "r_child"), composedRuns)).toBe("r_child");
  expect(resolveLocalBranchRunId("child_t", "r_plain", null)).toBe("r_plain");
});
