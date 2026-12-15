import type { EnvironmentId, GoatBotEventSubject } from "@goat2/contracts";
import type { ChannelResolveBotProposalInput } from "@goat2/contracts";
import { useNavigation } from "@react-navigation/native";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode, type RefObject } from "react";
import { Alert, Platform, ScrollView, View, type LayoutChangeEvent, type NativeSyntheticEvent } from "react-native";

import type { FeedEvents, FeedRow } from "../../../modules/goat-thread-feed/src/contract.ts";
import { GoatThreadFeedView, type GoatThreadFeedHandle } from "../../../modules/goat-thread-feed/src/GoatThreadFeedView.tsx";
import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { useSafeGT } from "../../i18n/safeGT";
import { tryCopyTextWithHaptic } from "../../lib/copyTextWithHaptic";
import { useStableCallback } from "../../lib/useStableCallback";
import { tryOpenExternalUrl } from "../../lib/openExternalUrl";
import { appAtomRegistry } from "../../state/atom-registry";
import { environmentThreadShells } from "../../state/threads";
import { useWorkspaceState } from "../../state/workspace";
import type { PullRefreshBinding } from "../../state/use-environment-pull-refresh";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import type { useGoatBotHistoryControls } from "./useGoatBotHistoryControls";
import { goatBotRenderKey } from "./goatBotChatRows";
import { goatBotTime } from "./GoatBotMessageParts";
import { openGoatBotFileLink } from "./goatBotFileLinks";
import { goatThreadFeedVisibleRangeAvailable } from "../../native/goatThreadFeedView";
import { goatBotNativeFeedViewAvailable } from "./goatBotNativeFeedView";
import {
  dispatchGoatBotNativeEvent,
  GoatBotFeedBatcher,
  goatBotNativeDocked,
  goatBotNativeAnswerId,
  goatBotNativeFilesId,
  createNativeChatMapper,
  goatBotNativeFeedTheme,
  type GoatBotNativeAction,
  type GoatBotNativeEvent,
  type GoatBotNativeEventContext,
  type GoatBotNativeHandlers,
} from "./goatBotNativeRowMapper";
import type { ThreadSelection } from "./goatBotScreenProps";
import type { GoatBotChatItem } from "./GoatBotUnreadMarker";
import { useGoatBotReplyText } from "./useGoatBotReplyText";

type Mode = "pending" | "native" | "rn";
type ProposalAction = Extract<GoatBotNativeAction, { readonly kind: "proposal" }>;

/** Sends that never reached the view (not attached yet, or the call threw) retried a frame apart before giving up. */
const UNDELIVERED_RETRIES = 60;
const RETRY_DELAY_MS = 16;
/** A batch the view has not answered within this long counts as not delivered (the view may never answer). */
const APPLY_TIMEOUT_MS = 5_000;
/** The strip of RN rows under the list never takes more than this share of the feed. */
const DOCK_MAX_HEIGHT = "45%";
/** What a chat on the RN feed maps: one array, so the mapper keeps its result across renders. */
const NO_ITEMS: ReadonlyArray<GoatBotChatItem> = [];

function isTerminalBackendUnavailableError(error: unknown): boolean {
  if (typeof error !== "object" || error === null) return false;
  const code = "code" in error ? (error as { code?: unknown }).code : undefined;
  if (code === "ERR_FEED_BACKEND_UNAVAILABLE") return true;
  const message = "message" in error ? (error as { message?: unknown }).message : undefined;
  return typeof message === "string" && message.includes("ERR_FEED_BACKEND_UNAVAILABLE");
}

