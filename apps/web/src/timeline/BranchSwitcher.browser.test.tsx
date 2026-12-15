import { createRoot } from "react-dom/client";
import "../index.css";
import "../lift-entry.css";
import { expect, it, vi } from "vitest";
import { userEvent } from "vitest/browser";
import type { BranchSiblingInfo } from "@goat2/client";
import { BranchSwitcher, RewoundBranchBanner } from "./BranchSwitcher.tsx";
import { RewindBranchDialog } from "./RewindBranchDialog.tsx";
import { projectGoat2Lines } from "./projectThread.ts";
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

it("edits prompt, toggles Conversation + local files preview, and renders EN/KO copy", async () => {
  preview.mockReset().mockResolvedValue({
    status: "ready",
    plan: {
      checkpointId: "turn:1",
      planHash: "sha256:abc",
      created: [],
      modified: [{ path: "src/app.ts", binary: false }],
      deleted: [],
      dirtyConflicts: [],
      unifiedDiff: "",
      diffTruncated: false,
      restoreBlocked: null,
    },
  });
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const onConfirm = vi.fn();
  const request = {
    threadId: "t1",
    targetRunId: "r2",
    messageText: "Original prompt",
    checkpointTurn: 1,
  };
  try {
    for (const locale of ["en", "ko"] as const) {
      await loadWebLocale(locale);
      setWebLocaleForTest(locale);
      root.render(
        <RewindBranchDialog
          request={request}
          isWorking={false}
          busy={false}
          onClose={() => {}}
          onConfirm={onConfirm}
        />,
      );
      await vi.waitFor(() => expect(document.querySelector("[data-rewind-branch-dialog]")).not.toBeNull());
      const dialog = document.querySelector<HTMLElement>("[data-rewind-branch-dialog]")!;
      expect(dialog.textContent).toContain(t("rollback.branch.dialogTitle", undefined, locale));
      expect(dialog.textContent).toContain(t("rollback.branch.sideEffectsNotice", undefined, locale));
    }
    await loadWebLocale("en");
    setWebLocaleForTest("en");
    root.render(
      <RewindBranchDialog
        request={request}
        isWorking={false}
        busy={false}
        onClose={() => {}}
        onConfirm={onConfirm}
      />,
    );
    await vi.waitFor(() => expect(document.querySelector<HTMLTextAreaElement>("[data-rewind-branch-input]")?.value).toBe("Original prompt"));
    const textarea = document.querySelector<HTMLTextAreaElement>("[data-rewind-branch-input]")!;
    await userEvent.clear(textarea);
    await userEvent.type(textarea, "Edited branch prompt");
    await userEvent.click(document.querySelector<HTMLButtonElement>('[data-rewind-mode="conversation_and_files"]')!);
    await vi.waitFor(() => expect(preview).toHaveBeenCalledWith(client, "t1", 1));
    await vi.waitFor(() => expect(document.querySelector<HTMLButtonElement>("[data-rewind-branch-send]")?.disabled).toBe(false));
    await userEvent.click(document.querySelector<HTMLButtonElement>("[data-rewind-branch-send]")!);
    expect(onConfirm).toHaveBeenCalledWith({
      newText: "Edited branch prompt",
      restoreCheckpointTurn: 1,
      expectedPlanHash: "sha256:abc",
    });
  } finally {
    root.unmount();
    host.remove();
  }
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
