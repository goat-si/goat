// @vitest-environment jsdom
import {
  EnvironmentId,
  RunId,
  ThreadId,
  TurnItemId,
  type OrchestrationV2ProjectedTurnItem,
} from "@goat2/contracts";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

const harness = vi.hoisted(() => ({
  turnItemDetailCalls: [] as Array<unknown>,
  checkpointDiffCalls: [] as Array<unknown>,
  turnItemDetailResult: {
    data: null as { readonly item: OrchestrationV2ProjectedTurnItem["item"] } | null,
    isPending: false,
    error: null as string | null,
  },
  checkpointDiffResult: {
    data: null as { readonly diff: string } | null,
    isPending: false,
    error: null as string | null,
  },
  checkpointSummaries: [] as ReadonlyArray<{
    readonly runId: RunId;
    readonly checkpointTurnCount: number;
  }>,
}));

vi.mock("react-native", () => ({
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Pressable: ({ children, onPress }: { children?: ReactNode; onPress?: () => void }) => (
    <button onClick={onPress}>{children}</button>
  ),
}));
vi.mock("@effect/atom-react", () => ({
  useAtomValue: () => harness.checkpointSummaries,
}));
vi.mock("@react-navigation/native", () => ({
  useNavigation: () => ({ navigate: vi.fn() }),
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children, className }: { children?: ReactNode; className?: string }) => (
    <span className={className}>{children}</span>
  ),
}));
vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: () => null,
}));
vi.mock("../../state/queries", () => ({
  useTurnItemDetail: (target: unknown) => {
    harness.turnItemDetailCalls.push(target);
    return harness.turnItemDetailResult;
  },
  useCheckpointDiff: (target: unknown) => {
    harness.checkpointDiffCalls.push(target);
    return harness.checkpointDiffResult;
  },
}));
vi.mock("../../state/threads", () => ({
  environmentThreadDetails: {
    checkpointSummariesAtom: () => "checkpoints",
  },
}));
vi.mock("../../state/use-selected-thread-worktree", () => ({
  useSelectedThreadWorktree: () => ({ selectedThreadCwd: "/repo" }),
}));
vi.mock("../diffs/nativeReviewDiffSurface", () => ({
  resolveNativeReviewDiffView: () => null,
}));
vi.mock("../review/useNativeReviewDiffBridge", () => ({
  useNativeReviewDiffBridge: () => ({
    rowsJson: "[]",
    themeJson: "{}",
    styleJson: "{}",
    tokensPatchJson: "[]",
    tokensResetKey: "0",
    onDebug: vi.fn(),
  }),
}));
vi.mock("../settings/appearance/useAppearanceCodeSurface", () => ({
  useAppearanceCodeSurface: () => ({
    nativeReviewDiffStyle: { rowHeight: 20 },
    codeWordBreak: "normal",
  }),
}));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({ themeAppearance: "dark" }),
}));
vi.mock("../pull-requests/PullRequestPresentation", () => ({
  PullRequestDiffStats: () => null,
}));
vi.mock("./CopyTextButton", () => ({
  CopyTextButton: () => null,
}));

import { FileChangeInlineDiff } from "./FileChangeInlineDiff";

const ENV_ID = EnvironmentId.make("env-1");
const THREAD_ID = ThreadId.make("thread-1");
const RUN_ID = RunId.make("run-1");

const SAMPLE_PATCH = [
  "diff --git a/src/app.ts b/src/app.ts",
  "--- a/src/app.ts",
  "+++ b/src/app.ts",
  "@@ -1,1 +1,1 @@",
  "-const a = 1;",
  "+const a = 2;",
].join("\n");