export interface GoatBotNativeFeedProps {
  /** The RN feed (GoatBotScreen's LegendList), drawn whenever this chat cannot use the native one. */
  readonly fallback: (landing?: { index: number; viewOffset: number }) => ReactNode;
  readonly contentInsetTop: number;
  readonly handleRef: RefObject<GoatThreadFeedHandle | null>;
  readonly items: ReadonlyArray<GoatBotChatItem>;
  readonly environmentId: EnvironmentId | null;
  readonly threadId: string | null;
  readonly streaming: ReadonlySet<string>;
  /** Source thread of each reply still arriving, by row id (useMobileGoatBotSession streamingReplySources). */
  readonly streamingSources: ReadonlyMap<string, string>;
  readonly captions: ReadonlyMap<string, string>;
  /** Draws a chat row the RN way (GoatBotScreen's renderItem), for the open questions and failed sends docked below. */
  readonly renderDocked: (item: GoatBotChatItem) => ReactNode;
  readonly onSelectThread: (thread: ThreadSelection) => void;
  readonly onOpenEvent: (subject: GoatBotEventSubject) => (() => void) | undefined;
  readonly resolveProposal?: ((input: ChannelResolveBotProposalInput) => Promise<string | null>) | undefined;
  /** The screen needs the RN list (Find, an alert's row, the unread jump): go back to it for good. */
  readonly released: boolean;
  /** The native feed is (true) or is no longer (false) what this chat shows. */
  readonly onShownChange: (shown: boolean) => void;
  /** The feed keeps to its newest row (the user is at the end), as GoatBotScreen's at-end scroll reading. */
  readonly onPinnedChange: (pinned: boolean) => void;
  /** Visible item indexes reported from revision-matched native range events (for unread pill & seen). */
  readonly onViewableIndexes?: (indexes: ReadonlyArray<number>) => void;
  /** Empty feed space tap on the native list (to dismiss the software keyboard). */
  readonly onBackgroundTap?: () => void;
  readonly canPage: boolean;
  readonly history?: ReturnType<typeof useGoatBotHistoryControls>;
  readonly renderEarlier: (load: () => void) => ReactNode;
  readonly pullRefresh?: PullRefreshBinding | null | undefined;
  /** Drawn under the list: the progress line. */
  readonly footer: ReactNode;
}

function itemIndexForNativeRow(
  items: ReadonlyArray<GoatBotChatItem>,
  rowId: string,
): number {
  return items.findIndex((item) => {
    if (item.kind === "unread") return item.id === rowId;
    const key = goatBotRenderKey(item);
    return (
      key === rowId ||
      goatBotNativeAnswerId(key) === rowId ||
      goatBotNativeFilesId(key) === rowId
    );
  });
}

function nativeVisibleItemIndexes(
  items: ReadonlyArray<GoatBotChatItem>,
  firstRowId: string | null | undefined,
  lastRowId: string | null | undefined,
): ReadonlyArray<number> | null {
  if (!firstRowId || !lastRowId) return null;
  const firstIndex = itemIndexForNativeRow(items, firstRowId);
  const lastIndex = itemIndexForNativeRow(items, lastRowId);
  if (firstIndex < 0 || lastIndex < 0 || firstIndex > lastIndex) return null;
  const indexes: number[] = [];
  for (let index = firstIndex; index <= lastIndex; index += 1) {
    indexes.push(index);
  }
  return indexes;
}

class GoatBotNativeRangeTracker {
  activeGen = 0;
  acceptedRevision = 0;
  requiredDividerRevision = 0;
  currentHasUnread = false;
  currentDividerIndex = -1;
  items: ReadonlyArray<GoatBotChatItem> = [];
  onViewable: ((indexes: ReadonlyArray<number>) => void) | undefined = undefined;
  showing = false;
  latest: {
    readonly viewGen: number;
    readonly revision: number;
    readonly firstRowId: string | null | undefined;
    readonly lastRowId: string | null | undefined;
    delivered: boolean;
  } | null = null;

  sync(
    viewGen: number,
    items: ReadonlyArray<GoatBotChatItem>,
    onViewable: ((indexes: ReadonlyArray<number>) => void) | undefined,
    showing: boolean,
    hasUnread: boolean,
    dividerIndex: number,
  ): void {
    const viewChanged = showing && viewGen !== this.activeGen;
    if (viewChanged) {
      this.activeGen = viewGen;
      this.acceptedRevision = 0;
      this.latest = null;
      this.currentHasUnread = false;
      this.currentDividerIndex = -1;
      this.requiredDividerRevision = 0;
    }
    const barrierChanged =
      hasUnread && (viewChanged || !this.currentHasUnread || dividerIndex !== this.currentDividerIndex);
    this.items = items;
    this.onViewable = onViewable;
    this.showing = showing;
    this.currentHasUnread = hasUnread;
    this.currentDividerIndex = dividerIndex;
    if (barrierChanged) {
      // Wait for a batch dispatched with this unread divider; never let an older in-flight
      // no-divider batch clear this barrier when its ack arrives.
      this.requiredDividerRevision = Number.POSITIVE_INFINITY;
    } else if (!hasUnread) {
      this.requiredDividerRevision = 0;
    }
  }

  onBatchDispatched(viewGen: number, revision: number, hasUnread: boolean): void {
    if (viewGen !== this.activeGen) return;
    if (
      this.currentHasUnread &&
      hasUnread &&
      this.requiredDividerRevision === Number.POSITIVE_INFINITY
    ) {
      this.requiredDividerRevision = revision;
    }
  }

