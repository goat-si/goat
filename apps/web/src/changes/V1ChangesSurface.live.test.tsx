// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { scopeThreadRef, scopedThreadKey } from "@goat2/client/scoped-refs";
import { ThreadId } from "@goat2/contracts";
import type { ClientFrame, DiffList, HostFrame, ThreadCard } from "../host/wire.ts";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import { type DiffPanelSelection, useDiffPanelStore } from "../diffPanelStore.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import {
  setGoat2FilesClient,
  WORKSPACE_MUTATION_DEBOUNCE_MS,
  writeWorkspaceFile,
} from "../files/hostFiles.ts";
import { createHostForgePort } from "../forge/forgePort.ts";
import { useChangesScopeStore } from "../state/review.ts";
import { useChangesFilterStore } from "./changesFilterStore.ts";

type CapturedFileFilter = (file: {
  readonly path: string;
  readonly previousPath?: string | null;
  readonly changeType?: string | null;
}) => boolean;

const capturedProps: Array<{
  readonly workspaceMutationId: string | null;
  readonly revealFileRequest?: { readonly filePath: string; readonly requestId: number } | null;
  readonly defaultSelection?: DiffPanelSelection | undefined;
  readonly fileFilter?: CapturedFileFilter | null | undefined;
}> = [];

vi.mock("../components/DiffPanel", () => ({
  default: (props: {
    readonly workspaceMutationId: string | null;
    readonly revealFileRequest?: { readonly filePath: string; readonly requestId: number } | null;
    readonly defaultSelection?: DiffPanelSelection | undefined;
    readonly fileFilter?: CapturedFileFilter | null | undefined;
  }) => {
    capturedProps.push({
      workspaceMutationId: props.workspaceMutationId,
      revealFileRequest: props.revealFileRequest ?? null,
      defaultSelection: props.defaultSelection,
      fileFilter: props.fileFilter ?? null,
    });
    return (
      <div
        data-mock-diff-panel=""
        data-mutation-id={props.workspaceMutationId ?? ""}
        data-reveal-path={props.revealFileRequest?.filePath ?? ""}
        data-reveal-id={String(props.revealFileRequest?.requestId ?? 0)}
        data-default-scope={props.defaultSelection?.kind ?? ""}
        data-has-file-filter={props.fileFilter ? "true" : "false"}
      />
    );
  },
}));

import { LATEST_TURN, V1ChangesSurface } from "./V1ChangesSurface.tsx";

const FILES: DiffList["files"] = [
  { path: "src/a.ts", previousPath: null, changeType: "change", additions: 5, deletions: 2 },
  { path: "src/z-deferred.ts", previousPath: null, changeType: "new", additions: 14, deletions: 0 },
];

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  capturedProps.length = 0;
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  setGoat2FilesClient(null);
  useChangesFilterStore.setState({ byThreadId: {} });
  useDiffPanelStore.setState({ byThreadKey: {}, branchBaseRefByThreadKey: {} });
  useChangesScopeStore.setState({ threadScope: {} });
  vi.useRealTimers();
});

function makeHarness(initialCards: Record<string, ThreadCard> = {}) {
  const sent: ClientFrame[] = [];
  let frameCb: ((frame: HostFrame) => void) | null = null;
  let stateCb: ((state: ConnectionState) => void) | null = null;
  const transport: Transport = {
    state: "open",
    send(frame) {
      sent.push(frame);
    },
    onFrame(cb) {
      frameCb = cb;
      return () => {
        frameCb = null;
      };
    },
    onState(cb) {
      stateCb = cb;
      return () => {
        stateCb = null;
      };
    },
    close() {},
  };
  const cache =
    Object.keys(initialCards).length > 0
      ? { load: () => ({ cards: initialCards, bots: {}, lines: {} }), save: () => {} }
      : null;
  const client = new HostClient(transport, { outbox: memoryStorage(), cache, demo: null });
  return {
    client,
    sent,
    emit: (frame: HostFrame) => frameCb?.(frame),
    setState: (state: ConnectionState) => stateCb?.(state),
  };
}

