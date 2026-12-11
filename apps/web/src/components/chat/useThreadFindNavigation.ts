import type { LegendListRef } from "@legendapp/list/react";
import { useEffect, useEffectEvent, useRef, type RefObject } from "react";
import type { ThreadFindMatch } from "./threadFind";
import { useThreadFindHighlights } from "./threadFindHighlights";

const FIND_MATCH_VIEW_MARGIN = 96;
/** Jumps after the first when the match's row is still not on screen once one lands. */
const FIND_JUMP_RETRIES = 2;
const FIND_SCROLL_VIEWPORT_SELECTOR =
  'pre, .chat-markdown-table-container [data-slot="scroll-area-viewport"]';

type FindEntries = readonly { readonly id: string }[];

interface RevealInputs {
  readonly matchKey: string | null;
  readonly rowIndex: number;
  readonly entries: FindEntries;
  readonly listReady: boolean;
  readonly contentInsetEndAdjustment: number;
  readonly container: HTMLElement | null;
}

/**
 * Positioning bookkeeping that outlives a render: the pending jump and the
 * match already brought into view. Older pages that load while find is open
 * keep the reader's place through the list's visible-content anchoring, as
 * they do outside find, so this keeps no paging pin of its own: a second
 * correction on top of the list's moved the view by the page's height again.
 */
interface RevealState {
  positioning: { key: string; rowIndex: number; entries: FindEntries } | null;
  /** Jumps issued for the match in `positioning`, to bound retries. */
  jumps: number;
  settledMatch: string | null;
  activeRange: Range | null;
  revealedMatch: string | null;
}

/**
 * Brings the active match into view. Async continuations re-enter with the
 * inputs current by then, and stop once the match changes or the list unmounts.
 */
function revealThreadFindMatch(
  range: Range | null,
  inputs: RevealInputs,
  context: {
    readonly state: RevealState;
    readonly listRef: RefObject<LegendListRef | null>;
    readonly readInputs: () => RevealInputs;
  },
): void {
  const { state, listRef, readInputs } = context;
  const { matchKey, rowIndex, entries, listReady, contentInsetEndAdjustment, container } = inputs;
  state.activeRange = range;
  if (!matchKey) {
    state.positioning = null;
    state.settledMatch = null;
    state.revealedMatch = null;
    return;
  }
  const list = listRef.current;
  const stillCurrent = () =>
    list !== null && listRef.current === list && readInputs().matchKey === matchKey;
  const revealAgain = () => revealThreadFindMatch(state.activeRange, readInputs(), context);
  if (state.revealedMatch === matchKey) return;
  if (!listReady || rowIndex < 0) return;
  const materialize = () => {
    const previous = state.positioning;
    if (
      !list ||
      (previous?.key === matchKey && previous.rowIndex === rowIndex && previous.entries === entries)
    )
      return;
    // Activity can insert rows during LegendList layout; retarget pending jumps.
    const request = { key: matchKey, rowIndex, entries };
    state.jumps = previous?.key === matchKey ? state.jumps + 1 : 1;
    state.positioning = request;

    void list
      .scrollToIndex({
        index: rowIndex,
        animated: false,
        viewOffset: FIND_MATCH_VIEW_MARGIN,
      })
      .then(() => {
        if (state.positioning !== request || !stillCurrent()) return;
        state.settledMatch = matchKey;
        // A page that lands during the jump moves LegendList's anchor with the
        // jump's stale index, so the jump can end far from the row. Jump again
        // to where the row is now while its text is still off the DOM.
        if (!state.activeRange?.startContainer.isConnected && state.jumps <= FIND_JUMP_RETRIES) {
          state.positioning = { ...request, entries: [] };
          state.settledMatch = null;
          revealThreadFindMatch(null, readInputs(), context);
          return;
        }
        revealAgain();
      });
  };
  if (!range) {
    if (container) materialize();
    return;
  }

  for (
    let horizontalViewport = range.startContainer.parentElement?.closest<HTMLElement>(
      FIND_SCROLL_VIEWPORT_SELECTOR,
    );
    horizontalViewport;
    horizontalViewport = horizontalViewport.parentElement?.closest<HTMLElement>(
      FIND_SCROLL_VIEWPORT_SELECTOR,
    )
  ) {
    const rect = range.getBoundingClientRect();
    const viewport = horizontalViewport.getBoundingClientRect();
    if (rect.left < viewport.left) horizontalViewport.scrollLeft += rect.left - viewport.left - 16;
    else if (rect.right > viewport.right)
      horizontalViewport.scrollLeft += rect.right - viewport.right + 16;
  }
  const rect = range.getBoundingClientRect();
  const viewport = container?.getBoundingClientRect();
  if (!viewport || rect.height === 0) return;
  const margin = Math.min(
    FIND_MATCH_VIEW_MARGIN,
    Math.max(0, (viewport.height - contentInsetEndAdjustment - rect.height) / 2),
  );
  const top = viewport.top + margin;
  const bottom = viewport.bottom - margin - contentInsetEndAdjustment;
  const delta = rect.top < top ? rect.top - top : rect.bottom > bottom ? rect.bottom - bottom : 0;
  // A jump still in flight measures again once it lands; finishing here would
  // skip the pass that corrects where the jump really ended.
  if (state.positioning?.key === matchKey && state.settledMatch !== matchKey) return;
  state.revealedMatch = matchKey;
  const scrollNode = list?.getScrollableNode();
  if (Math.abs(delta) < 1 || !scrollNode) return;
  // The match's text is rendered, so its distance is measured: scroll the node
  // by it. A LegendList scrollTo would leave a pending target that its
  // visible-content anchoring re-resolves when an older page lands before the
  // scroll finishes, moving the view by the page's height a second time.
  const scrolledFrom = scrollNode.scrollTop;
  scrollNode.scrollTop = scrolledFrom + delta;
  // Rows that measure after the scroll can move the match again; measure once
  // more next frame, unless nothing moved (the scroll was already at its end).
  requestAnimationFrame(() => {
    if (!stillCurrent()) return;
    if (scrollNode.scrollTop === scrolledFrom && range.getBoundingClientRect().top === rect.top)
      return;
    state.revealedMatch = null;
    revealAgain();
  });
}

