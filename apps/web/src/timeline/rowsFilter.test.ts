import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { withClientRuntimeImports } from "./testing/clientRuntimeImports.ts";
import { withEnglishInCode } from "./testing/interfaceWords.ts";
// P3-R for P3-A (owner exception 2026-11-30, PROVENANCE "adapted" row): v1's lifted MessagesTimeline.tsx takes one
// optional rowsFilter prop, applied once after deriveMessagesTimelineRows. The lift also adds turn-memory rendering
// for user messages and expanded work rows. Pin these exact adaptations and v1's work summary after filtering.
import { line, item } from "../host/fakeHost.ts";
import type { LogLine } from "../host/wire.ts";
import { projectGoat2Thread } from "./testing/projectGoat2Thread.ts";
import { deriveTimelineEntriesFromVisibleTurnItems } from "../session-logic.ts";
import { deriveMessagesTimelineRows, type MessagesTimelineRow } from "../components/chat/MessagesTimeline.logic.ts";
import { deriveTurnDiffSummaries, toTimelineTurnDiffSummaries } from "./turnDiffSummaries.ts";

// SHA-256 of v1 apps/web/src/components/chat/MessagesTimeline.tsx at the pin 916b5ccc1b2 (lane F's verbatim lift).
const V1_SHA256 = "ce0023ca35ce1f7a93010e895cf8acd673fb44c308d5b5857f545f18d14b2dc6";
const LIFTED = fileURLToPath(new URL("../components/chat/MessagesTimeline.tsx", import.meta.url));