  onBatchAbandoned(viewGen: number, revision: number): void {
    if (viewGen !== this.activeGen) return;
    if (this.currentHasUnread && this.requiredDividerRevision === revision) {
      this.requiredDividerRevision = Number.POSITIVE_INFINITY;
    }
  }

  onBatchAccepted(viewGen: number, revision: number): void {
    if (viewGen !== this.activeGen) return;
    if (revision > this.acceptedRevision) this.acceptedRevision = revision;
    this.deliver();
  }

  onVisibleRange(
    viewGen: number,
    firstRowId: string | null | undefined,
    lastRowId: string | null | undefined,
    revision: number,
  ): void {
    if (viewGen !== this.activeGen) return;
    this.latest = {
      viewGen,
      revision,
      firstRowId,
      lastRowId,
      delivered: false,
    };
    this.deliver();
  }

  viewGone(hasUnread: boolean): void {
    this.activeGen = -1;
    this.acceptedRevision = 0;
    this.latest = null;
    this.currentHasUnread = hasUnread;
    this.currentDividerIndex = -1;
    this.requiredDividerRevision = hasUnread ? Number.POSITIVE_INFINITY : 0;
  }

  deliver(): void {
    if (!this.showing) return;
    const onViewable = this.onViewable;
    const event = this.latest;
    if (!onViewable || !event || event.delivered) return;
    if (event.viewGen !== this.activeGen) return;
    const required = this.requiredDividerRevision;
    const accepted = this.acceptedRevision;
    if (this.currentHasUnread && required === Number.POSITIVE_INFINITY) return;
    if (accepted < required) return;
    if (event.revision < required || event.revision > accepted) return;
    const indexes = nativeVisibleItemIndexes(this.items, event.firstRowId, event.lastRowId);
    if (indexes === null) return;
    event.delivered = true;
    onViewable(indexes);
  }
}

// A native answer or file strip belongs to one RN item. Run reply keys
// can be renumbered by a prepend, so resolve against the pre-load window.
function historyLanding(
  before: ReadonlyArray<GoatBotChatItem>,
  after: ReadonlyArray<GoatBotChatItem>,
  rowId: string,
  top: number,
) {
  const prior = before.findIndex((item) => {
    const key = goatBotRenderKey(item);
    return key === rowId || goatBotNativeAnswerId(key) === rowId || goatBotNativeFilesId(key) === rowId;
  });
  const old = before[prior];
  let index = after.findIndex((item) => item.id === old?.id);
  if (index < 0 && old?.kind === "day") {
    // The previous leading stamp can disappear when the day continues.
    index = after.findIndex((item) => item.id === before[prior + 1]?.id);
  }
  if (index < 0) index = after.findIndex((item) => goatBotRenderKey(item) === (old ? goatBotRenderKey(old) : rowId));
  return index < 0 ? undefined : { index, viewOffset: top };
}

/** Reads one streaming reply's live text (its RN row reads it the same way) and hands it to the feed. */
function LiveReplyText(props: {
  readonly environmentId: EnvironmentId | null;
  readonly threadId: string | null;
  readonly sourceThreadId: string;
  readonly itemId: string;
  readonly onText: (itemId: string, text: string | null) => void;
}) {
  const { itemId, onText } = props;
  const text = useGoatBotReplyText(props.environmentId, props.threadId, props.sourceThreadId, itemId);
  useEffect(() => {
    onText(itemId, text);
  }, [itemId, onText, text]);
  useEffect(() => () => onText(itemId, null), [itemId, onText]);
  return null;
}

/**
 * Sends the rows the feed should show, one batch at a time: rows that arrive while a batch is on its way replace
 * any still waiting, so a burst of tokens goes out as one append. A send that never reached the view is retried as a
 * whole window a frame later, a bounded number of times; repeated refused windows or a view that never answers give
 * up (onGiveUp) and the chat goes back to the RN feed.
 */
class GoatBotFeedSender {
  readonly #batcher = new GoatBotFeedBatcher();
  #wanted: ReadonlyArray<FeedRow> = [];
  #wantedHasUnread = false;
  #view: () => GoatThreadFeedHandle | null = () => null;
  #activeGen = -1;
  #drainId = 0;
  #inFlight: { readonly viewGen: number; readonly fromRevision: number; readonly revision: number } | null = null;
  #interruptedFromRevision: number | null = null;
  #busy = false;
  #undelivered = 0;
  #retry: ReturnType<typeof setTimeout> | null = null;
  #activeTimer: ReturnType<typeof setTimeout> | null = null;
  #disposed = false;