export function useThreadFindNavigation({
  container,
  query,
  match,
  navigationId,
  rowIndex,
  entries,
  listRef,
  contentInsetEndAdjustment,
  listReady,
  historyControls,
}: {
  container: HTMLElement | null;
  query: string;
  match: ThreadFindMatch | null;
  navigationId: number;
  rowIndex: number;
  entries: FindEntries;
  listRef: RefObject<LegendListRef | null>;
  contentInsetEndAdjustment: number;
  listReady: boolean;
  historyControls?:
    | {
        readonly hasMoreHistory: boolean;
        readonly loading: boolean;
        readonly error: string | null;
        readonly onLoadEarlier: (throughEntryId?: string) => void;
      }
    | undefined;
}) {
  const matchKey = match ? `${navigationId}:${query}:${match.entryId}:${match.occurrence}` : null;
  const stateRef = useRef<RevealState>({
    positioning: null,
    jumps: 0,
    settledMatch: null,
    activeRange: null,
    revealedMatch: null,
  });
  const readInputs = useEffectEvent((): RevealInputs => ({
    matchKey,
    rowIndex,
    entries,
    listReady,
    contentInsetEndAdjustment,
    container,
  }));
  const requestedPagesRef = useRef<{ key: string | null; pages: Set<string> }>({
    key: null,
    pages: new Set(),
  });
  useEffect(() => {
    if (requestedPagesRef.current.key !== matchKey)
      requestedPagesRef.current = { key: matchKey, pages: new Set() };
    if (
      !match ||
      !listReady ||
      rowIndex >= 0 ||
      entries.some((entry) => entry.id === match.entryId)
    )
      return;
    if (!historyControls?.hasMoreHistory || historyControls.loading || historyControls.error)
      return;
    const cursor = entries[0]?.id ?? "first";
    if (requestedPagesRef.current.pages.has(cursor)) return;
    requestedPagesRef.current.pages.add(cursor);

    historyControls.onLoadEarlier(match.entryId);
  }, [entries, historyControls, listReady, match, matchKey, rowIndex]);
  const reveal = useEffectEvent((range: Range | null, inputs: RevealInputs) =>
    revealThreadFindMatch(range, inputs, { state: stateRef.current, listRef, readInputs }),
  );

  useThreadFindHighlights({
    container,
    query,
    activeRowId: match?.entryId ?? null,
    activeOccurrence: match?.occurrence ?? 0,
    onActiveRange: (range) => reveal(range, readInputs()),
  });
  // Positioning also depends on the list: a loaded page or a shifted row must
  // retry the jump for the same selection. Declared after the highlight
  // effects so it reuses the range they just resolved.
  useEffect(() => {
    reveal(stateRef.current.activeRange, {
      matchKey,
      rowIndex,
      entries,
      listReady,
      contentInsetEndAdjustment,
      container,
    });
  }, [container, matchKey, rowIndex, entries, listReady, contentInsetEndAdjustment]);
}
