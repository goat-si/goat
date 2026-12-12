// @vitest-environment jsdom
import { act, createElement, useRef } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";
import { EnvironmentId, MessageId, RunId, ThreadId } from "@goat2/contracts";
import type { NativeScrollEvent, NativeSyntheticEvent } from "react-native";

import {
  createHotShellStore,
  HOT_SHELL_SCHEMA_VERSION,
  type HotShellKvStore,
  type HotShellSnapshot,
} from "../../persistence/hot-shell-store";
import { deriveIsolatedFeedRowProps } from "./thread-feed/IsolatedFeedEntry";
import { useThreadFeedListData } from "./thread-feed/useThreadFeedListData";
import {
  ExistingThreadSettingsRouteProvider,
  useExistingThreadSettingsRoutePresentation,
  useExistingThreadSettingsRouteSession,
  type ExistingThreadSettingsRouteSession,
} from "./existing-thread-settings-route";
import { useGoatBotEarlierHistory } from "../goat-bot/useGoatBotEarlierHistory";

function makeSnapshot(draftText = ""): HotShellSnapshot {
  return {
    schemaVersion: HOT_SHELL_SCHEMA_VERSION,
    savedAt: 1_700_000_000_000,
    lastRoute: null,
    activeMachineId: "env-1",
    machines: [],
    cards: [],
    pinnedBots: [],
    inboxCounts: { needsYou: 0, unread: 0, pendingApprovals: 0 },
    cursors: {},
    composerDrafts: draftText ? { "env-1:thr-1": draftText } : {},
    outboxCount: 0,
  };
}