  constructor(
    readonly onGiveUp: () => void,
    readonly onFirstRow: (id: string | undefined) => void,
    readonly onBatchDispatched?: (viewGen: number, revision: number, hasUnread: boolean) => void,
    readonly onBatchAccepted?: (viewGen: number, revision: number, hasUnread: boolean) => void,
    readonly onBatchAbandoned?: (viewGen: number, revision: number) => void,
  ) {}

  /** Called from an effect: `view` reads the mounted native view's handle for `viewGen`. */
  send(
    viewGen: number,
    rows: ReadonlyArray<FeedRow>,
    hasUnread: boolean,
    view: () => GoatThreadFeedHandle | null,
  ): void {
    if (viewGen !== this.#activeGen) {
      this.#drainId += 1;
      if (this.#retry !== null) clearTimeout(this.#retry);
      this.#retry = null;
      if (this.#activeTimer !== null) clearTimeout(this.#activeTimer);
      this.#activeTimer = null;
      this.#activeGen = viewGen;
      this.#inFlight = null;
      this.#interruptedFromRevision = null;
      this.#busy = false;
      this.#undelivered = 0;
      this.#batcher.viewGone();
    }
    this.#wanted = rows;
    this.#wantedHasUnread = hasUnread;
    this.#view = view;
    if (!this.#disposed && !this.#busy && this.#retry === null) void this.#drain(viewGen);
  }

  /**
   * The feed unmounted or React `<Activity>` hid its effects: invalidate any outstanding drain so
   * stale completions/timeouts cannot mutate state, clear timers and pre-hide rows, and remember
   * any interrupted batch so `revive()` rolls back cleanly before the next `send()`.
   */
  dispose(): void {
    this.#disposed = true;
    this.#drainId += 1;
    this.#busy = false;
    this.#wanted = [];
    this.#wantedHasUnread = false;
    if (this.#inFlight !== null) {
      this.#interruptedFromRevision = this.#inFlight.fromRevision;
      this.onBatchAbandoned?.(this.#inFlight.viewGen, this.#inFlight.revision);
      this.#inFlight = null;
    }
    if (this.#retry !== null) clearTimeout(this.#retry);
    this.#retry = null;
    if (this.#activeTimer !== null) clearTimeout(this.#activeTimer);
    this.#activeTimer = null;
  }

  /**
   * Mounted/revealed again (`<Activity>` or StrictMode): roll back any interrupted batch, but
   * defer draining until the immediately following `send()` effect supplies the current rows (or
   * `viewGone()` runs on revocation/empty), so stale pre-hide `#wanted` rows are never published.
   */
  revive(): void {
    if (!this.#disposed) return;
    this.#disposed = false;
    if (this.#interruptedFromRevision !== null) {
      this.#batcher.notDelivered(this.#interruptedFromRevision);
      this.#interruptedFromRevision = null;
    }
  }

  /** The native view unmounted while the feed stays (an emptied chat): stop, and start over when it returns. */
  viewGone(): void {
    this.#drainId += 1;
    this.#activeGen = -1;
    this.#inFlight = null;
    this.#interruptedFromRevision = null;
    this.#busy = false;
    if (this.#retry !== null) clearTimeout(this.#retry);
    this.#retry = null;
    if (this.#activeTimer !== null) clearTimeout(this.#activeTimer);
    this.#activeTimer = null;
    this.#undelivered = 0;
    this.#wanted = [];
    this.#wantedHasUnread = false;
    this.#batcher.viewGone();
  }

  #isCurrent(viewGen: number, drainId: number): boolean {
    return !this.#disposed && this.#activeGen === viewGen && this.#drainId === drainId;
  }

  #notDelivered(viewGen: number, drainId: number, fromRevision: number, revision: number): void {
    if (!this.#isCurrent(viewGen, drainId)) return;
    this.onBatchAbandoned?.(viewGen, revision);
    this.#batcher.notDelivered(fromRevision);
    this.#undelivered += 1;
    if (this.#undelivered > UNDELIVERED_RETRIES) {
      this.onGiveUp();
      return;
    }
    // An idle chat sends nothing new, so try again shortly.
    this.#retry = setTimeout(() => {
      this.#retry = null;
      if (this.#isCurrent(viewGen, drainId) && !this.#busy) {
        void this.#drain(viewGen);
      }
    }, RETRY_DELAY_MS);
  }

  async #drain(viewGen: number): Promise<void> {
    if (this.#disposed || this.#activeGen !== viewGen) return;
    const drainId = (this.#drainId += 1);
    this.#busy = true;
    try {
      for (;;) {
        if (!this.#isCurrent(viewGen, drainId)) return;
        const wanted = this.#wanted;
        const hasUnread = this.#wantedHasUnread;
        const batch = this.#batcher.next(wanted);
        if (batch === null) return;
        this.onBatchDispatched?.(viewGen, batch.revision, hasUnread);
        const view = this.#view();
        if (view === null) {
          this.#notDelivered(viewGen, drainId, batch.fromRevision, batch.revision);
          return;
        }
        this.#inFlight = { viewGen, fromRevision: batch.fromRevision, revision: batch.revision };
        let result: Awaited<ReturnType<GoatThreadFeedHandle["applyRowBatch"]>>;
        let timer: ReturnType<typeof setTimeout> | null = null;
        try {
          result = await Promise.race([
            view.applyRowBatch(batch),
            new Promise<never>((_, reject) => {
              timer = setTimeout(() => reject(new Error("GoatThreadFeed did not answer")), APPLY_TIMEOUT_MS);
              this.#activeTimer = timer;
            }),
          ]);
        } catch (error) {
          if (timer !== null) {
            clearTimeout(timer);
            if (this.#activeTimer === timer) this.#activeTimer = null;
          }
          if (!this.#isCurrent(viewGen, drainId)) return;
          this.#inFlight = null;
          if (isTerminalBackendUnavailableError(error)) {
            this.onBatchAbandoned?.(viewGen, batch.revision);
            this.onGiveUp();
            return;
          }
          // The view may or may not have applied it; the window resent on top of fromRevision is refused with the
          // revision the view holds if it did, and the window after that lands.
          this.#notDelivered(viewGen, drainId, batch.fromRevision, batch.revision);
          return;
        }
        if (timer !== null) {
          clearTimeout(timer);
          if (this.#activeTimer === timer) this.#activeTimer = null;
        }
        if (!this.#isCurrent(viewGen, drainId)) return;
        this.#inFlight = null;
        this.#undelivered = 0;
        if (result.accepted) {
          this.#batcher.accepted();
          this.onFirstRow(wanted[0]?.id);
          this.onBatchAccepted?.(viewGen, result.revision, hasUnread);
          continue;
        }
        this.onBatchAbandoned?.(viewGen, batch.revision);
        this.#batcher.refused(result.revision);
        if (this.#batcher.gaveUp) {
          this.onGiveUp();
          return;
        }
      }
    } finally {
      if (this.#activeGen === viewGen && this.#drainId === drainId) {
        this.#inFlight = null;
        this.#busy = false;
      }
    }
  }
}

/**
 * GOAT Bot's chat on the native thread feed. Which feed a chat shows is chosen once, when
 * its first rows arrive, and only ever changes from native back to RN (a row only RN draws, a palette the native
 * theme refuses, refused batches, or the screen needing the RN list), so a chat never flips back and forth. Open
 * questions and failed sends are drawn by their own RN rows in a strip under the list.
 */
export function GoatBotNativeFeed(props: GoatBotNativeFeedProps) {
  const gt = useSafeGT();
  const navigation = useNavigation();
  const workspace = useWorkspaceState();
  const { themeVariables, appearance, mathRenderingEnabled } = useAppearancePreferences();
  const [mode, setMode] = useState<Mode>("pending");
  const [heldLiveText, setLiveText] = useState<ReadonlyMap<string, string>>(() => new Map());
  const [settledProposals, setSettledProposals] = useState<ReadonlySet<string>>(() => new Set());
  // Decisions on their way, checked and set in the tap itself, so a second tap before the next render is ignored.
  const [deciding] = useState(() => new Set<string>());
  const [mapChat] = useState(createNativeChatMapper);
  const [heldFirst, setHeldFirst] = useState<string>();
  const [failed, setFailed] = useState(false);
  const [rangeTracker] = useState(() => new GoatBotNativeRangeTracker());
  const [viewGenState, setViewGenState] = useState({ showing: false, gen: 0 });
  const [sender] = useState(
    () =>
      new GoatBotFeedSender(
        () => setFailed(true),
        setHeldFirst,
        (viewGen, revision, hasUnread) => rangeTracker.onBatchDispatched(viewGen, revision, hasUnread),
        (viewGen, revision) => rangeTracker.onBatchAccepted(viewGen, revision),
        (viewGen, revision) => rangeTracker.onBatchAbandoned(viewGen, revision),
      ),
  );
  const [atStart, setAtStart] = useState(false);
  const [height, setHeight] = useState(0);
  const [landing, setLanding] = useState<{ index: number; viewOffset: number }>();
  const anchor = useRef<{ rowId: string; top: number } | null>(null);
  const [page, setPage] = useState<ReadonlyArray<GoatBotChatItem> | null>(null);
  const preparing = useRef(false);
  const latestHistory = useRef(props.history);
  // oxlint-disable-next-line goat/react-effect-budget -- Ignore obsolete prepares after a cursor or loading transition.
  useLayoutEffect(() => {
    latestHistory.current = props.history;
  }, [props.history]);
  const {
    fallback,
    handleRef,
    items,
    environmentId,
    threadId,
    streaming,
    streamingSources,
    captions,
    renderDocked,
    onOpenEvent,
    onSelectThread,
    resolveProposal,
    released,
    onShownChange,
    onPinnedChange,
    onViewableIndexes,
    onBackgroundTap,
    history, canPage, pullRefresh,
    footer,
  } = props;
  const dividerIndex = useMemo(() => items.findIndex((item) => item.kind === "unread"), [items]);
  const hasUnread = dividerIndex >= 0;
  const canTrackVisibleRange = goatThreadFeedVisibleRangeAvailable();
  const needsRnUnread = !canTrackVisibleRange && hasUnread;

  // A reply's live text counts only while it still streams from its source, as its RN row reads it; once the source
  // is gone the committed row is the reply, even before the reader's cleanup has run.
  const liveText = new Map([...heldLiveText].filter(([itemId]) => streamingSources.has(itemId)));
  const theme = goatBotNativeFeedTheme(themeVariables, appearance.baseFontSize);
  const mapped = mapChat({
    items: mode === "rn" ? NO_ITEMS : items,
    liveText,
    streaming,
    captions,
    settledProposals,
    opensEvent: (subject) => onOpenEvent(subject) !== undefined,
    now: Date.now,
    labels: {
      newMessages: "New",
      contextCleared: gt("Context cleared"),
      botSessionReset: gt("Bot session reset"),
      accept: "Accept",
      dismiss: "Dismiss",
      artifact: gt("Artifact"),
      formatTime: goatBotTime,
    },
  });
  const docked = useMemo(() => items.filter(goatBotNativeDocked), [items]);
  const paging = history && (history.hasMoreHistory || history.loading || history.error !== null);
  // A same-day prepend can remove the leading stamp. Both native views
  // restore only if the old first row survives. Hand that page to RN.
  const first = mapped.rows[0]?.id;
  const changingStart = heldFirst !== undefined && first !== undefined && first !== heldFirst;
  const lostStart = page && changingStart && !mapped.rows.some((row) => row.id === heldFirst);
  // An earlier message from the same run can take a held reply's
  // run-relative key. Native would restore that key on the wrong item.
  const shiftedReply = useMemo(() => {
    if (!page || items === page) return false;
    const keys = new Map(items.map((item) => [item.id, goatBotRenderKey(item)]));
    return page.some((item) => item.kind === "bot" && keys.has(item.id) && keys.get(item.id) !== goatBotRenderKey(item));
  }, [items, page]);
  const drawable = mode !== "rn" && !failed && !released && !needsRnUnread && theme.ok && mapped.valid && (!paging || (canPage && first !== undefined)) &&
    !lostStart && !shiftedReply && mapped.fallback === null;
  const reserve = paging || (height > 0 && changingStart);
  const refresh = reserve ? null : pullRefresh;
  // Chosen when the first rows arrive (an empty chat shows the RN empty state); after that only native -> RN.
  // Unread chats stay native on builds with revision-tagged post-layout visible ranges; older binaries fall back to RN.
  if (mode === "pending" && (released || items.length > 0)) {
    setMode(drawable && goatBotNativeFeedViewAvailable() ? "native" : "rn");
  }
  // Capture the last visible position only on handoff. Position events
  // during scrolling must not render the whole chat.
  // oxlint-disable-next-line goat/react-effect-budget -- Native scroll events supply the landing for the replacement RN list.
  useLayoutEffect(() => {
    if (mode !== "native" || drawable) return;
    const held = anchor.current;
    if (held) setLanding(historyLanding(page ?? items, items, held.rowId, held.top));
    setMode("rn");
  }, [drawable, items, mode, page]);

  // A chat that empties (a reset) shows the RN empty state; its rows come back to the native list.
  const showing = mode === "native" && drawable && theme.ok && items.length > 0;
  // Advance the view generation synchronously whenever a replacement native view mounts so async
  // completions, timeouts, and visible-range callbacks from an earlier view instance are discarded.
  const viewGen =
    viewGenState.showing === showing
      ? viewGenState.gen
      : showing
        ? viewGenState.gen + 1
        : viewGenState.gen;
  if (viewGenState.showing !== showing) {
    setViewGenState({ showing, gen: viewGen });
  }
  // oxlint-disable-next-line goat/react-effect-budget -- Keep native visible-range matching synchronized with current items and divider presence.
  useLayoutEffect(() => {
    rangeTracker.sync(viewGen, items, onViewableIndexes, showing, hasUnread, dividerIndex);
  }, [dividerIndex, hasUnread, items, onViewableIndexes, rangeTracker, showing, viewGen]);
  useEffect(() => {
    onShownChange(showing);
  }, [onShownChange, showing]);
  useEffect(() => () => onShownChange(false), [onShownChange]);
  useEffect(() => {
    sender.revive();
    return () => sender.dispose();
  }, [sender]);
  // After the revive effect, so a development re-run of both sends again. Nothing is sent while the native view is
  // not shown (an emptied chat shows the RN empty state); a view that comes back starts from a whole window.
  useEffect(() => {
    if (showing) sender.send(viewGen, mapped.rows, hasUnread, () => handleRef.current);
    else {
      sender.viewGone();
      rangeTracker.viewGone(hasUnread);
      setHeldFirst(undefined);
      setPage(null);
      anchor.current = null;
    }
  }, [handleRef, hasUnread, mapped.rows, rangeTracker, sender, showing, viewGen]);

  const onText = useCallback((itemId: string, text: string | null) => {
    setLiveText((current) => {
      if (text === null ? !current.has(itemId) : current.get(itemId) === text) return current;
      const next = new Map(current);
      if (text === null) next.delete(itemId);
      else next.set(itemId, text);
      return next;
    });
  }, []);

  const machineLabel =
    workspace.environments.find((env) => env.environmentId === environmentId)?.environmentLabel ?? gt("Machine");
  // As GoatBotProposalCard: the buttons go away while the decision is on its way, and come back with an alert if it
  // fails. A card that expired since it was drawn, or one already decided here, takes no decision.
  async function decideProposal(proposal: ProposalAction, accept: boolean) {
    const id = proposal.proposalId;
    if (!resolveProposal || deciding.has(id) || settledProposals.has(id)) return;
    if (Date.parse(proposal.expiresAt) <= Date.now()) return;
    deciding.add(id);
    setSettledProposals((current) => new Set(current).add(id));
    let failure: string | null;
    try {
      failure = await resolveProposal({ proposalId: id, accept });
    } catch (error) {
      failure = error instanceof Error ? error.message : String(error);
    }
    deciding.delete(id);
    if (failure === null) return;
    setSettledProposals((current) => {
      const next = new Set(current);
      next.delete(id);
      return next;
    });
    Alert.alert("Couldn't resolve proposal", failure);
  }
  const handlers: GoatBotNativeHandlers = {
    openThread: onSelectThread,
    openExternal: (href) => void tryOpenExternalUrl(href, "markdown-link"),
    openFile: (target) => void openGoatBotFileLink(target),
    openArtifact: ({ artifactId, version }) => {
      if (environmentId === null) return;
      navigation.navigate("ArtifactViewer", {
        environmentId: String(environmentId),
        machineLabel,
        artifactId,
        ...(version === null ? {} : { version }),
      });
    },
    openEvent: (subject) => onOpenEvent(subject)?.(),
    resolveProposal: (proposal, accept) => void decideProposal(proposal, accept),
    copyCode: (code) => void tryCopyTextWithHaptic(code, { target: "code" }),
  };
  const context: GoatBotNativeEventContext = {
    environmentId,
    threadId,
    threadRefs: () => appAtomRegistry.get(environmentThreadShells.threadRefsAtom),
    actions: mapped.actions,
    linkRows: mapped.linkRows,
  };
  function route<Name extends keyof FeedEvents>(name: Name) {
    return (event: NativeSyntheticEvent<FeedEvents[Name]>) =>
      dispatchGoatBotNativeEvent({ name, payload: event.nativeEvent } as GoatBotNativeEvent, context, handlers);
  }

  const live =
    mode === "rn"
      ? null
      : [...streamingSources].map(([itemId, sourceThreadId]) => (
          <LiveReplyText
            key={itemId}
            environmentId={environmentId}
            threadId={threadId}
            sourceThreadId={sourceThreadId}
            itemId={itemId}
            onText={onText}
          />
        ));
  const requestEarlier = useStableCallback((manual: boolean) => {
    const view = handleRef.current;
    if (!view || preparing.current || !history?.hasMoreHistory || history.loading ||
        (!manual && (history.error !== null || history.cursor == null))) return;
    preparing.current = true;
    void view.prepareForHistory().then((held) => {
      preparing.current = false;
      // As on Thread, a layout without a visible row can be retried.
      // Switching to RN without a position would jump to the end.
      if (view !== handleRef.current || !held) return;
      const latest = latestHistory.current;
      if (!latest?.hasMoreHistory || latest.loading || latest.cursor !== history.cursor ||
          (!manual && latest.error !== null)) return;
      anchor.current = held;
      setPage(items);
      latest.onLoadEarlier();
    }, () => {
      preparing.current = false;
      if (view === handleRef.current) setFailed(true);
    });
  });
  if (mode === "native" && !drawable) return null;
  if (!showing) {
    return (
      <>
        {fallback(landing)}
        {live}
      </>
    );
  }
  const top = Platform.OS === "ios" ? props.contentInsetTop : 0;
  return (
    <>
      <View testID="goat-bot-native-feed" style={{ flex: 1 }}>
        <GoatThreadFeedView
          ref={handleRef}
          theme={{ ...theme.theme, mathRenderingEnabled }}
          contentInsetTop={top + (reserve ? height : 0)}
          {...(canPage ? {
            historyMode: paging ? "earlier" : refresh ? (refresh.refreshing ? "refreshing" : "refresh") : "none",
            onHistoryEdge: ({ nativeEvent }) => {
              setAtStart(nativeEvent.atStart);
              if (anchor.current) {
                anchor.current = { ...anchor.current, rowId: nativeEvent.rowId, top: nativeEvent.top };
              }
              if (nativeEvent.action === "earlier") requestEarlier(false);
              if (nativeEvent.action === "refresh" && refresh && !refresh.refreshing) refresh.onRefresh();
            },
          } : {})}
          style={{ flex: 1 }}
          // As the RN feed: a downward drag takes the keyboard with it on iOS; Android puts it away on any drag.
          keyboardDismissMode={Platform.OS === "ios" ? "interactive" : "onDrag"}
          keyboardLiftMode="whenAtEnd"
          onOpenFileLink={route("onOpenFileLink")}
          onOpenLink={route("onOpenLink")}
          onOpenThread={route("onOpenThread")}
          onOpenArtifact={route("onOpenArtifact")}
          onApprovalDecision={route("onApprovalDecision")}
          onSteer={route("onSteer")}
          onCopyCode={route("onCopyCode")}
          onScrollPositionChange={(event) => {
            if (event.nativeEvent.pinned) {
              anchor.current = null;
              setPage(null);
            }
            onPinnedChange(event.nativeEvent.pinned);
          }}
          onVisibleRangeChange={(event) => {
            const { firstRowId, lastRowId, revision } = event.nativeEvent;
            if (typeof revision !== "number") return;
            rangeTracker.onVisibleRange(viewGen, firstRowId, lastRowId, revision);
          }}
          onBackgroundTap={onBackgroundTap ? () => onBackgroundTap() : undefined}
        />
        {paging && history ? (
          <View
            style={{ position: "absolute", top, left: 0, right: 0, opacity: atStart ? 1 : 0 }}
            onLayout={(event: LayoutChangeEvent) => setHeight(event.nativeEvent.layout.height)}
            pointerEvents={atStart ? "box-none" : "none"}
            accessibilityElementsHidden={!atStart}
            importantForAccessibility={atStart ? "auto" : "no-hide-descendants"}
          >
            {props.renderEarlier(() => requestEarlier(true))}
          </View>
        ) : null}
        {Platform.OS === "android" && refresh?.refreshing ? (
          <View pointerEvents="none" style={{ position: "absolute", top, alignSelf: "center" }}>
            <AppActivityIndicator size="small" colorClassName="accent-icon-muted" />
          </View>
        ) : null}
        {docked.length > 0 ? (
          <ScrollView testID="goat-bot-native-dock" style={{ flexGrow: 0, maxHeight: DOCK_MAX_HEIGHT }}>
            {docked.map((item) => (
              <View key={goatBotRenderKey(item)} className="px-4">
                {renderDocked(item)}
              </View>
            ))}
          </ScrollView>
        ) : null}
        {footer}
      </View>
      {live}
    </>
  );
}