async function flush() {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

describe("V1ChangesSurface live invalidation & all-scope file-jump routing", () => {
  it("routes file-jump chip clicks through DiffPanel revealFileRequest across uncommitted, thread, branch, and turn scopes", async () => {
    const h = makeHarness();
    const threadId = "t-jump-all-scopes";
    const cwd = "/repo-jump-all-scopes";
    const threadRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId));
    const threadKey = scopedThreadKey(threadRef);

    // Pre-populate the host list cache for each scope via reviewEnvironment.diffPreview through the seam.
    const { installReviewHost, goat2DiffPreviewInput, reviewEnvironment } = await import("../state/review.ts");
    const { appAtomRegistry } = await import("../rpc/atomRegistry.ts");
    const stopHost = installReviewHost(h.client);

    const scopes: Array<{
      readonly label: string;
      readonly activate: () => void;
      readonly scope: "uncommitted" | "staged" | "unstaged" | "thread" | "branch" | "turn";
    }> = [
      ...(["staged", "unstaged"] as const).map((scope) => ({
        label: scope,
        scope,
        activate: () => {
          useChangesScopeStore.getState().setThreadScope(threadKey, false);
          useDiffPanelStore.getState().selectGitScope(threadRef, scope);
        },
      })),
      {
        label: "uncommitted",
        scope: "uncommitted",
        activate: () => {
          useChangesScopeStore.getState().setThreadScope(threadKey, false);
          useDiffPanelStore.getState().selectGitScope(threadRef, "uncommitted");
        },
      },
      {
        label: "thread",
        scope: "thread",
        activate: () => {
          useChangesScopeStore.getState().setThreadScope(threadKey, true);
        },
      },
      {
        label: "branch",
        scope: "branch",
        activate: () => {
          useChangesScopeStore.getState().setThreadScope(threadKey, false);
          useDiffPanelStore.getState().selectGitScope(threadRef, "branch");
        },
      },
      {
        label: "turn",
        scope: "turn",
        activate: () => {
          useChangesScopeStore.getState().setThreadScope(threadKey, false);
          useDiffPanelStore.getState().selectTurn(threadRef, LATEST_TURN);
        },
      },
    ];

    try {
      await act(async () => {
        root.render(
          <HostProvider value={{ client: h.client, now: () => new Date(), desktop: false, build: null }}>
            <V1ChangesSurface threadId={threadId} cwd={cwd} visible />
          </HostProvider>,
        );
      });
      await flush();

      let expectedRequestId = 0;
      for (const entry of scopes) {
        act(() => {
          entry.activate();
          useChangesFilterStore.getState().setQuery(threadId, "z-deferred");
        });
        const input = goat2DiffPreviewInput({
          cwd,
          threadId,
          scope: entry.scope,
          ignoreWhitespace: true,
        });
        const atom = reviewEnvironment.diffPreview({
          environmentId: GOAT2_ENVIRONMENT_ID,
          input,
        });
        const unmountAtom = appAtomRegistry.mount(atom);
        const diffReq = [...h.sent].reverse().find((f) => f.type === "vcs_diff" && f.scope === entry.scope);
        expect(diffReq, `expected vcs_diff for ${entry.label}`).toBeDefined();
        if (diffReq?.type === "vcs_diff") {
          await act(async () => {
            h.emit({
              type: "vcs_diff",
              reqId: diffReq.reqId,
              threadId,
              diff: {
                scope: entry.scope,
                state: "ready",
                from: "1".repeat(40),
                to: "2".repeat(40),
                files: FILES,
                totals: { count: 2, additions: 19, deletions: 2 },
                turns: [],
              },
            });
          });
        }
        await flush();

        const jumpChip = container.querySelector<HTMLButtonElement>('[data-changes-file-jump="src/z-deferred.ts"]');
        expect(jumpChip, `chip missing for ${entry.label}`).not.toBeNull();
        await act(async () => {
          jumpChip?.click();
        });
        await flush();

        expectedRequestId += 1;
        const panel = container.querySelector("[data-mock-diff-panel]");
        expect(panel?.getAttribute("data-reveal-path"), `revealPath for ${entry.label}`).toBe("src/z-deferred.ts");
        expect(panel?.getAttribute("data-reveal-id"), `revealId for ${entry.label}`).toBe(String(expectedRequestId));
        unmountAtom();
      }
    } finally {
      stopHost();
    }
  });

  it("bumps DiffPanel workspaceMutationId live on git commit, writeWorkspaceFile, and debounced workspace_changed", async () => {
    vi.useFakeTimers();
    const h = makeHarness();
    setGoat2FilesClient(h.client);
    const threadId = "t-live-invalidation";
    const cwd = "/repo-live-changes-surface";

    await act(async () => {
      root.render(
        <HostProvider value={{ client: h.client, now: () => new Date(), desktop: false, build: null }}>
          <V1ChangesSurface threadId={threadId} cwd={cwd} visible />
        </HostProvider>,
      );
    });
    await flush();

    const mutationOf = () => container.querySelector("[data-mock-diff-panel]")?.getAttribute("data-mutation-id") ?? "";
    const initialMutation = mutationOf();

    // 1. Files tab save bumps revision
    const writePromise = writeWorkspaceFile({ threadId, cwd, relativePath: "src/a.ts", contents: "export const a = 2;" });
    const writeFrame = h.sent.find((f) => f.type === "workspace_write_file");
    expect(writeFrame).toBeDefined();
    if (writeFrame?.type === "workspace_write_file") {
      h.emit({
        type: "command_result",
        reqId: writeFrame.reqId,
        ok: true,
        value: { workspaceFileWritten: { relativePath: "src/a.ts", version: "v2", bytes: 19 } },
      } as HostFrame);
    }
    await act(async () => {
      await writePromise;
    });
    await flush();
    const afterSave = mutationOf();
    expect(afterSave).not.toBe(initialMutation);

    // 2. Git commit through forgePort bumps revision
    const forgePort = createHostForgePort(h.client);
    const stopForge = forgePort.subscribe(() => {});
    const statusSub = h.sent.find((f) => f.type === "subscribe_host_status");
    if (statusSub?.type === "subscribe_host_status") {
      h.emit({ type: "host_status", subId: statusSub.subId, forge: true } as HostFrame);
    }
    const commitPromise = forgePort.runGitAction({ cwd, action: "commit", threadId });
    const commitFrame = h.sent.find((f) => f.type === "git_run_action");
    expect(commitFrame).toBeDefined();
    if (commitFrame?.type === "git_run_action") {
      h.emit({
        type: "command_result",
        reqId: commitFrame.reqId,
        ok: true,
        value: {
          gitAction: {
            action: "commit",
            branch: { status: "skipped_not_requested" },
            commit: { status: "created", commitSha: "abc9999", subject: "test commit" },
            push: { status: "skipped_not_requested" },
            pr: { status: "skipped_not_requested" },
          },
        },
      });
    }
    await act(async () => {
      await commitPromise;
    });
    await flush();
    const afterCommit = mutationOf();
    expect(afterCommit).not.toBe(afterSave);
    stopForge();

    // 3. Debounced workspace_changed bumps revision once for a burst
    const wsSub = h.sent.find((f) => f.type === "subscribe_workspace");
    expect(wsSub).toBeDefined();
    if (wsSub?.type === "subscribe_workspace") {
      await act(async () => {
        h.emit({ type: "workspace_changed", subId: wsSub.subId, directories: [""] } as HostFrame);
        h.emit({ type: "workspace_changed", subId: wsSub.subId, directories: [""] } as HostFrame);
        vi.advanceTimersByTime(WORKSPACE_MUTATION_DEBOUNCE_MS);
      });
    }
    await flush();
    const afterWorkspaceChanged = mutationOf();
    expect(afterWorkspaceChanged).not.toBe(afterCommit);
  });

  it("passes thread-kind defaultSelection and live fileFilter predicate to DiffPanel", async () => {
    const baseCard = (overrides: Partial<ThreadCard> & { id: string }): ThreadCard => ({
      id: overrides.id,
      kind: overrides.kind ?? "user",
      title: "Thread",
      projectId: null,
      botId: null,
      parent: overrides.parent ?? null,
      engine: { provider: "codex", model: "gpt-5" } as unknown as import("@goat2/contracts-rs").EngineConfig,
      engineRef: null,
      status: "idle",
      needsYou: null,
      latestAnswerExcerpt: "",
      children: { total: 0, running: 0, needsYou: 0 },
      followUpMode: "steer",
      archivedAt: null,
      updatedAt: "2026-12-01T00:00:00Z",
      epoch: 1 as unknown as string,
      appliedSeq: 1,
      cardSeq: 1,
    });
    const h = makeHarness({
      "t-human": baseCard({ id: "t-human", kind: "user", parent: null }),
      "t-worker": baseCard({ id: "t-worker", kind: "worker", parent: null }),
      "t-bot": baseCard({ id: "t-bot", kind: "bot", parent: null }),
      "t-child": baseCard({
        id: "t-child",
        kind: "user",
        parent: { threadId: "t-human", itemId: "i-1", relation: "subagent" } as unknown as import("@goat2/contracts-rs").ParentRef,
      }),
    });

    const renderFor = async (threadId: string) => {
      await act(async () => {
        root.render(
          <HostProvider value={{ client: h.client, now: () => new Date(), desktop: false, build: null }}>
            <V1ChangesSurface threadId={threadId} cwd="/repo-default-kind" visible />
          </HostProvider>,
        );
      });
      await flush();
    };

    await renderFor("t-human");
    expect(container.querySelector("[data-mock-diff-panel]")?.getAttribute("data-default-scope")).toBe("branch");
    expect(capturedProps.at(-1)?.fileFilter).toBeNull();

    // Enabling a filter passes a live predicate matching query, status, and hideGenerated
    act(() => {
      useChangesFilterStore.getState().setStatus("t-human", "added");
    });
    await flush();
    const filterFn = capturedProps.at(-1)?.fileFilter;
    expect(filterFn).toBeTypeOf("function");
    expect(filterFn?.({ path: "src/new.ts", changeType: "new" })).toBe(true);
    expect(filterFn?.({ path: "src/a.ts", changeType: "change" })).toBe(false);

    act(() => {
      useChangesFilterStore.getState().resetFilter("t-human");
    });
    await flush();
    expect(capturedProps.at(-1)?.fileFilter).toBeNull();

    // Bot, worker, and delegated child threads default to This turn
    await renderFor("t-worker");
    expect(container.querySelector("[data-mock-diff-panel]")?.getAttribute("data-default-scope")).toBe("turn");
    await renderFor("t-bot");
    expect(container.querySelector("[data-mock-diff-panel]")?.getAttribute("data-default-scope")).toBe("turn");
    await renderFor("t-child");
    expect(container.querySelector("[data-mock-diff-panel]")?.getAttribute("data-default-scope")).toBe("turn");
  });

  it("shows Live/Sealed tags, accessible aria-disabled Restore button with tooltip, no duplicate Undo banner, and external-edit warning", async () => {
    const h = makeHarness();
    const threadId = "t-live-sealed-restore";
    const cwd = "/repo-live-sealed";
    const { installReviewHost, goat2DiffPreviewInput, reviewEnvironment } = await import("../state/review.ts");
    const { appAtomRegistry } = await import("../rpc/atomRegistry.ts");
    const { useCheckpointRollbackStore } = await import("../state/checkpointRollback.ts");
    const { demoWorld } = await import("../host/demoWorld.ts");

    const baseCard = Object.values(demoWorld().threads)[0]!.card;
    const activeCard = {
      ...baseCard,
      id: threadId,
      kind: "user" as const,
      status: "running" as const,
      activeRunId: "r-live-1",
      machine: undefined,
    };

    const stopHost = installReviewHost(h.client);
    try {
      // Select turn scope explicitly (user threads default to branch scope).
      useDiffPanelStore
        .getState()
        .selectTurn(scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId)), LATEST_TURN);
      // Seed undoByThread to prove V1ChangesSurface NEVER renders a duplicate Undo banner.
      useCheckpointRollbackStore.getState().setUndoAvailable(threadId, {
        label: "Turn 1",
        runMarker: "|r-0|",
      });

      await act(async () => {
        root.render(
          <HostProvider value={{ client: h.client, now: () => new Date(), desktop: false, build: null }}>
            <V1ChangesSurface threadId={threadId} cwd={cwd} visible />
          </HostProvider>,
        );
      });
      await flush();

      // Emit active card with running turn
      const cardSub = h.sent.find((f) => f.type === "subscribe_cards");
      const baseCardSeq = activeCard.cardSeq ?? 1;
      const emitCard = async (nextCard: ThreadCard) => {
        if (cardSub?.type !== "subscribe_cards") return;
        await act(async () => {
          h.emit({ type: "card_changed", subId: cardSub.subId, card: nextCard });
          h.emit({
            type: "cards_caught_up",
            subId: cardSub.subId,
            cursor: { epoch: 1, cardSeq: nextCard.cardSeq },
          } as unknown as HostFrame);
          await new Promise((r) => setTimeout(r, 25));
        });
      };
      await emitCard({ ...activeCard, cardSeq: baseCardSeq + 1 } as unknown as ThreadCard);

      const input = goat2DiffPreviewInput({
        cwd,
        threadId,
        scope: "turn",
        ignoreWhitespace: true,
      });
      const atom = reviewEnvironment.diffPreview({
        environmentId: GOAT2_ENVIRONMENT_ID,
        input,
      });
      const unmountAtom = appAtomRegistry.mount(atom);
      const diffReq = [...h.sent].reverse().find((f) => f.type === "vcs_diff" && f.scope === "turn");
      expect(diffReq).toBeDefined();
      if (diffReq?.type === "vcs_diff") {
        await act(async () => {
          h.emit({
            type: "vcs_diff",
            reqId: diffReq.reqId,
            threadId,
            diff: {
              scope: "turn",
              state: "ready",
              turn: 2,
              runId: "r-live-1",
              from: "1".repeat(40),
              to: "2".repeat(40),
              files: FILES,
              totals: { count: 2, additions: 19, deletions: 2 },
              turns: [],
              restoreSafety: {
                externalEditCount: 1,
                externalEditPaths: ["src/a.ts"],
                truncated: false,
              },
            },
          });
        });
      }
      await flush();

      // 1. Live tag has NO aria-live; persistent sr-only polite live region is quiet while live; no duplicate Undo banner
      const liveTag = container.querySelector('[data-changes-turn-status="live"]');
      expect(liveTag).not.toBeNull();
      expect(liveTag?.textContent).toBe("Live · updating");
      expect(liveTag?.getAttribute("aria-live")).toBeNull();
      const liveRegion = container.querySelector('[data-changes-sealed-live-region][aria-live="polite"]');
      expect(liveRegion).not.toBeNull();
      expect(liveRegion?.textContent).toBe("");
      expect(container.querySelector("[data-changes-undo-banner]")).toBeNull();

      // 2. Restore button is focusable via aria-disabled="true" (NOT HTML disabled, NO native title=)
      const disabledRestore = container.querySelector<HTMLButtonElement>('[data-changes-rollback-turn="2"]');
      expect(disabledRestore).not.toBeNull();
      expect(disabledRestore?.getAttribute("aria-disabled")).toBe("true");
      expect(disabledRestore?.disabled).toBe(false);
      expect(disabledRestore?.getAttribute("title")).toBeNull();

      // Clicking aria-disabled Restore does not open dialog
      await act(async () => {
        disabledRestore?.click();
      });
      expect(document.querySelector("[data-checkpoint-rollback-dialog]")).toBeNull();

      // 3. Turn seals (activeRunId -> null) -> Sealed tag renders & persistent aria-live="polite" announces "Changes sealed"
      await emitCard({ ...activeCard, cardSeq: baseCardSeq + 2, status: "idle", activeRunId: undefined } as unknown as ThreadCard);
      await flush();

      const sealedTag = container.querySelector('[data-changes-turn-status="sealed"]');
      expect(sealedTag).not.toBeNull();
      expect(sealedTag?.textContent).toBe("Sealed");
      expect(liveRegion?.textContent).toBe("Changes sealed");

      // Clicking enabled Restore opens CheckpointRollbackDialog with external-edit warning
      const enabledRestore = container.querySelector<HTMLButtonElement>('[data-changes-rollback-turn="2"]');
      expect(enabledRestore?.getAttribute("aria-disabled")).toBeNull();
      await act(async () => {
        enabledRestore?.click();
      });
      // The dialog reads restoreSafety afresh and shows the warning only from that answer.
      const freshReq = [...h.sent].reverse().find((f) => f.type === "vcs_diff" && f.scope === "turn" && f !== diffReq);
      expect(freshReq).toBeDefined();
      if (freshReq?.type === "vcs_diff") {
        await act(async () => {
          h.emit({
            type: "vcs_diff",
            reqId: freshReq.reqId,
            threadId,
            diff: {
              scope: "turn",
              state: "ready",
              files: FILES,
              totals: { count: 2, additions: 19, deletions: 2 },
              turns: [],
              restoreSafety: { externalEditCount: 1, externalEditPaths: ["src/a.ts"], truncated: false },
            },
          });
          await new Promise((r) => setTimeout(r, 25));
        });
      }
      const dialog = document.querySelector("[data-checkpoint-rollback-dialog]");
      expect(dialog).not.toBeNull();
      expect(dialog?.textContent).toContain("1 file edited outside GOAT will be overwritten · Show");

      // 4. Remote thread hides Restore button. Remote cards are keyed by machine (L1 S2), so the thread is shown as
      // remote once only the remote card carries this id.
      if (cardSub?.type === "subscribe_cards") {
        await act(async () => {
          h.emit({ type: "card_removed", subId: cardSub.subId, threadId: activeCard.id, cardSeq: baseCardSeq + 3 } as HostFrame);
          await new Promise((r) => setTimeout(r, 10));
        });
      }
      await emitCard({
        ...activeCard,
        cardSeq: baseCardSeq + 3,
        status: "idle",
        activeRunId: undefined,
        machine: { nodeId: "node-remote", name: "Remote Box" },
      } as unknown as ThreadCard);
      await flush();
      expect(container.querySelector("[data-changes-rollback-turn]")).toBeNull();

      // 5. A host that forwards the thread's panels and thread commands to its machine (host status remotePanels and
      // remoteThreadCommands; revert_checkpoint is in REMOTE_THREAD_OPS) offers Restore on the remote thread too.
      const statusSub = h.sent.find((f) => f.type === "subscribe_host_status");
      expect(statusSub?.type).toBe("subscribe_host_status");
      if (statusSub?.type === "subscribe_host_status") {
        await act(async () => h.emit({ type: "host_status", subId: statusSub.subId, remotePanels: true, remoteThreadCommands: true } as HostFrame));
      }
      await vi.waitFor(() =>
        expect(container.querySelector("[data-changes-rollback-turn]")?.getAttribute("data-changes-rollback-turn")).toBe("2"));

      unmountAtom();
      useCheckpointRollbackStore.getState().resetForTests();
    } finally {
      stopHost();
    }
  });

  it("applies the previewed checkpoint_restore planHash (not legacy revert_checkpoint) when confirmed from the Changes panel", async () => {
    const h = makeHarness();
    const threadId = "t-changes-plan-restore";
    const cwd = "/wt/changes-plan-1";
    const { installReviewHost, goat2DiffPreviewInput, reviewEnvironment } = await import("../state/review.ts");
    const { appAtomRegistry } = await import("../rpc/atomRegistry.ts");
    const { useCheckpointRollbackStore } = await import("../state/checkpointRollback.ts");
    const { demoWorld } = await import("../host/demoWorld.ts");

    const baseCard = Object.values(demoWorld().threads)[0]!.card;
    const idleCard = {
      ...baseCard,
      id: threadId,
      kind: "user" as const,
      status: "idle" as const,
      activeRunId: undefined,
      machine: undefined,
      workspace: { mode: "worktree", root: "/repo", worktreePath: cwd, branch: "feat", baseRef: "main", managed: true, preparation: "ready" },
    };

    const stopHost = installReviewHost(h.client);
    try {
      useDiffPanelStore
        .getState()
        .selectTurn(scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId)), LATEST_TURN);

      await act(async () => {
        root.render(
          <HostProvider value={{ client: h.client, now: () => new Date(), desktop: false, build: null }}>
            <V1ChangesSurface threadId={threadId} cwd={cwd} visible />
          </HostProvider>,
        );
      });
      await flush();

      const statusSub = h.sent.find((f) => f.type === "subscribe_host_status");
      expect(statusSub?.type).toBe("subscribe_host_status");
      if (statusSub?.type === "subscribe_host_status") {
        await act(async () => h.emit({ type: "host_status", subId: statusSub.subId, checkpointRestorePlan: true } as HostFrame));
      }
      const cardSub = h.sent.find((f) => f.type === "subscribe_cards");
      const baseCardSeq = idleCard.cardSeq ?? 1;
      if (cardSub?.type === "subscribe_cards") {
        await act(async () => {
          h.emit({ type: "card_changed", subId: cardSub.subId, card: { ...idleCard, cardSeq: baseCardSeq + 1 } as unknown as ThreadCard });
          h.emit({
            type: "cards_caught_up",
            subId: cardSub.subId,
            cursor: { epoch: 1, cardSeq: baseCardSeq + 1 },
          } as unknown as HostFrame);
        });
        await flush();
      }

      const input = goat2DiffPreviewInput({ cwd, threadId, scope: "turn", ignoreWhitespace: true });
      const atom = reviewEnvironment.diffPreview({ environmentId: GOAT2_ENVIRONMENT_ID, input });
      const unmountAtom = appAtomRegistry.mount(atom);
      const diffReq = [...h.sent].reverse().find((f) => f.type === "vcs_diff" && f.scope === "turn");
      expect(diffReq?.type).toBe("vcs_diff");
      if (diffReq?.type === "vcs_diff") {
        await act(async () => {
          h.emit({
            type: "vcs_diff",
            reqId: diffReq.reqId,
            threadId,
            diff: {
              scope: "turn",
              state: "ready",
              turn: 2,
              runId: "r-plan-2",
              from: "1".repeat(40),
              to: "2".repeat(40),
              files: FILES,
              totals: { count: 2, additions: 19, deletions: 2 },
              turns: [{ turn: 2, runId: "r-plan-2", status: "ready", capturedAt: "2026-12-13T00:00:00Z" }],
              restoreSafety: { externalEditCount: 0, externalEditPaths: [], truncated: false },
            },
          });
        });
      }
      await flush();

      const restoreBtn = container.querySelector<HTMLButtonElement>('[data-changes-rollback-turn="2"]');
      expect(restoreBtn).not.toBeNull();
      await act(async () => {
        restoreBtn?.click();
      });
      await flush();

      const previewReq = [...h.sent].reverse().find((f) => f.type === "checkpoint_restore" && f.dryRun === true);
      expect(previewReq?.type).toBe("checkpoint_restore");
      if (previewReq?.type === "checkpoint_restore") {
        await act(async () => {
          h.emit({
            type: "checkpoint_restore",
            reqId: previewReq.reqId,
            threadId,
            answer: {
              status: "planned",
              plan: {
                checkpointId: "turn:2",
                targetCommit: "a".repeat(40),
                created: [],
                modified: [{ path: "src/a.ts" }],
                deleted: [],
                unifiedDiff: "--- a/src/a.ts\n+++ b/src/a.ts\n",
                dirtyConflicts: [],
                planHash: "b".repeat(64),
              },
            },
          } as HostFrame);
        });
      }
      await flush();

      const confirmBtn = document.querySelector<HTMLButtonElement>("[data-checkpoint-confirm-restore]");
      expect(confirmBtn).not.toBeNull();
      expect(confirmBtn?.disabled).toBe(false);
      await act(async () => {
        confirmBtn?.click();
      });
      await flush();

      const applyReq = [...h.sent].reverse().find((f) => f.type === "checkpoint_restore" && f.dryRun === false);
      expect(applyReq).toMatchObject({
        type: "checkpoint_restore",
        threadId,
        checkpointId: "turn:2",
        dryRun: false,
        expectedPlanHash: "b".repeat(64),
      });
      expect(h.sent.some((f) => f.type === "revert_checkpoint")).toBe(false);

      if (applyReq?.type === "checkpoint_restore") {
        await act(async () => {
          h.emit({
            type: "checkpoint_restore",
            reqId: applyReq.reqId,
            threadId,
            answer: {
              status: "restored",
              redoId: "c".repeat(40),
              planHash: "b".repeat(64),
              created: 0,
              modified: 1,
              deleted: 0,
            },
          } as HostFrame);
        });
      }
      await flush();

      expect(document.querySelector("[data-checkpoint-rollback-dialog]")).toBeNull();
      expect(useCheckpointRollbackStore.getState().undoByThread[threadId]).toMatchObject({
        redoId: "c".repeat(40),
        redoPhase: "restored",
        targetTurn: 2,
      });

      unmountAtom();
      useCheckpointRollbackStore.getState().resetForTests();
    } finally {
      stopHost();
    }
  });
});
