// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { EnvironmentId, RunId, ThreadId } from "@goat2/contracts";
import { scopeThreadRef } from "~/runtime-overrides/client-runtime/environment/index.ts";
import type { ThreadCard } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost, item as makeItem, line as makeLine } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { DiffList, LogLine } from "../host/wire.ts";
import { toastManager } from "../components/ui/toast.tsx";
import { FileChangeInlineDiff } from "../components/chat/FileChangeInlineDiff.tsx";
import { useCheckpointRollbackStore } from "../state/checkpointRollback.ts";
import { V1I18n } from "../i18n.tsx";
import { projectGoat2Lines } from "../timeline/projectThread.ts";
import { installTimelineHost } from "../timeline/hostItems.ts";
import { deriveWorkspaceMutationRevision, V1ChangesSurface } from "./V1ChangesSurface.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

if (typeof globalThis.ResizeObserver === "undefined") {
  globalThis.ResizeObserver = class ResizeObserver {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
}
if (typeof window !== "undefined" && typeof window.matchMedia !== "function") {
  window.matchMedia = () =>
    ({
      matches: false,
      media: "",
      onchange: null,
      addListener: () => {},
      removeListener: () => {},
      addEventListener: () => {},
      removeEventListener: () => {},
      dispatchEvent: () => false,
    }) as MediaQueryList;
}

async function settle(ms = 60) {
  await act(async () => {
    await new Promise((r) => setTimeout(r, ms));
  });
}

function makeCard(id: string, overrides: Partial<ThreadCard> = {}): ThreadCard {
  const base = Object.values(demoWorld().threads)[0]!.card;
  return {
    ...base,
    id,
    kind: "user",
    projectId: "proj-1",
    sideChatOf: undefined,
    ...overrides,
  } as unknown as ThreadCard;
}

describe("Live mid-turn diff refresh, Changes rollback strip & Codex inline patch", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    useCheckpointRollbackStore.getState().resetForTests();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => {
      root.unmount();
    });
    container.remove();
    useCheckpointRollbackStore.getState().resetForTests();
    vi.restoreAllMocks();
  });

  it("deriveWorkspaceMutationRevision advances on mid-turn file_change/command_execution and rollbackEpoch", () => {
    const t0 = "2026-12-01T00:00:00.000Z";
    const startLines: LogLine[] = [
      makeLine(1, t0, { type: "run.started", runId: "r-live", inputIds: [], generation: 1, engineRef: null }),
    ];
    const r0 = deriveWorkspaceMutationRevision({
      activeRunId: "r-live",
      lastRunFinishedAt: null,
      lines: startLines,
      rollbackEpoch: 0,
    });
    expect(r0).toBe("r-live:m0:r0");

    // Mid-turn file_change arrives while activeRunId is STILL "r-live"
    const afterFileChange: LogLine[] = [
      ...startLines,
      makeLine(2, t0, {
        type: "item.completed",
        runId: "r-live",
        engineLocator: null,
        item: makeItem("t-1", "r-live", "fc-1", t0, {
          type: "file_change",
          fileName: "src/app.ts",
          additions: 4,
          deletions: 1,
        }),
      }),
    ];
    const r1 = deriveWorkspaceMutationRevision({
      activeRunId: "r-live",
      lastRunFinishedAt: null,
      lines: afterFileChange,
      rollbackEpoch: 0,
    });
    expect(r1).toBe("r-live:m2:r0");
    expect(r1).not.toBe(r0);

    // Mid-turn command_execution arrives while activeRunId is STILL "r-live"
    const afterCmd: LogLine[] = [
      ...afterFileChange,
      makeLine(3, t0, {
        type: "item.completed",
        runId: "r-live",
        engineLocator: null,
        item: makeItem("t-1", "r-live", "cmd-1", t0, {
          type: "command_execution",
          input: "npm test",
          exitCode: 0,
        }),
      }),
    ];
    const r2 = deriveWorkspaceMutationRevision({
      activeRunId: "r-live",
      lastRunFinishedAt: null,
      lines: afterCmd,
      rollbackEpoch: 0,
    });
    expect(r2).toBe("r-live:m3:r0");
    expect(r2).not.toBe(r1);

    // Rollback epoch bump advances revision even while idle
    const r3 = deriveWorkspaceMutationRevision({
      activeRunId: null,
      lastRunFinishedAt: t0,
      lines: afterCmd,
      rollbackEpoch: 1,
    });
    expect(r3).toBe(`${t0}:m3:r1`);
  });

  it("V1ChangesSurface bumps workspaceMutationId mid-turn on file_change and triggers fresh vcs_diff", async () => {
    const t0 = "2026-12-01T00:00:00.000Z";
    const world = demoWorld();
    const card = makeCard("t-live-diff", { status: "running", activeRunId: "r-live" });
    const initialLines: LogLine[] = [
      makeLine(1, t0, { type: "run.started", runId: "r-live", inputIds: [], generation: 1, engineRef: null }),
    ];
    world.threads[card.id] = { card, lines: initialLines };
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });

    let callCount = 0;
    const vcsDiffSpy = vi.spyOn(client, "vcsDiff").mockImplementation(async (): Promise<DiffList> => {
      callCount += 1;
      return {
        scope: "turn",
        state: "ready",
        runId: "r-live",
        turn: 1,
        from: "base-sha",
        to: `live-sha-${callCount}`,
        files: [{ path: "src/app.ts", previousPath: null, changeType: "change", additions: callCount, deletions: 0 }],
        totals: { count: 1, additions: callCount, deletions: 0 },
        turns: [{ turn: 1, runId: "r-live", status: "ready", capturedAt: t0 }],
      };
    });

    // Preload lazy DiffPanel chunk so Suspense resolves deterministically in jsdom.
    await import("../components/DiffPanel.tsx");
    // Wait for FakeHost initial open before mounting.
    await new Promise((r) => setTimeout(r, 20));

    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(V1I18n, {
            children: createElement(V1ChangesSurface, {
              threadId: card.id,
              cwd: "/repo",
              visible: true,
            }),
          }),
        } as Parameters<typeof HostProvider>[0]),
      );
    });
    await settle(80);
    await settle(80);

    const surface = container.querySelector<HTMLElement>("[data-changes-mutation-revision]");
    expect(surface?.dataset.changesMutationRevision).toBe("r-live:m0:r0");
    expect(vcsDiffSpy.mock.calls.length).toBeGreaterThanOrEqual(1);
    const callsBeforeEdit = vcsDiffSpy.mock.calls.length;

    // Emit a mid-turn file_change line while activeRunId remains "r-live"
    const subId = client.getSnapshot().state.threads[card.id]!.subId!;
    await act(async () => {
      const fileChangeLine = makeLine(2, t0, {
        type: "item.completed",
        runId: "r-live",
        engineLocator: null,
        item: makeItem(card.id, "r-live", "fc-live-1", t0, {
          type: "file_change",
          fileName: "src/app.ts",
          additions: 3,
          deletions: 0,
        }),
      });
      fake.world.threads[card.id]!.lines.push(fileChangeLine);
      (fake as unknown as { deliver: (f: unknown) => void }).deliver({
        type: "thread_event",
        subId,
        threadId: card.id,
        line: fileChangeLine,
      });
    });
    await settle(80);
    await settle(80);

    expect(surface?.dataset.changesMutationRevision).toBe("r-live:m2:r0");
    expect(vcsDiffSpy.mock.calls.length).toBeGreaterThan(callsBeforeEdit);
  });

  it("V1ChangesSurface shows Roll back to Turn N when idle on a ready turn checkpoint and supports rollback + Undo", async () => {
    const t0 = "2026-12-01T00:00:00.000Z";
    const world = demoWorld();
    const card = makeCard("t-changes-rb");
    const lines: LogLine[] = [
      makeLine(1, t0, { type: "run.started", runId: "r-2", inputIds: [], generation: 1, engineRef: null }),
      makeLine(2, t0, { type: "run.finished", runId: "r-2", outcome: "completed" }),
    ];
    world.threads[card.id] = { card, lines };
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    const commandSpy = vi.spyOn(client, "command");
    vi.spyOn(toastManager, "add").mockReturnValue("toast-changes");

    const vcsDiffSpy = vi.spyOn(client, "vcsDiff").mockResolvedValue({
      scope: "turn",
      state: "ready",
      runId: "r-2",
      turn: 2,
      from: "sha-1",
      to: "sha-2",
      files: [{ path: "src/a.ts", previousPath: null, changeType: "change", additions: 5, deletions: 2 }],
      totals: { count: 1, additions: 5, deletions: 2 },
      turns: [
        { turn: 0, runId: null, status: "ready", capturedAt: t0 },
        { turn: 2, runId: "r-2", status: "ready", capturedAt: t0 },
      ],
      restoreSafety: { externalEditCount: 0, externalEditPaths: [], truncated: false },
    });

    await import("../components/DiffPanel.tsx");
    await new Promise((r) => setTimeout(r, 20));

    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(V1I18n, {
            children: createElement(V1ChangesSurface, {
              threadId: card.id,
              cwd: "/repo",
              visible: true,
            }),
          }),
        } as Parameters<typeof HostProvider>[0]),
      );
    });
    await settle(80);
    await settle(80);

    const rbBtn = container.querySelector<HTMLButtonElement>('[data-changes-rollback-turn="2"]');
    expect(rbBtn).not.toBeNull();
    expect(rbBtn?.textContent).toContain("Restore end of Turn 2");

    // Click -> opens confirmation dialog
    await act(async () => {
      rbBtn!.click();
    });
    // The dialog enables restore only after its own fresh restoreSafety read succeeds.
    await settle(20);
    const confirmBtn = document.querySelector<HTMLButtonElement>('[data-checkpoint-confirm-restore]');
    expect(confirmBtn).not.toBeNull();
    expect(confirmBtn?.disabled).toBe(false);

    const callsBeforeRollback = vcsDiffSpy.mock.calls.length;
    await act(async () => {
      confirmBtn!.click();
    });
    await settle(80);
    await settle(80);

    expect(commandSpy).toHaveBeenCalledWith({
      type: "revert_checkpoint",
      threadId: card.id,
      turn: 2,
      restoreFiles: true,
    });
    expect(vcsDiffSpy.mock.calls.length).toBeGreaterThan(callsBeforeRollback);

    // Consolidated Undo safety lives in the single inline strip above the composer (never duplicated in V1ChangesSurface).
    expect(container.querySelector('[data-changes-undo-banner]')).toBeNull();
    expect(container.querySelector('[data-changes-undo-action]')).toBeNull();
    expect(useCheckpointRollbackStore.getState().undoByThread[card.id]).toBeDefined();
  });

  it("FileChangeInlineDiff renders Codex inline wireItem.patch immediately mid-turn without get_turn_item or vcs_diff", async () => {
    const t0 = "2026-12-01T00:00:00.000Z";
    const inlinePatch = [
      "diff --git a/src/codex.ts b/src/codex.ts",
      "--- a/src/codex.ts",
      "+++ b/src/codex.ts",
      "@@ -1 +1 @@",
      "-const oldVal = 1;",
      "+const newVal = 2;",
    ].join("\n");

    const lines: LogLine[] = [
      // Note: run.finished has NOT arrived (active turn mid-flight!)
      makeLine(1, t0, { type: "run.started", runId: "r-codex", inputIds: [], generation: 1, engineRef: null }),
      makeLine(2, t0, {
        type: "item.completed",
        runId: "r-codex",
        engineLocator: null,
        item: makeItem("t-codex", "r-codex", "fc-codex", t0, {
          type: "file_change",
          fileName: "src/codex.ts",
          additions: 1,
          deletions: 1,
          patch: inlinePatch,
        }),
      }),
    ];
    const projected = projectGoat2Lines("t-codex", lines);
    const projectedItem = projected.visibleTurnItems[0]!;
    const threadRef = scopeThreadRef(EnvironmentId.make("goat2-local"), ThreadId.make("t-codex"));

    const vcsDiff = vi.fn();
    const command = vi.fn();
    const fakeClient = { vcsDiff, command, setDocumentHidden: () => {} } as unknown as HostClient;

    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client: fakeClient, now: () => new Date(), desktop: false, build: null },
          children: createElement(FileChangeInlineDiff, {
            threadRef,
            projectedItem,
            runId: RunId.make("r-codex"),
            workspaceRoot: "/repo",
            resolvedTheme: "light",
            onOpenTurnDiff: vi.fn(),
          }),
        } as Parameters<typeof HostProvider>[0]),
      );
      await Promise.resolve();
    });

    expect(vcsDiff).not.toHaveBeenCalled();
    expect(command).not.toHaveBeenCalled();
    const card = container.querySelector('[data-file-change-inline-diff="src/codex.ts"]');
    expect(card).not.toBeNull();
    expect(card?.textContent).toContain("+const newVal = 2;");
  });

  it("FileChangeInlineDiff fetches blob patch and diffStr via get_turn_item mid-turn when patchOmitted is true", async () => {
    const t0 = "2026-12-01T00:00:00.000Z";
    const fetchedPatch = [
      "diff --git a/950_live.md b/950_live.md",
      "new file mode 100644",
      "--- /dev/null",
      "+++ b/950_live.md",
      "@@ -0,0 +1,2 @@",
      "+# Live Mid-Turn",
      "+Created by Antigravity",
    ].join("\n");
    const fetchedDiff = [
      "diff --git a/src/legacy.ts b/src/legacy.ts",
      "--- a/src/legacy.ts",
      "+++ b/src/legacy.ts",
      "@@ -1 +1 @@",
      "-const before = 1;",
      "+const after = 2;",
    ].join("\n");

    const lines: LogLine[] = [
      makeLine(1, t0, { type: "run.started", runId: "r-blob", inputIds: [], generation: 1, engineRef: null }),
      makeLine(2, t0, {
        type: "item.completed",
        runId: "r-blob",
        engineLocator: null,
        item: makeItem("t-blob", "r-blob", "fc-patch-blob", t0, {
          type: "file_change",
          fileName: "950_live.md",
          additions: 2,
          deletions: 0,
          patchOmitted: true,
        }),
      }),
      makeLine(3, t0, {
        type: "item.completed",
        runId: "r-blob",
        engineLocator: null,
        item: makeItem("t-blob", "r-blob", "fc-diffstr-blob", t0, {
          type: "file_change",
          fileName: "src/legacy.ts",
          additions: 1,
          deletions: 1,
          patchOmitted: true,
        }),
      }),
    ];
    const projected = projectGoat2Lines("t-blob", lines);
    const patchItem = projected.visibleTurnItems[0]!;
    const diffStrItem = projected.visibleTurnItems[1]!;
    const threadRef = scopeThreadRef(EnvironmentId.make("goat2-local"), ThreadId.make("t-blob"));

    const vcsDiff = vi.fn();
    const command = vi.fn(async (frame: { type: string; itemId?: string }) => {
      if (frame.type === "get_turn_item" && frame.itemId === "fc-patch-blob") {
        return {
          ok: true,
          value: {
            turnItem: makeItem("t-blob", "r-blob", "fc-patch-blob", t0, {
              type: "file_change",
              fileName: "950_live.md",
              additions: 2,
              deletions: 0,
              patch: fetchedPatch,
            }),
          },
        };
      }
      if (frame.type === "get_turn_item" && frame.itemId === "fc-diffstr-blob") {
        return {
          ok: true,
          value: {
            turnItem: makeItem("t-blob", "r-blob", "fc-diffstr-blob", t0, {
              type: "file_change",
              fileName: "src/legacy.ts",
              additions: 1,
              deletions: 1,
              diffStr: fetchedDiff,
            }),
          },
        };
      }
      return { ok: true, value: {} };
    });
    const fakeClient = {
      vcsDiff,
      command,
      getSnapshot: () => ({ state: { threads: { "t-blob": { lines } } } }),
      setDocumentHidden: () => {},
    } as unknown as HostClient;
    const uninstall = installTimelineHost(fakeClient);
    try {
      // 1. Blob-backed patch renders immediately mid-turn via get_turn_item without vcs_diff.
      await act(async () => {
        root.render(
          createElement(HostProvider, {
            value: { client: fakeClient, now: () => new Date(), desktop: false, build: null },
            children: createElement(FileChangeInlineDiff, {
              threadRef,
              projectedItem: patchItem,
              runId: RunId.make("r-blob"),
              workspaceRoot: "/repo",
              resolvedTheme: "light",
              onOpenTurnDiff: vi.fn(),
            }),
          } as Parameters<typeof HostProvider>[0]),
        );
        await Promise.resolve();
      });
      await settle(60);

      expect(vcsDiff).not.toHaveBeenCalled();
      expect(command).toHaveBeenCalledWith(expect.objectContaining({ type: "get_turn_item", itemId: "fc-patch-blob" }));
      const patchCard = container.querySelector('[data-file-change-inline-diff="950_live.md"]');
      expect(patchCard).not.toBeNull();
      expect(patchCard?.textContent).toContain("+Created by Antigravity");

      // 2. Fetched diffStr fallback also renders without vcs_diff (parity with mobile).
      await act(async () => {
        root.render(
          createElement(HostProvider, {
            value: { client: fakeClient, now: () => new Date(), desktop: false, build: null },
            children: createElement(FileChangeInlineDiff, {
              threadRef,
              projectedItem: diffStrItem,
              runId: RunId.make("r-blob"),
              workspaceRoot: "/repo",
              resolvedTheme: "light",
              onOpenTurnDiff: vi.fn(),
            }),
          } as Parameters<typeof HostProvider>[0]),
        );
        await Promise.resolve();
      });
      await settle(60);

      expect(vcsDiff).not.toHaveBeenCalled();
      expect(command).toHaveBeenCalledWith(expect.objectContaining({ type: "get_turn_item", itemId: "fc-diffstr-blob" }));
      const diffCard = container.querySelector('[data-file-change-inline-diff="src/legacy.ts"]');
      expect(diffCard).not.toBeNull();
      expect(diffCard?.textContent).toContain("+const after = 2;");
    } finally {
      uninstall();
    }
  });
});
