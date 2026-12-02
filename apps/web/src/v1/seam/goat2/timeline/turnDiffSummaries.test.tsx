// @vitest-environment jsdom
import { createElement, act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { EnvironmentId, RunId, ThreadId } from "@goat/contracts";
import { scopeThreadRef } from "@goat/client-runtime/environment";
import { item as makeItem, line as makeLine } from "../../../../host/fakeHost.ts";
import type { LogLine } from "../../../../host/wire.ts";
import { projectGoat2Lines } from "./projectThread.ts";
import { deriveTurnDiffSummaries } from "./turnDiffSummaries.ts";
import { ChangedFilesCard } from "../../components/chat/ChangedFilesTree.tsx";
import {
  FileChangeInlineDiff,
  InlineDiffErrorBoundary,
  PlainUnifiedPatch,
} from "../../components/chat/FileChangeInlineDiff.tsx";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import type { HostClient } from "../../../../host/client.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.body.innerHTML = "";
});

function render(node: ReturnType<typeof createElement>) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(node));
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return host;
}

describe("turnDiffSummaries & ChangedFilesCard", () => {
  it("derives TurnDiffSummary entries per run from completed file_change items", () => {
    const t0 = "2026-11-30T00:00:00.000Z";
    const t1 = "2026-11-30T00:00:05.000Z";
    const lines: LogLine[] = [
      makeLine(1, t0, { type: "run.started", runId: "r-1", inputIds: [], generation: 1, engineRef: null }),
      makeLine(2, t0, {
        type: "item.completed",
        runId: "r-1",
        engineLocator: null,
        item: makeItem("t-1", "r-1", "fc-1", t0, {
          type: "file_change",
          fileName: "/repo/src/app.ts",
          additions: 12,
          deletions: 3,
        }),
      }),
      makeLine(3, t1, {
        type: "item.completed",
        runId: "r-1",
        engineLocator: null,
        item: makeItem("t-1", "r-1", "msg-1", t1, {
          type: "assistant_message",
          messageId: "msg-1",
          text: "Updated app.ts",
          streaming: false,
        }),
      }),
      makeLine(4, t1, { type: "run.finished", runId: "r-1", outcome: "completed" }),
    ];

    const projected = projectGoat2Lines("t-1", lines);
    expect(projected.undecodable).toEqual([]);
    const summaries = deriveTurnDiffSummaries(projected.visibleTurnItems, projected.runs, "/repo");
    expect(summaries).toHaveLength(1);
    expect(summaries[0]!.runId).toBe("r-1");
    expect(summaries[0]!.assistantMessageId).toBe("msg-1");
    expect(summaries[0]!.files).toEqual([
      { path: "src/app.ts", kind: "modified", additions: 12, deletions: 3 },
    ]);
    expect(summaries[0]!.filesTotal).toEqual({ count: 1, additions: 12, deletions: 3 });
  });

  it("ChangedFilesCard lists changed files and triggers onOpenTurnDiff on click", () => {
    const onOpenTurnDiff = vi.fn();
    const host = render(
      createElement(ChangedFilesCard, {
        runId: RunId.make("r-1"),
        files: [
          { path: "src/app.ts", kind: "modified", additions: 12, deletions: 3 },
          { path: "README.md", kind: "modified", additions: 2, deletions: 0 },
        ],
        totals: { count: 2, additions: 14, deletions: 3 },
        allDirectoriesExpanded: true,
        resolvedTheme: "light",
        onToggleAllDirectories: vi.fn(),
        onOpenTurnDiff,
      }),
    );

    expect(host.textContent).toContain("2 changed files");
    const fileBtn = host.querySelector<HTMLButtonElement>('[data-changed-file-row="src/app.ts"]');
    expect(fileBtn).not.toBeNull();
    act(() => fileBtn!.click());
    expect(onOpenTurnDiff).toHaveBeenCalledWith("r-1", "src/app.ts");

    const openAll = host.querySelector<HTMLButtonElement>('[data-open-turn-diff="r-1"]');
    act(() => openAll!.click());
    expect(onOpenTurnDiff).toHaveBeenCalledTimes(2);
  });

  it("FileChangeInlineDiff loads host vcs_diff/vcs_patch fallback and calls onOpenTurnDiff", async () => {
    const onOpenTurnDiff = vi.fn();
    const vcsDiff = vi.fn(async () => ({
      scope: "turn" as const,
      state: "ready" as const,
      from: "aaa",
      to: "bbb",
      files: [{ path: "src/app.ts", additions: 1, deletions: 1 }],
      turns: [],
    }));
    const vcsPatch = vi.fn(async () => ({
      patch: "diff --git a/src/app.ts b/src/app.ts\n--- a/src/app.ts\n+++ b/src/app.ts\n@@ -1 +1 @@\n-old\n+new\n",
      truncated: false,
    }));
    const fakeClient = { vcsDiff, vcsPatch, setDocumentHidden: () => {} } as unknown as HostClient;

    const t0 = "2026-11-30T00:00:00.000Z";
    const lines: LogLine[] = [
      makeLine(1, t0, { type: "run.started", runId: "r-1", inputIds: [], generation: 1, engineRef: null }),
      makeLine(2, t0, {
        type: "item.completed",
        runId: "r-1",
        engineLocator: null,
        item: makeItem("t-1", "r-1", "fc-1", t0, {
          type: "file_change",
          fileName: "src/app.ts",
          additions: 1,
          deletions: 1,
        }),
      }),
    ];
    const projected = projectGoat2Lines("t-1", lines);
    expect(projected.undecodable).toEqual([]);
    const projectedItem = projected.visibleTurnItems[0]!;
    const threadRef = scopeThreadRef(EnvironmentId.make("goat2-local"), ThreadId.make("t-1"));

    const host = render(
      <HostProvider value={{ client: fakeClient, now: () => new Date(), desktop: false, build: null }}>
        <FileChangeInlineDiff
          threadRef={threadRef}
          projectedItem={projectedItem}
          runId={RunId.make("r-1")}
          workspaceRoot="/repo"
          resolvedTheme="light"
          onOpenTurnDiff={onOpenTurnDiff}
        />
      </HostProvider>,
    );

    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(vcsDiff).toHaveBeenCalledWith({
      threadId: "t-1",
      scope: "turn",
      runId: "r-1",
      ignoreWhitespace: expect.any(Boolean),
    });
    expect(vcsPatch).toHaveBeenCalledWith({
      threadId: "t-1",
      from: "aaa",
      to: "bbb",
      paths: ["src/app.ts"],
      ignoreWhitespace: expect.any(Boolean),
    });

    const card = host.querySelector('[data-file-change-inline-diff="src/app.ts"]');
    expect(card).not.toBeNull();
    const openBtn = [...host.querySelectorAll("button")].find((b) => b.textContent?.includes("Open diff"));
    expect(openBtn).toBeDefined();
    act(() => openBtn!.click());
    expect(onOpenTurnDiff).toHaveBeenCalledWith("r-1", "src/app.ts", undefined);
  });

  it("ChangedFilesCard collapses folders when clicking Collapse all even when groups.length <= 3", () => {
    const onToggleAll = vi.fn();
    const host = render(
      createElement(ChangedFilesCard, {
        runId: RunId.make("r-2"),
        files: [
          { path: "src/a.ts", kind: "modified", additions: 1, deletions: 0 },
          { path: "lib/b.ts", kind: "modified", additions: 2, deletions: 1 },
        ],
        totals: { count: 2, additions: 3, deletions: 1 },
        allDirectoriesExpanded: false,
        resolvedTheme: "light",
        onToggleAllDirectories: onToggleAll,
        onOpenTurnDiff: vi.fn(),
      }),
    );

    // Starts expanded for small group count (<= 3)
    expect(host.querySelector('[data-changed-file-row="src/a.ts"]')).not.toBeNull();
    const collapseBtn = host.querySelector<HTMLButtonElement>('button[aria-label="Collapse all folders"]');
    expect(collapseBtn).not.toBeNull();

    // Clicking Collapse all actually collapses folders
    act(() => collapseBtn!.click());
    expect(onToggleAll).toHaveBeenCalledTimes(1);
    expect(host.querySelector('[data-changed-file-row="src/a.ts"]')).toBeNull();
    expect(host.querySelector('[data-changed-file-row="lib/b.ts"]')).toBeNull();

    // Clicking Expand all expands them back
    const expandBtn = host.querySelector<HTMLButtonElement>('button[aria-label="Expand all folders"]');
    expect(expandBtn).not.toBeNull();
    act(() => expandBtn!.click());
    expect(host.querySelector('[data-changed-file-row="src/a.ts"]')).not.toBeNull();
  });

  it("InlineDiffErrorBoundary degrades cleanly to PlainUnifiedPatch when a diff renderer throws", () => {
    const errorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    function ThrowingDiff(): never {
      throw new Error("worker failed to initialize");
    }
    try {
      const host = render(
        <InlineDiffErrorBoundary
          resetKey="src/app.ts:light:20"
          fallback={<PlainUnifiedPatch patch={"@@ -1 +1 @@\n-old\n+new"} />}
        >
          <ThrowingDiff />
        </InlineDiffErrorBoundary>,
      );
      const fallback = host.querySelector("[data-plain-unified-patch]");
      expect(fallback).not.toBeNull();
      expect(fallback?.textContent).toContain("-old\n+new");
    } finally {
      errorSpy.mockRestore();
    }
  });

  it("FileChangeInlineDiff renders PlainUnifiedPatch when ownPatch is non-empty but unparseable", () => {
    const onOpenTurnDiff = vi.fn();
    const t0 = "2026-11-30T00:00:00.000Z";
    const rawOwnPatch = "Binary files a/icon.png and b/icon.png differ\n";
    const lines: LogLine[] = [
      makeLine(1, t0, { type: "run.started", runId: "r-bin", inputIds: [], generation: 1, engineRef: null }),
      makeLine(2, t0, {
        type: "item.completed",
        runId: "r-bin",
        engineLocator: null,
        item: makeItem("t-1", "r-bin", "fc-bin", t0, {
          type: "file_change",
          fileName: "assets/icon.png",
          additions: 0,
          deletions: 0,
          patch: rawOwnPatch,
        }),
      }),
    ];
    const projected = projectGoat2Lines("t-1", lines);
    const projectedItem = projected.visibleTurnItems[0]!;
    const threadRef = scopeThreadRef(EnvironmentId.make("goat2-local"), ThreadId.make("t-1"));

    const host = render(
      <FileChangeInlineDiff
        threadRef={threadRef}
        projectedItem={projectedItem}
        runId={RunId.make("r-bin")}
        workspaceRoot="/repo"
        resolvedTheme="light"
        onOpenTurnDiff={onOpenTurnDiff}
      />,
    );

    const fallback = host.querySelector("[data-plain-unified-patch]");
    expect(fallback).not.toBeNull();
    expect(fallback?.textContent).toContain("Binary files a/icon.png and b/icon.png differ");
  });

  it("never falls back to index + 1 on a >10-turn tail window before vcsDiff hostTurns load (Turn 41 cannot resolve to Turn 1)", () => {
    const lines: LogLine[] = [];
    let seq = 1;
    for (let turn = 41; turn <= 52; turn += 1) {
      const runId = `r-${turn}`;
      const ts = `2026-12-01T00:${String(turn - 41).padStart(2, "0")}:00.000Z`;
      lines.push(
        makeLine(seq++, ts, { type: "run.started", runId, inputIds: [`u-${turn}`], generation: 1, engineRef: null }),
        makeLine(seq++, ts, {
          type: "item.completed",
          runId,
          engineLocator: null,
          item: makeItem("t-tail", runId, `fc-${turn}`, ts, {
            type: "file_change",
            fileName: `/repo/src/f${turn}.ts`,
            additions: 1,
            deletions: 0,
          }),
        }),
        makeLine(seq++, ts, {
          type: "item.completed",
          runId,
          engineLocator: null,
          item: makeItem("t-tail", runId, `a-${turn}`, ts, {
            type: "assistant_message",
            messageId: `a-${turn}`,
            text: `Done ${turn}`,
            streaming: false,
          }),
        }),
        makeLine(seq++, ts, { type: "run.finished", runId, outcome: "completed" }),
      );
    }

    const projected = projectGoat2Lines("t-tail", lines);
    expect(projected.runs).toHaveLength(12);

    // Before vcsDiff loads (hostTurns undefined): checkpointTurnCount must stay undefined, NEVER 1..12.
    const unresolved = deriveTurnDiffSummaries(projected.visibleTurnItems, projected.runs, "/repo");
    expect(unresolved).toHaveLength(12);
    expect(unresolved[0]!.runId).toBe("r-41");
    expect(unresolved[0]!.checkpointTurnCount).toBeUndefined();
    expect(unresolved.every((s) => s.checkpointTurnCount === undefined)).toBe(true);
    expect(unresolved.every((s) => s.status !== "ready")).toBe(true);
    // Changed files still remain visible for file-change cards.
    expect(unresolved[0]!.files).toEqual([
      { path: "src/f41.ts", kind: "modified", additions: 1, deletions: 0 },
    ]);

    // Once authoritative hostTurns load, Turn 41..52 resolve to their exact ordinals.
    const hostTurns = Array.from({ length: 12 }, (_, idx) => ({
      turn: 41 + idx,
      runId: `r-${41 + idx}`,
      status: "ready" as const,
      capturedAt: `2026-12-01T00:${String(idx).padStart(2, "0")}:05.000Z`,
      files: { count: 1, additions: 1, deletions: 0 },
    }));
    const resolved = deriveTurnDiffSummaries(projected.visibleTurnItems, projected.runs, "/repo", hostTurns);
    expect(resolved[0]!.runId).toBe("r-41");
    expect(resolved[0]!.checkpointTurnCount).toBe(41);
    expect(resolved[0]!.status).toBe("ready");
    expect(resolved[11]!.runId).toBe("r-52");
    expect(resolved[11]!.checkpointTurnCount).toBe(52);
  });
});