function makeFileChangeRow(
  overrides: Partial<Extract<OrchestrationV2ProjectedTurnItem["item"], { type: "file_change" }>>,
): OrchestrationV2ProjectedTurnItem {
  return {
    sourceThreadId: THREAD_ID,
    sourceItemId: TurnItemId.make("item-1"),
    item: {
      id: TurnItemId.make("item-1"),
      runId: RUN_ID,
      type: "file_change",
      status: "running",
      createdAt: "2026-12-01T00:00:00.000Z",
      updatedAt: "2026-12-01T00:00:00.000Z",
      fileName: "src/app.ts",
      changes: [{ operation: "modify", path: "src/app.ts" }],
      ...overrides,
    },
  } as unknown as OrchestrationV2ProjectedTurnItem;
}

async function renderDiff(row: OrchestrationV2ProjectedTurnItem) {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  harness.turnItemDetailCalls = [];
  harness.checkpointDiffCalls = [];
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () =>
    root.render(<FileChangeInlineDiff environmentId={ENV_ID} row={row} />),
  );
  return {
    container,
    text: container.textContent ?? "",
    unmount: () => act(async () => root.unmount()),
  };
}

describe("FileChangeInlineDiff", () => {
  it("renders an inline item.patch immediately without calling useTurnItemDetail or checkpoint diff", async () => {
    harness.checkpointSummaries = [];
    const view = await renderDiff(makeFileChangeRow({ patch: SAMPLE_PATCH }));
    try {
      expect(view.text).toContain("src/app.ts");
      expect(view.text).toContain("+const a = 2;");
      expect(harness.turnItemDetailCalls).toEqual([null]);
      expect(harness.checkpointDiffCalls[0]).toMatchObject({ environmentId: null, threadId: null });
      const diffSpan = [...view.container.querySelectorAll("span")].find((el) =>
        el.textContent?.includes("+const a = 2;"),
      );
      expect(diffSpan?.className).toContain("text-xs");
      expect(diffSpan?.className).not.toContain("text-2xs");
    } finally {
      await view.unmount();
    }
  });

  it("renders a mid-turn inline item.diffStr when patchOmitted is not set", async () => {
    harness.checkpointSummaries = [];
    const view = await renderDiff(makeFileChangeRow({ diffStr: "@@ -1 +1 @@\n-old\n+new" }));
    try {
      expect(view.text).toContain("src/app.ts");
      expect(view.text).toContain("+new");
      expect(harness.turnItemDetailCalls).toEqual([null]);
      const rawDiffSpan = [...view.container.querySelectorAll("span")].find((el) =>
        el.textContent?.includes("+new"),
      );
      expect(rawDiffSpan?.className).toContain("text-xs");
      expect(rawDiffSpan?.className).not.toContain("text-2xs");
    } finally {
      await view.unmount();
    }
  });

  it("fetches turn item detail when patchOmitted is true and no inline patch is present", async () => {
    harness.checkpointSummaries = [];
    harness.turnItemDetailResult = {
      data: { item: makeFileChangeRow({ patch: SAMPLE_PATCH }).item },
      isPending: false,
      error: null,
    };
    const view = await renderDiff(makeFileChangeRow({ patchOmitted: true }));
    try {
      expect(harness.turnItemDetailCalls[0]).not.toBeNull();
      expect(view.text).toContain("+const a = 2;");
    } finally {
      await view.unmount();
    }
  });

  it("falls back to checkpoint diff when neither inline patch nor patchOmitted is present", async () => {
    harness.checkpointSummaries = [{ runId: RUN_ID, checkpointTurnCount: 1 }];
    harness.checkpointDiffResult = {
      data: { diff: SAMPLE_PATCH },
      isPending: false,
      error: null,
    };
    const view = await renderDiff(makeFileChangeRow({}));
    try {
      expect(harness.turnItemDetailCalls).toEqual([null]);
      expect(harness.checkpointDiffCalls[0]).toMatchObject({
        environmentId: ENV_ID,
        threadId: THREAD_ID,
      });
      expect(view.text).toContain("+const a = 2;");
    } finally {
      await view.unmount();
    }
  });
});