describe("Thread bottom async performance guards", () => {
  it("writes hot-shell snapshots via flushBatchAsync without calling synchronous setStringSync or repeated getStringSync", async () => {
    const backing = new Map<string, string>();
    const setStringSync = vi.fn((key: string, value: string) => {
      backing.set(key, value);
    });
    const getStringSync = vi.fn((key: string) => backing.get(key) ?? null);
    const flushBatchAsync = vi.fn(
      async (entries: ReadonlyArray<readonly [string, string | null]>) => {
        for (const [k, v] of entries) {
          if (v === null) backing.delete(k);
          else backing.set(k, v);
        }
      },
    );
    const kv: HotShellKvStore = {
      getStringSync,
      setStringSync,
      deleteKeySync: vi.fn(),
      clearAllSync: vi.fn(),
      flushBatchAsync,
    };

    const store = createHotShellStore(kv);
    await store.writeHotShellSnapshotAsync(makeSnapshot("typing fast"));

    expect(setStringSync).not.toHaveBeenCalled();
    expect(flushBatchAsync).toHaveBeenCalledTimes(1);

    // Subsequent sync reads hit the in-memory L0 cache with zero SQLite getStringSync calls.
    const cached = store.readHotShellSnapshotSync();
    expect(cached?.composerDrafts["env-1:thr-1"]).toBe("typing fast");
    expect(getStringSync).not.toHaveBeenCalled();
  });

  it("keeps listAppearanceData referentially stable across disclosureLayout changes while isolating pr-watch and report rows", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const container = document.createElement("div");
    const root = createRoot(container);

    const appearances: Array<object> = [];
    const extras: Array<object> = [];
    const formatMessageTime = () => "10:00";
    const resolveImageSource = (() => null) as unknown as Parameters<
      typeof useThreadFeedListData
    >[1]["resolveImageSource"];
    const workRowSizing = {
      textSizeKey: "md",
      fontSize: 13,
      lineHeight: 18,
    } as unknown as Parameters<typeof useThreadFeedListData>[1]["workRowSizing"];
    const markdownStyles = {} as unknown as Parameters<
      typeof useThreadFeedListData
    >[1]["markdownStyles"];
    const reviewCommentColors = {} as unknown as Parameters<
      typeof useThreadFeedListData
    >[1]["reviewCommentColors"];
    const sharedProps = {
      environmentId: EnvironmentId.make("env-1"),
      threadId: ThreadId.make("thr-1"),
      detailRef: { environmentId: EnvironmentId.make("env-1"), threadId: ThreadId.make("thr-1") },
      workspaceRoot: "/repo",
      threadTitle: "GOAT2GOAT",
      offline: false,
      preparingWorktree: false,
      dispatchingMessageId: null,
      onEditPendingMessage: null,
      onUseArtifactTemplate: undefined,
      skills: undefined,
      worktreeSetup: null,
      worktreeSetupDetails: null,
    } as unknown as Parameters<typeof useThreadFeedListData>[0];
    const setupDetails = { isOpen: false };
    const expandedWorkRows: Record<string, boolean> = {};

    function Probe(props: {
      readonly disclosureLayout: Parameters<typeof useThreadFeedListData>[1]["disclosureLayout"];
    }) {
      const { listAppearanceData, listExtraData } = useThreadFeedListData(sharedProps, {
        setupDetails,
        formatMessageTime,
        disclosureLayout: props.disclosureLayout,
        duoColumns: false,
        reduceMotion: false,
        workRowSizing,
        iconSubtleColor: "#888",
        markdownStyles,
        resolveImageSource,
        reviewCommentColors,
        themeAppearance: "dark",
        userBubbleColor: "#222",
        viewportWidth: 390,
        contentWidth: 358,
        workflowOpening: null,
        unsettledTurnId: null,
        copiedRowId: null,
        expandedWorkRows,
      });
      appearances.push(listAppearanceData);
      extras.push(listExtraData);
      return null;
    }

    try {
      await act(async () => {
        root.render(createElement(Probe, { disclosureLayout: null }));
      });
      await act(async () => {
        root.render(
          createElement(Probe, {
            disclosureLayout: {
              phase: "measuring",
              anchorIndex: 10,
              anchorKey: "run-fold:r1",
              deltaByKey: new Map(),
              durationMs: 220,
            } as unknown as Parameters<typeof useThreadFeedListData>[1]["disclosureLayout"],
          }),
        );
      });
      expect(appearances[0]).toBe(appearances[1]);
      expect(extras[0]).not.toBe(extras[1]);
    } finally {
      await act(async () => {
        root.unmount();
      });
    }

    // Verify pr-watch and report expansion keys are isolated per message row.
    const msgEntry = {
      type: "message" as const,
      id: "msg:m-1",
      message: { id: MessageId.make("m-1"), role: "user" as const, runId: RunId.make("r-1") },
    } as unknown as Parameters<typeof deriveIsolatedFeedRowProps>[0];
    const baseLookups = {
      failedRunIds: new Set<RunId>(),
      terminalAssistantMessageIds: new Set<string>(),
      compactionLabelsByEntryId: new Map(),
    };
    const closed = deriveIsolatedFeedRowProps(msgEntry, {
      ...baseLookups,
      expandedWorkRows: {},
    });
    const prWatchOpen = deriveIsolatedFeedRowProps(msgEntry, {
      ...baseLookups,
      expandedWorkRows: { "pr-watch:m-1": true },
    });
    const reportOpen = deriveIsolatedFeedRowProps(msgEntry, {
      ...baseLookups,
      expandedWorkRows: { "report:m-1:0": true },
    });
    const otherRowOpen = deriveIsolatedFeedRowProps(msgEntry, {
      ...baseLookups,
      expandedWorkRows: { "pr-watch:m-other": true, "report:m-other:0": true },
    });
    expect(closed.rowExpandedKey).toBe("");
    expect(otherRowOpen.rowExpandedKey).toBe("");
    expect(prWatchOpen.rowExpandedKey).not.toBe(closed.rowExpandedKey);
    expect(reportOpen.rowExpandedKey).not.toBe(closed.rowExpandedKey);
  });

  it("never re-renders mounted composers when ExistingThreadSettingsRouteProvider presents or clears a session", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const container = document.createElement("div");
    const root = createRoot(container);

    let composerRenders = 0;
    let observedOwnerId: string | null = null;
    let actionsRef: ReturnType<typeof useExistingThreadSettingsRoutePresentation> | null = null;

    function ComposerLeaf() {
      composerRenders += 1;
      actionsRef = useExistingThreadSettingsRoutePresentation();
      return null;
    }

    function SheetLeaf() {
      const session = useExistingThreadSettingsRouteSession();
      observedOwnerId = session?.ownerId ?? null;
      return null;
    }

    try {
      await act(async () => {
        root.render(
          createElement(
            ExistingThreadSettingsRouteProvider,
            null,
            createElement(ComposerLeaf),
            createElement(SheetLeaf),
          ),
        );
      });
      expect(composerRenders).toBe(1);
      expect(observedOwnerId).toBeNull();

      await act(async () => {
        actionsRef?.present({ ownerId: "thr-1" } as unknown as ExistingThreadSettingsRouteSession);
      });
      expect(observedOwnerId).toBe("thr-1");
      expect(composerRenders).toBe(1);

      await act(async () => {
        actionsRef?.clear("thr-1");
      });
      expect(observedOwnerId).toBeNull();
      expect(composerRenders).toBe(1);
    } finally {
      await act(async () => {
        root.unmount();
      });
    }
  });

  it("keeps GoatBot earlier-history MVCP off during programmatic bottom growth and mutually exclusive on user scroll-up", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const container = document.createElement("div");
    const root = createRoot(container);

    const latestRef: { current: ReturnType<typeof useGoatBotEarlierHistory> | null } = {
      current: null,
    };
    function Probe() {
      const hook = useGoatBotEarlierHistory({
        controls: undefined,
        threadKey: "bot:main",
        itemCount: 40,
      });
      const ref = useRef(hook);
      ref.current = hook;
      latestRef.current = hook;
      return null;
    }

    const scrollEvent = (y: number, contentHeight: number): NativeSyntheticEvent<NativeScrollEvent> =>
      ({
        nativeEvent: {
          contentOffset: { x: 0, y },
          contentSize: { width: 390, height: contentHeight },
          layoutMeasurement: { width: 390, height: 600 },
        },
      }) as unknown as NativeSyntheticEvent<NativeScrollEvent>;

    try {
      await act(async () => {
        root.render(createElement(Probe));
      });
      await act(async () => {
        latestRef.current?.onLoad();
        // Streaming content grows by 300pt without a user drag -> must NOT flip readingAboveEnd on.
        latestRef.current?.onScroll(scrollEvent(1000, 1900));
      });
      expect(latestRef.current?.readingAboveEnd).toBe(false);
      expect(latestRef.current?.maintainVisibleContentPosition).toBeUndefined();

      // Now user drags upward away from bottom -> readingAboveEnd turns ON (MVCP on, maintainScrollAtEnd off).
      await act(async () => {
        latestRef.current?.onScrollBeginDrag();
        latestRef.current?.onScroll(scrollEvent(800, 1900));
      });
      expect(latestRef.current?.readingAboveEnd).toBe(true);
      expect(latestRef.current?.maintainVisibleContentPosition).toEqual({ data: true, size: true });

      // Returning to bottom turns readingAboveEnd OFF again.
      await act(async () => {
        latestRef.current?.onScroll(scrollEvent(1300, 1900));
      });
      expect(latestRef.current?.readingAboveEnd).toBe(false);
      expect(latestRef.current?.maintainVisibleContentPosition).toBeUndefined();
    } finally {
      await act(async () => {
        root.unmount();
      });
    }
  });
});