// Stage 3 PR-4 renamed the lifted packages' specifiers @goat/<pkg> -> @goat2/<pkg> (packages/v1 moved to packages/),
// Stage 3 PR-6 named the web's alias answers by path when it flattened the lift, and Part 13 P13-2 points the scoped-key
// parser at its own client-runtime module, as P13-M1-A does the subagent runtime in @goat2/client. The modules the web alone used left
// @goat2/shared (devlogs 2026-12-27-web-v1-debt-shared-modules and 2026-12-27-anti-bloat-shared-reexports-v1-dupes); map them back before
// comparing with the GOAT 1 bytes.
const undoPackageRename = (source: string) =>
  source
    .replaceAll('"@goat2/client-runtime/environment/scoped"', '"@goat2/client-runtime/environment"')
    .replaceAll('"@goat2/client/runtime/state/subagentRuntime"', '"@goat2/client-runtime/state/subagentRuntime"')
    .replaceAll('"@goat2/client/codex-artifact-templates"', '"@goat2/shared/codexArtifactTemplates"')
    .replaceAll('"@goat2/client/chat-list"', '"@goat2/shared/chatList"')
    .replaceAll('"~/npm-shims/tanstack-react-router.tsx"', '"@tanstack/react-router"')
    .replace(/(["'])@goat2\/(contracts|shared|client-runtime|pen-protocol)(?=["'/])/g, "$1@goat/$2");

function withoutAdaptation(source: string): string {
  const cut = (s: string, from: string, to: string) => {
    if (!s.includes(from)) throw new Error("adaptation hunk not found: " + from.slice(0, 60));
    return s.replace(from, to);
  };
  let s = cut(source, "  useLayoutEffect,\n  useMemo,\n", "  useLayoutEffect,\n");
  // Audit of the desktop parity work (2026-12-24): the turn fold's ink is not thinned, so it reads above 4.5:1.
  s = cut(s, "text-work-log text-secondary-label tabular-nums", "text-work-log text-secondary-label/85 tabular-nums");
  // The app's own reduced motion setting (hooks/usePrefersReducedMotion.ts) decides with the system's.
  s = cut(s, 'import { usePrefersReducedMotion } from "~/hooks/usePrefersReducedMotion.ts";\nimport { prefersReducedMotion } from "~/lib/reducedMotion.ts";\n', 'import { useMediaQuery } from "~/hooks/useMediaQuery";\n');
  s = cut(s, "  const reducedMotion = usePrefersReducedMotion();\n", '  const prefersReducedMotion = useMediaQuery("(prefers-reduced-motion: reduce)");\n');
  s = cut(s, "    reducedMotion,\n", "    reducedMotion: prefersReducedMotion,\n");
  s = cut(s, "animated: !prefersReducedMotion(),", 'animated: !window.matchMedia("(prefers-reduced-motion: reduce)").matches,');
  // Stage 3 PR-3 (2026-12-11): verbatimModuleSyntax, so the type-only import says so.
  s = cut(s, 'import type { ExpandedImagePreview } from "./ExpandedImagePreview";\n', 'import { ExpandedImagePreview } from "./ExpandedImagePreview";\n');
  // Part 5 (2026-12-10): the changed-files card of a run that ended before any assistant text, under its end row.
  s = cut(s, 'import { RunEndChangedFilesRow } from "./RunEndChangedFilesRow";\n', "");
  s = cut(s, '      {row.kind === "event" || row.kind === "work" ? <RunEndChangedFilesRow row={row} /> : null}\n', "");
  // ART-UX (owner 2026-12-08): the artifact chip row after a turn's answer (TurnArtifactCards.tsx).
  s = cut(s, 'import { TurnThreadCardsRow } from "./TurnThreadCards";\nimport { TurnArtifactCardsRow } from "./TurnArtifactCards";\n', 'import { TurnThreadCardsRow } from "./TurnThreadCards";\n');
  // GOAT 2 adaptation: the bot chat's folded work results (timeline/BotWorkRow.tsx).
  s = cut(s, 'import { BotWorkRow } from "../../timeline/BotWorkRow.tsx";\n', "");
  s = cut(s, '                row.kind === "bot-work" ||\n', "");
  s = cut(s, '      data-bot-work-ids={row.kind === "bot-work" ? row.results.map((result) => result.messageId).join(" ") : undefined}\n', "");
  s = cut(s, '      {row.kind === "bot-work" ? <BotWorkRow row={row} /> : null}\n', "");
  s = cut(s, '                row.kind === "thread-cards" ||\n                row.kind === "artifact-cards" ||\n', '                row.kind === "thread-cards" ||\n');
  s = cut(s, '      {row.kind === "artifact-cards" ? <TurnArtifactCardsRow row={row} /> : null}\n', "");
  // Consecutive unresolved failed tool calls coalesce into one row with a ×N count badge.
  s = cut(s, "              displayLabel={row.displayLabel}\n              repeatCount={row.repeatCount}\n", "              displayLabel={row.displayLabel}\n");
  s = cut(s, "// Scroll position changes independently of the timeline rows and their contexts.\nfunction createMinimapPositionStore() {\n  let snapshot: { data: unknown; index: number | null; atEnd: boolean } = { data: null, index: null, atEnd: false };\n  const listeners = new Set<() => void>();\n  return {\n    getSnapshot: () => snapshot,\n    subscribe: (listener: () => void) => {\n      listeners.add(listener);\n      return () => { listeners.delete(listener); };\n    },\n    publish: (data: unknown, index: number | null, atEnd: boolean) => {\n      if (snapshot.data === data && snapshot.index === index && snapshot.atEnd === atEnd) return;\n      snapshot = { data, index, atEnd };\n      for (const listener of listeners) listener();\n    },\n  };\n}\n\n", "");
  s = cut(s, "  const minimapPosition = useMemo(() => createMinimapPositionStore(), [listIdentityKey]);", "  const [minimapCurrentIndex, setMinimapCurrentIndex] = useState<number | null>(null);\n  const [minimapAtEnd, setMinimapAtEnd] = useState(false);");
  s = cut(s, "    // The exact bottom, not the follow re-arm zone: Next can still scroll inside that zone.\n    minimapPosition.publish(\n      rows,\n      nextCurrentIndex,\n      viewport !== undefined &&\n        viewport.scrollHeight - viewport.scrollTop - viewport.clientHeight <= 1,\n    );", "    setMinimapCurrentIndex((current) =>\n      current === nextCurrentIndex ? current : nextCurrentIndex,\n    );\n    // The exact bottom, not the follow re-arm zone: Next can still scroll inside that zone.\n    setMinimapAtEnd(\n      viewport !== undefined &&\n        viewport.scrollHeight - viewport.scrollTop - viewport.clientHeight <= 1,\n    );");
  s = cut(s, "              positionSource={minimapPosition}\n              positionData={rows}\n              currentIndex={null}\n              atEnd={false}\n", "");
  s = cut(s, "              hitStripWidth={minimapHitStripWidth}\n", "              hitStripWidth={minimapHitStripWidth}\n              currentIndex={minimapCurrentIndex}\n              atEnd={minimapAtEnd}\n");
  s = cut(s, "  // oxlint-disable-next-line goat/react-effect-budget -- replacement rows need a fresh position even when geometry does not change\n  useLayoutEffect(() => {\n    scheduleMinimapRefresh();\n  }, [rows, scheduleMinimapRefresh]);\n", "");
  s = cut(s, `  // Row actions are invoked after commit; keep their identity while forwarding to
  // the current render's implementation. Optional actions still control visibility.
  const stableOpenPullRequest = useStableCallback(openPullRequest);
  const stableRevertToTurnCount = useStableCallback(onRevertToTurnCount);
  const stableForkFromRun = useStableCallback((...args: Parameters<NonNullable<typeof onForkFromRun>>) => onForkFromRun!(...args));
  const stableRollbackCheckpoint = useStableCallback(onRollbackCheckpoint);
  const stableRetryWorkspacePreparation = useStableCallback((...args: Parameters<NonNullable<typeof onRetryWorkspacePreparation>>) => onRetryWorkspacePreparation!(...args));
`, "");
  s = cut(s, "    onRevertToTurnCount: stableRevertToTurnCount,", "    onRevertToTurnCount,");
  s = cut(s, "    openPullRequest: stableOpenPullRequest,", "    openPullRequest,");
  s = cut(s, "    onForkFromRun: onForkFromRun ? stableForkFromRun : undefined,", "    onForkFromRun,");
  s = cut(s, "    onRollbackCheckpoint: stableRollbackCheckpoint,", "    onRollbackCheckpoint,");
  s = cut(s, "    onRetryWorkspacePreparation: onRetryWorkspacePreparation ? stableRetryWorkspacePreparation : null,", "    onRetryWorkspacePreparation: onRetryWorkspacePreparation ?? null,");
  s = cut(s, "  footer?: ReactNode;\n  /**\n   * GOAT 2 adaptation (P3-R for P3-A, recorded in scripts/v1-lift.d/timeline_render.txt): hides rows another GOAT 2\n   * surface already shows, after deriveMessagesTimelineRows and before row stabilization. Keep it a stable reference.\n   */\n  rowsFilter?: (rows: MessagesTimelineRow[]) => MessagesTimelineRow[];\n", "  footer?: ReactNode;\n");
  s = cut(s, "  footer = null,\n  rowsFilter,\n", "  footer = null,\n");
  s = cut(s, "  const filteredRows = useMemo(() => (rowsFilter ? rowsFilter(rawRows) : rawRows), [rawRows, rowsFilter]);\n  if (!findListReady && openingStart > 0 && filteredRows.length === 0) {\n    setOpeningFirstEntryId(allTimelineEntries[0]?.id ?? null);\n  }\n  const rows = useStableRows(filteredRows, listIdentityKey);\n", "  const rows = useStableRows(rawRows, listIdentityKey);\n");
  s = cut(s, "  readonly error: string | null;\n  readonly progressKey?: string | null;\n  readonly onLoadEarlier: (throughEntryId?: string) => void;\n", "  readonly error: string | null;\n  readonly onLoadEarlier: (throughEntryId?: string) => void;\n");
  s = cut(s, 'import { UserMessageTurnMemory, TurnMemoryViewContext, timelineMemoryKey, createTurnMemoryViewScheduler, selectTimelineMemoryKeys, useOptionalHostClient, useTimelineThreadId } from "./TurnMemoryDetails";\n', "");
  s = cut(s, `  const memoryClient = useOptionalHostClient();
  const memoryThreadId = useTimelineThreadId();
  const memoryScheduler = useMemo(() => memoryClient ? createTurnMemoryViewScheduler(memoryClient) : null, [memoryClient]);
  const memoryViewRef = useRef<{ scheduler: NonNullable<typeof memoryScheduler>; identity: string; threadId: string } | null>(null);
`, "");
  s = cut(s, '    if (!state) return;\n', '    if (!state || minimapItems.length === 0) {\n      return;\n    }\n');
  s = cut(s, `    if (memoryScheduler && memoryClient) {
      const bufferedRange = resolveTimelineMinimapVisibleRange({
        ...state, scroll: scroll - state.scrollLength, scrollLength: state.scrollLength * 3,
      });
      memoryScheduler.updateVisible(selectTimelineMemoryKeys(rows, visibleRange, bufferedRange,
        (row) => timelineMemoryKey(row, memoryClient, memoryThreadId)));
    }
    if (minimapItems.length === 0) return;
`, "");
  s = cut(s, `    const previous = memoryViewRef.current;
    if (previous && (previous.scheduler !== memoryScheduler || previous.identity !== listIdentityKey || previous.threadId !== memoryThreadId)) {
      previous.scheduler.endView();
      memoryViewRef.current = null;
    }
    if (!memoryViewRef.current && memoryScheduler && memoryThreadId && listRef.current) {
      memoryScheduler.beginView(memoryThreadId);
      memoryViewRef.current = { scheduler: memoryScheduler, identity: listIdentityKey, threadId: memoryThreadId };
    }
    if (restoringThreadPosition) memoryScheduler?.updateVisible([]);
    else scheduleMinimapRefresh();
  }, [listIdentityKey, memoryScheduler, memoryThreadId, restoringThreadPosition, scheduleMinimapRefresh]);`, `    if (!restoringThreadPosition) scheduleMinimapRefresh();
  }, [restoringThreadPosition, scheduleMinimapRefresh]);`);
  s = cut(s, `    if (list && memoryScheduler && memoryThreadId && !memoryViewRef.current) {
      memoryScheduler.beginView(memoryThreadId);
      memoryViewRef.current = { scheduler: memoryScheduler, identity: listIdentityKey, threadId: memoryThreadId };
    }
`, "");
  s = cut(s, '      memoryViewRef.current?.scheduler.endView();\n      memoryViewRef.current = null;\n', "");
  s = cut(s, `    let scrollIdleTimer: ReturnType<typeof setTimeout> | null = null;
    const onPassiveTimelineScroll = () => {
      if (!scrollNode) return;
      if (scrollNode.dataset.timelineScrolling !== "true") {
        scrollNode.dataset.timelineScrolling = "true";
      }
      if (scrollIdleTimer !== null) clearTimeout(scrollIdleTimer);
      scrollIdleTimer = setTimeout(() => {
        scrollIdleTimer = null;
        delete scrollNode.dataset.timelineScrolling;
      }, 120);
    };
    scrollNode?.addEventListener("scroll", onPassiveTimelineScroll, { passive: true });
`, "");
  s = cut(s, `      scrollNode?.removeEventListener("scroll", onPassiveTimelineScroll);
      if (scrollIdleTimer !== null) {
        clearTimeout(scrollIdleTimer);
        scrollIdleTimer = null;
      }
      if (scrollNode) delete scrollNode.dataset.timelineScrolling;
`, "");
  s = cut(s, `          <TurnMemoryViewContext value={memoryScheduler}>
            <AudioPreviewUnmountContext value={onAudioUnmount}>
              <TimelineRowContent row={item} />
            </AudioPreviewUnmountContext>
          </TurnMemoryViewContext>`, `          <AudioPreviewUnmountContext value={onAudioUnmount}>
            <TimelineRowContent row={item} />
          </AudioPreviewUnmountContext>`);
  s = cut(s, '{row.kind === "message" && row.message.role === "user" ? <><UserMessageRow row={row} />{row.showMemoryWork ? <UserMessageTurnMemory row={row} /> : null}</> : null}', '{row.kind === "message" && row.message.role === "user" ? <UserMessageRow row={row} /> : null}');
  // GOAT 2 Bot chat (lane BC 2026-12-07): a short conversation starts from the bottom (LegendList alignItemsAtEnd).
  s = cut(s, "  hideEmptyPlaceholder?: boolean;\n  /** GOAT 2 Bot chat: a short conversation starts from the bottom, right above the composer (LegendList alignItemsAtEnd). */\n  alignItemsAtEnd?: boolean;\n", "  hideEmptyPlaceholder?: boolean;\n");
  s = cut(s, "  hideEmptyPlaceholder = false,\n  alignItemsAtEnd = false,\n", "  hideEmptyPlaceholder = false,\n");
  s = cut(s, "              estimatedItemSize={90}\n              alignItemsAtEnd={alignItemsAtEnd}\n", "              estimatedItemSize={90}\n");
  // GOAT 2 Bot chat (Bot-Perf-UX-2): speaker gap and bubble group drawn from row data (timeline/botChatRhythm.ts).
  s = cut(s, '      data-message-role={row.kind === "message" ? row.message.role : undefined}\n      data-bot-gap={row.botRhythm?.gap}\n      data-bot-group={row.botRhythm?.group}\n      data-bot-group-meta={row.botRhythm?.metaHidden ? "hidden" : undefined}\n', '      data-message-role={row.kind === "message" ? row.message.role : undefined}\n');
  s = cut(s, '      {row.expanded && row.memoryUserRow ? <UserMessageTurnMemory row={row.memoryUserRow} /> : null}\n', "");
  // GOAT 2 adaptation: bind useTimelineEndPin to TimelineViewport, guard initialScrollAtEnd with liveFollowEnabled,
  // and expose data-timeline-ready once LegendList readiness settles.
  s = cut(
    s,
    "  const [timelineViewport, setTimelineViewport] = useState<TimelineViewport | null>(null);",
    "  const [timelineScrollNode, setTimelineScrollNode] = useState<HTMLElement | null>(null);",
  );
  s = cut(
    s,
    "    const scrollNode: HTMLElement | null = list?.getScrollableNode() ?? null;\n    registerTimeline?.(scrollNode);",
    "    const scrollNode: HTMLElement | null = list?.getScrollableNode() ?? null;\n    setTimelineScrollNode(scrollNode);\n    registerTimeline?.(scrollNode);",
  );
  s = cut(
    s,
    "    viewportRef.current = viewport;\n    setTimelineViewport(viewport);\n",
    "    viewportRef.current = viewport;\n",
  );
  s = cut(
    s,
    "      if (viewportRef.current === viewport) viewportRef.current = null;\n      setTimelineViewport((current) => (current === viewport ? null : current));\n",
    "      if (viewportRef.current === viewport) viewportRef.current = null;\n",
  );
  s = cut(
    s,
    "    scrollNode: timelineViewport?.scrollNode ?? null,\n    viewport: timelineViewport,\n",
    "    scrollNode: timelineScrollNode,\n",
  );
  s = cut(
    s,
    "                liveFollowEnabled &&\n                !findActive &&\n                citationRequest === null &&\n                rememberedPosition?.atEnd !== false",
    "                !findActive && citationRequest === null && rememberedPosition?.atEnd !== false",
  );
  s = cut(
    s,
    '              data-workspace-focus-default\n              data-timeline-ready={findListReady ? "true" : undefined}\n',
    "              data-workspace-focus-default\n",
  );
  // Auto top load (2026-12-12): scrolling up toward the top loads the earlier turns and holds the row being read
  // (useEarlierHistoryPrefetch.ts); the control learns whether the list can scroll and keeps its slot.
  s = cut(s, 'import { TimelineHistoryControl } from "./TimelineHistoryControl";\nimport { useEarlierHistoryPrefetch } from "./useEarlierHistoryPrefetch";\n', 'import { TimelineHistoryControl } from "./TimelineHistoryControl";\n');
  s = cut(
    s,
    "  // GOAT 2: scrolling up toward the top loads the earlier turns and holds the row being read (useEarlierHistoryPrefetch).\n  const earlierHistory = useEarlierHistoryPrefetch({\n    history: guardedHistoryControls,\n    identity: listIdentityKey,\n    ready: findListReady && !restoringThreadPosition && !findActive && !citationPositioning,\n    isPostSendGuarded,\n    oldestEntryId: allTimelineEntries[0]?.id ?? null,\n    listRef,\n  });\n",
    "",
  );
  s = cut(
    s,
    "      {earlierHistory.history ? <TimelineHistoryControl {...earlierHistory.history} /> : null}\n",
    "      {guardedHistoryControls ? <TimelineHistoryControl {...guardedHistoryControls} /> : null}\n",
  );
  s = cut(s, "    const detachEarlierHistory = viewport ? earlierHistory.attach(viewport) : undefined;\n", "");
  s = cut(s, "      detachViewport?.();\n      detachEarlierHistory?.();\n", "      detachViewport?.();\n");
  // RENDER-STABILITY-02: post-send scroll guard prevents transient scrollTop=0 frames from firing load-older or poisoning remembered scroll.
  s = cut(
    s,
    "  /** True during the post-send settle window so transient scrollTop=0 layout frames cannot trigger load-older or poison remembered scroll. */\n  isPostSendGuarded?: (() => boolean) | undefined;\n",
    "",
  );
  s = cut(s, "  liveFollowEnabled,\n  isPostSendGuarded,\n", "  liveFollowEnabled,\n");
  s = cut(
    s,
    "    if (liveFollowEnabled && isPostSendGuarded?.()) {\n      const scrollNode = listRef.current?.getScrollableNode();\n      if (scrollNode && scrollNode.scrollTop === 0 && scrollNode.scrollHeight > scrollNode.clientHeight) {\n        return;\n      }\n    }\n",
    "",
  );
  s = cut(
    s,
    "  const guardedHistoryControls: MessagesTimelineHistoryControls | undefined = historyControls\n    ? {\n        ...historyControls,\n        onLoadEarlier: (throughEntryId?: string) => {\n          if (isPostSendGuarded?.()) return;\n          historyControls.onLoadEarlier(throughEntryId);\n        },\n      }\n    : undefined;\n",
    "",
  );
  s = cut(
    s,
    "      {guardedHistoryControls ? <TimelineHistoryControl {...guardedHistoryControls} /> : null}\n",
    "      {historyControls ? <TimelineHistoryControl {...historyControls} /> : null}\n",
  );
  // UX audit R1 (#4193): the work-log rows are rebuilt when the UI language changes, so their summaries follow it.
  s = cut(s, 'import { useWebLocale } from "~/timeline/webI18n";\n', "");
  s = cut(s, "  const webLocale = useWebLocale();\n", "");
  s = cut(s, "useIncrementalTimelineRows(`${listIdentityKey}\\0${workspaceRoot ?? \"\"}\\0${webLocale}`", "useIncrementalTimelineRows(`${listIdentityKey}\\0${workspaceRoot ?? \"\"}`");
  // Opening hold (older pages that arrive before LegendList's opening scroll has laid out wait for onLoad).
  s = cut(s, "  timelineEntries: allTimelineEntries,\n", "  timelineEntries,\n");
  s = cut(s, `  const [findListReady, setFindListReady] = useState(false);
  // LegendList 3.3.5 opens at the end by retrying a scroll offset it measured before its first layout. Older
  // entries prepended in that window (the requests dock and the Inbox detail read older pages as a thread opens)
  // leave it scrolling back to that stale end, which reads as the reader scrolling up and releases follow. Until
  // the list has loaded it shows the entries from the one it opened with; the older ones follow on load, and from
  // then on maintainVisibleContentPosition keeps the visible rows in place.
  const [openingFirstEntryId, setOpeningFirstEntryId] = useState<TimelineEntry["id"] | null>(null);
  if (!findListReady && openingFirstEntryId === null && allTimelineEntries.length > 0) {
    setOpeningFirstEntryId(allTimelineEntries[0]!.id);
  }
  const openingStart =
    findListReady || openingFirstEntryId === null
      ? 0
      : allTimelineEntries.findIndex((entry) => entry.id === openingFirstEntryId);
  const timelineEntries = useMemo(
    () => (openingStart > 0 ? allTimelineEntries.slice(openingStart) : allTimelineEntries),
    [allTimelineEntries, openingStart],
  );
`, "");
  s = cut(s, "  const handleListLoad = () => {\n", "  const [findListReady, setFindListReady] = useState(false);\n  const handleListLoad = () => {\n");
  s = cut(s, "      // A list that mounts again opens again: hold older entries until it loads (openingFirstEntryId).\n      setFindListReady(false);\n      setOpeningFirstEntryId(null);\n", "");
  // Opening end target (LegendList 3.3.5 re-resolves it for 2 s after onLoad): initialScrollAtEnd turns off once loaded.
  s = cut(s, `  // LegendList 3.3.5 keeps its opening end target for up to 2 s after onLoad and re-resolves it when rows change.
  // Revealing the held older entries in that window can resolve it against the first page's stale end (2343 of
  // 92180 px in the owner-load thread) and release follow on a slow CPU. Once this list has loaded the thread it
  // opened, initialScrollAtEnd turns off, which drops that target on the next data change; from then on
  // maintainVisibleContentPosition and the end pin keep the place, as they do for later pages.
  const [loadedListIdentity, setLoadedListIdentity] = useState<string | null>(null);
`, "");
  s = cut(s, "    setFindListReady(true);\n    setLoadedListIdentity(listIdentityKey);\n", "    setFindListReady(true);\n");
  s = cut(s, "      setLoadedListIdentity(null);\n", "");
  s = cut(s, " &&\n                loadedListIdentity !== listIdentityKey\n", "\n");
  // Perf-R6a (2026-12-12): settled turns the host's replay folded keep a fold row that loads their work on open
  // (turnFolds.ts hostFoldedTurns, useDeferredWorkLoading's host branch).
  s = cut(s, 'import type { HostFoldedTurn } from "../../timeline/messages-timeline/turnFolds";\n', "");
  s = cut(s, "  /** Settled turns the host's replay folded (Perf-R6a), by run: each keeps a fold row that loads its work on open. */\n  hostFoldedTurns?: ReadonlyMap<RunId, HostFoldedTurn> | undefined;\n  /** Loads one host-folded turn's work (HostClient.expandFoldedTurn). */\n  onExpandHostFoldedTurn?: ((runId: RunId) => void) | undefined;\n", "");
  s = cut(s, "  historyControls,\n  hostFoldedTurns,\n  onExpandHostFoldedTurn,\n", "  historyControls,\n");
  s = cut(s, "    expandedRunIds: visibleExpandedRunIds,\n    hostFoldedTurns,\n", "    expandedRunIds: visibleExpandedRunIds,\n");
  s = cut(s, "    onToggleTurnFold,\n    onExpandHostFoldedTurn: onExpandHostFoldedTurn ?? null,\n", "    onToggleTurnFold,\n");
  // P14-2 (2026-12-12): resting on a collapsed host-folded turn's "Worked for" header for 120 ms loads its work ahead of
  // the click (hooks/useHoverPrefetch.ts; never on Save-Data, cellular or 3G and slower).
  s = cut(s, 'import { useHoverPrefetch } from "~/hooks/useHoverPrefetch";\n', "");
  s = cut(s, "  // A collapsed turn whose work the host's replay left out (and that is not loading or failed): resting on its\n  // \"Worked for\" header loads that work ahead of the click (P14-2), so the click opens it at once.\n  const hostFold = row.hostFold;\n  const prefetchable =\n    !row.expanded && hostFold !== undefined && !hostFold.loading && hostFold.error === null;\n  const prefetch = useHoverPrefetch(() => {\n    if (prefetchable) ctx.onExpandHostFoldedTurn?.(row.runId);\n  }, prefetchable);\n", "");
  s = cut(s, "        <button\n          {...prefetch}\n          type=\"button\"\n          aria-expanded={row.expanded}\n          data-scroll-anchor-ignore\n          onClick={toggle}\n", "        <button\n          type=\"button\"\n          aria-expanded={row.expanded}\n          data-scroll-anchor-ignore\n          onClick={toggle}\n");
  // Thread find (#5329, 2026-12-12): find keeps visible-content anchoring, so an older page find reads while it is
  // open does not push the rows under the reader down by the page's height.
  s = cut(s, "              // Find keeps the anchoring: an older page that find reads while it is open would\n              // otherwise push the rows under the reader down by the page's height.\n              maintainVisibleContentPosition={\n                citationPositioning ||\n", "              maintainVisibleContentPosition={\n                findActive ||\n                citationPositioning ||\n");
  // PRD Part 5-02 §2.5 A11 (2026-12-13): resting rows skip rendering off screen once laid out (timeline/rowVisibility.ts).
  // Wave 5D (2026-12-18): disarm live rows on rowVisibility + bounded visual restore mask on real thread switches.
  s = cut(s, 'import { armTimelineRowSkipping, disarmTimelineRowSkipping } from "../../timeline/rowVisibility";\n', "");
  s = cut(s, "  useContext,\n  useEffect,\n  useLayoutEffect,\n", "  useContext,\n  useLayoutEffect,\n");
  s = cut(s, "  const [restoreMaskExpired, setRestoreMaskExpired] = useState(false);\n", "");
  s = cut(s, "    setPositionedThreadKey(null);\n    setRestoreMaskExpired(false);\n    setSettlingListIdentity(listIdentityKey);\n", "    setPositionedThreadKey(null);\n    setSettlingListIdentity(listIdentityKey);\n");
  s = cut(
    s,
    `  // Bound the visual restore mask to real thread switches with rows so empty threads with
  // history/footer controls and unchanged-transcript identity upgrades (e.g. BotChat) stay visible.
  const firstRowId = rows[0]?.id ?? null;
  const lastRowId = rows[rows.length - 1]?.id ?? null;
  const [restoreMaskBounds, setRestoreMaskBounds] = useState<{
    readonly identity: string;
    readonly firstId: string | null;
    readonly lastId: string | null;
    readonly skipMaskForIdentity: string | null;
  }>(() => ({
    identity: listIdentityKey,
    firstId: firstRowId,
    lastId: lastRowId,
    skipMaskForIdentity: null,
  }));
  let skipRestoreMask = restoreMaskBounds.skipMaskForIdentity === listIdentityKey;
  if (restoreMaskBounds.identity !== listIdentityKey) {
    const unchangedTranscript =
      firstRowId !== null &&
      firstRowId === restoreMaskBounds.firstId &&
      lastRowId === restoreMaskBounds.lastId;
    skipRestoreMask = unchangedTranscript;
    setRestoreMaskBounds({
      identity: listIdentityKey,
      firstId: firstRowId,
      lastId: lastRowId,
      skipMaskForIdentity: unchangedTranscript ? listIdentityKey : null,
    });
  } else if (restoreMaskBounds.firstId !== firstRowId || restoreMaskBounds.lastId !== lastRowId) {
    setRestoreMaskBounds({
      identity: listIdentityKey,
      firstId: firstRowId,
      lastId: lastRowId,
      skipMaskForIdentity: restoreMaskBounds.skipMaskForIdentity,
    });
  }
  const needsRestoreMask =
    restoreReady &&
    citationRequest === null &&
    !skipRestoreMask &&
    (rememberedPosition?.atEnd === false || listOpenedOn !== listIdentityKey);
  const effectiveMaskExpired = identityChanged ? false : restoreMaskExpired;
  const maskingThreadRestore = needsRestoreMask && !effectiveMaskExpired;
  useEffect(() => {
    if (!needsRestoreMask) {
      setRestoreMaskExpired(false);
      return;
    }
    if (restoreMaskExpired) return;
` +
      `    // Wait for both elapsed time and enough animation frames for LegendList's 2-frame
    // runWhenReady + 2-frame settleListScroll to land, so a single slow frame under load
    // cannot reveal scrollTop=0 early; keep a hard wall-clock ceiling for paused rAF tabs.
    const startedAt = performance.now();
    let frameCount = 0;
    let rafId: number | null = null;
    const expire = () => {
      if (rafId !== null) {
        cancelAnimationFrame(rafId);
        rafId = null;
      }
      setRestoreMaskExpired(true);
    };
` +
      // discipline-allow: test-fixed-sleep verbatim MessagesTimeline adaptation string, not a test sleep
      "    const hardTimer = setTimeout(expire, 1500);\n" +
      `    const tick = () => {
      frameCount += 1;
      if (frameCount >= 6 && performance.now() - startedAt >= 250) {
        clearTimeout(hardTimer);
        rafId = null;
        setRestoreMaskExpired(true);
        return;
      }
      rafId = requestAnimationFrame(tick);
    };
    rafId = requestAnimationFrame(tick);
    return () => {
      clearTimeout(hardTimer);
      if (rafId !== null) cancelAnimationFrame(rafId);
    };
  }, [listIdentityKey, needsRestoreMask, restoreMaskExpired]);
`,
    "",
  );
  s = cut(s, '            // A11 row skipping (timeline/rowVisibility.ts), off while find reads rows or a citation is placed.\n            data-timeline-row-skip={findActive || citationPositioning ? undefined : ""}\n', "");
  s = cut(
    s,
    `  const isLiveTimelineRow = (item: MessagesTimelineRow) =>
    (item.kind === "message" && item.message.streaming) ||
    item.kind === "work-live" ||
    item.kind === "working" ||
    item.kind === "thinking" ||
    item.id === fullscreenAppRowId;
`,
    "",
  );
  s = cut(
    s,
    `        ref={isLiveTimelineRow(item) ? disarmTimelineRowSkipping : armTimelineRowSkipping}
        // Live rows keep rendering when off screen (timeline/rowVisibility.ts).
        data-row-live={isLiveTimelineRow(item) ? "" : undefined}
`,
    "",
  );
  s = cut(s, '              aria-busy={maskingThreadRestore ? "true" : undefined}\n', "");
  s = cut(s, '                maskingThreadRestore && "opacity-0",\n', "");
  // #6296: an answered user-input request keeps the preceding explanation outside the work fold too.
  s = cut(s, "  /** Request ids a person answered in the log, keyed like `openRequestIds`. Such a question keeps its preceding message too (#6296). */\n  answeredRequestIds?: ReadonlySet<string> | undefined;\n", "");
  s = cut(s, "  answeredRequestIds = EMPTY_OPEN_REQUEST_IDS,\n", "");
  for (const indent of ["        ", "        ", "    ", "          ", "    "]) {
    s = cut(s, `\n${indent}openRequestIds,\n${indent}answeredRequestIds,\n`, `\n${indent}openRequestIds,\n`);
  }
  // #6048: an open user-input request keeps the preceding explanation outside the work fold.
  s = cut(s, "const EMPTY_OPEN_REQUEST_IDS: ReadonlySet<string> = new Set();\n", "");
  s = cut(s, "  /** Request ids still open in the log, plus `runId/itemId` for each. A question keeps its preceding message while its id is here or it is answered. */\n  openRequestIds?: ReadonlySet<string> | undefined;\n", "");
  s = cut(s, "  openRequestIds = EMPTY_OPEN_REQUEST_IDS,\n", "");
  s = cut(s, "    ? timelineTurnFoldRunIdsByEntryId({\n        openRequestIds,\n", "    ? timelineTurnFoldRunIdsByEntryId({\n");
  s = cut(s, "      timelineTurnFoldRunIdsByEntryId({\n        openRequestIds,\n", "      timelineTurnFoldRunIdsByEntryId({\n");
  s = cut(s, "        timelineTurnFoldRunIdsByEntryId({\n          openRequestIds,\n", "        timelineTurnFoldRunIdsByEntryId({\n");
  s = cut(s, "    expandedRunIds: visibleExpandedRunIds,\n    openRequestIds,\n", "    expandedRunIds: visibleExpandedRunIds,\n");
  s = cut(s, "    contentInsetEndAdjustment,\n    openRequestIds,\n", "    contentInsetEndAdjustment,\n");
  // #6153: route Side Chat file/PR links to the parent thread's mounted right panel.
  s = cut(s, "  /** Scoped key of the thread that owns the mounted right panel (e.g. parent thread for a Side Chat). */\n  panelThreadKey?: string;\n", "");
  s = cut(s, "  routeThreadKey,\n  panelThreadKey,\n", "  routeThreadKey,\n");
  s = cut(
    s,
    "  const panelThreadRef = panelThreadKey ? parseScopedThreadKey(panelThreadKey) : citationThreadRef;\n  const openPullRequest = useOpenPrLink(panelThreadRef ?? undefined);\n",
    "  const openPullRequest = useOpenPrLink(citationThreadRef ?? undefined);\n",
  );
  s = cut(s, "    threadRef: citationThreadRef,\n    panelThreadRef,\n", "    threadRef: citationThreadRef,\n");
  // Quoted replies: a click on a sent message's quote scrolls to the quoted message (quote/revealMessage.ts).
  s = cut(s, 'import { revealMessage } from "../../quote/revealMessage.ts";\n', "");
  s = cut(s, "  type AssistantCitation,\n  type QuotedMessageView,\n", "  type AssistantCitation,\n");
  s = cut(s, "  const stableRevealMessage = useStableCallback((quote: QuotedMessageView) =>\n    revealMessage({ rows, quote, threadId: citationThreadRef?.threadId, list: listRef.current, container: timelineViewportElement, onNavigate: navigateTimeline, viewOffset: TIMELINE_MINIMAP_TARGET_OFFSET }));\n", "");
  s = cut(s, "    onRevealMessage: stableRevealMessage,\n", "");
  // Wave 1 frontend-layer cleanup: openPullRequestLink moved from L2-kit (src/lib) to web:shell (src/forge).
  s = cut(
    s,
    'import { useOpenPrLink } from "~/forge/openPullRequestLink";\n',
    'import { useOpenPrLink } from "~/lib/openPullRequestLink";\n',
  );
  return undoPackageRename(s);
}

describe("rowsFilter on v1 MessagesTimeline (recorded adaptation)", () => {
  it("attaches changed files only to the final assistant message after the run finishes", () => {
    const t = "2026-11-30T00:00:00.000Z";
    const done = (seq: number, id: string, body: Record<string, unknown> & { type: string }): LogLine =>
      line(seq, t, { type: "item.completed", runId: "r", engineLocator: null, item: item("t", "r", id, t, body as never) });
    const lines: LogLine[] = [
      line(1, t, { type: "run.started", runId: "r", inputIds: [], generation: 1, engineRef: null }),
      done(2, "comment", { type: "assistant_message", messageId: "comment", text: "Working", streaming: false, phase: "commentary" }),
      done(3, "edit", { type: "file_change", fileName: "README.md", additions: 2, deletions: 1 }),
      done(4, "final", { type: "assistant_message", messageId: "final", text: "Finished", streaming: false, phase: "final_answer" }),
    ];
    const rowsFor = (events: LogLine[]) => {
      const p = projectGoat2Thread({ threadId: "t", lines: events, streaming: {} });
      const entries = deriveTimelineEntriesFromVisibleTurnItems({ visibleTurnItems: p.visibleTurnItems, optimisticMessages: [] });
      return deriveMessagesTimelineRows({ timelineEntries: entries, isWorking: p.activeRunId !== null, runningRunId: p.activeRunId as never, turnDiffSummaries: toTimelineTurnDiffSummaries(deriveTurnDiffSummaries(p.visibleTurnItems, p.runs)), supportsConversationRollback: false, expandedRunIds: new Set() });
    };
    expect(rowsFor(lines).filter((row) => row.kind === "message" && row.assistantTurnDiffSummary)).toHaveLength(0);
    expect(rowsFor(lines).filter((row) => row.kind === "turn-fold")).toHaveLength(0);
    expect(rowsFor([...lines.slice(0, 3), line(5, t, { type: "run.finished", runId: "r", outcome: "completed" })]).filter((row) => row.kind === "message" && row.assistantTurnDiffSummary)).toHaveLength(0);
    expect(rowsFor([lines[0]!, done(2, "partial", { type: "assistant_message", messageId: "partial", text: "Working", streaming: false, phase: "partial_answer" }), lines[2]!, line(5, t, { type: "run.finished", runId: "r", outcome: "completed" })]).filter((row) => row.kind === "message" && row.assistantTurnDiffSummary)).toHaveLength(0);
    const interrupted = line(6, t, { type: "run.finished", runId: "r", outcome: "interrupted" });
    for (const events of [lines.slice(0, 3), lines.slice(0, 2)]) {
      const attached = rowsFor([...events, interrupted]).filter((row) => row.kind === "message" && row.assistantTurnDiffSummary);
      expect(attached.map((row) => row.kind === "message" ? row.message.id : null)).toEqual(["comment"]);
    }
    const afterFinal = done(5, "later", { type: "assistant_message", messageId: "later", text: "Continuing", streaming: false, phase: "commentary" });
    expect(rowsFor([...lines, afterFinal, interrupted]).filter((row) => row.kind === "message" && row.assistantTurnDiffSummary).map((row) => row.kind === "message" ? row.message.id : null)).toEqual(["later"]);
    const rows = rowsFor([...lines, line(5, t, { type: "run.finished", runId: "r", outcome: "completed" })]);
    expect(rows.filter((row) => row.kind === "message" && row.assistantTurnDiffSummary).map((row) => row.kind === "message" ? row.message.id : null)).toEqual(["final"]);
  });
  it("contains only the documented adaptations to the lifted file", () => {
    const stripped = withoutAdaptation(withClientRuntimeImports("MessagesTimeline.tsx", withEnglishInCode("MessagesTimeline.tsx", readFileSync(LIFTED, "utf8"))));
    expect(createHash("sha256").update(stripped).digest("hex")).toBe(V1_SHA256);
  });

  it("rejects an unrecognized change to the lifted file", () => {
    const source = withClientRuntimeImports("MessagesTimeline.tsx", withEnglishInCode("MessagesTimeline.tsx", readFileSync(LIFTED, "utf8")));
    const changed = source.replace('import { WorkLogBlock } from "./WorkLog";', 'import { WorkLogBlock } from "./UnexpectedWorkLog";');
    expect(changed).not.toBe(source);
    expect(createHash("sha256").update(withoutAdaptation(changed)).digest("hex")).not.toBe(V1_SHA256);
  });

  it("hiding the thread cards row after derivation keeps v1's 'created 1 thread' work summary", () => {
    const T = "2026-11-28T01:00:00.000Z";
    const at = (s: number) => new Date(Date.parse(T) + s * 1000).toISOString();
    const done = (seq: number, id: string, body: Record<string, unknown> & { type: string }): LogLine =>
      line(seq, at(seq), { type: "item.completed", runId: "r1", engineLocator: null, item: item("t", "r1", id, at(seq), body as never) });
    const lines: LogLine[] = [
      line(1, at(1), { type: "input.accepted", inputId: "i1", from: { kind: "user" }, mode: "followup", text: "go", clientRequestId: "c1" } as unknown as Parameters<typeof line>[2]),
      line(2, at(2), { type: "run.started", runId: "r1", inputIds: ["i1"], generation: 1, engineRef: null }),
      done(3, "fs", { type: "file_search", pattern: "Sidebar", results: [] }),
      done(4, "tc", { type: "thread_created", targetThreadId: "t2", targetRunId: null, targetProviderInstanceId: "codex", targetModel: "gpt-6.1-sol" }),
      done(90, "a1", { type: "assistant_message", messageId: "m-a1", text: "done", streaming: false }),
      line(91, at(91), { type: "run.finished", runId: "r1", outcome: "completed" }),
    ];
    const p = projectGoat2Thread({ threadId: "t", lines, streaming: {} });
    const entries = deriveTimelineEntriesFromVisibleTurnItems({ visibleTurnItems: p.visibleTurnItems, optimisticMessages: [] });
    const rows = deriveMessagesTimelineRows({ timelineEntries: entries, isWorking: false, turnDiffSummaries: [], supportsConversationRollback: false, expandedRunIds: new Set(["r1" as never]) });
    const filter = (r: MessagesTimelineRow[]) => r.filter((row) => (row.kind as string) !== "thread-cards");
    const shown = filter(rows);
    expect(rows.some((r) => (r.kind as string) === "thread-cards")).toBe(true);
    expect(shown.some((r) => (r.kind as string) === "thread-cards")).toBe(false);
    expect(shown.flatMap((r) => (r.kind === "work-toggle" ? [r.summary] : []))).toEqual(["Searched code 1 time and created 1 thread"]);
  });
});
