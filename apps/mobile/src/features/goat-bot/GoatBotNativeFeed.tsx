import type { EnvironmentId, GoatBotEventSubject } from "@goat2/contracts";
import type { ChannelResolveBotProposalInput } from "@goat2/contracts";
import { useNavigation } from "@react-navigation/native";
import { useCallback, useEffect, useState, type ReactNode, type RefObject } from "react";
import { Alert, Platform, ScrollView, View, type NativeSyntheticEvent } from "react-native";

import type { FeedEvents, FeedRow } from "../../../modules/goat-thread-feed/src/contract.ts";
import { GoatThreadFeedView, type GoatThreadFeedHandle } from "../../../modules/goat-thread-feed/src/GoatThreadFeedView.tsx";
import { useSafeGT } from "../../i18n/safeGT";
import { tryCopyTextWithHaptic } from "../../lib/copyTextWithHaptic";
import { tryOpenExternalUrl } from "../../lib/openExternalUrl";
import { appAtomRegistry } from "../../state/atom-registry";
import { environmentThreadShells } from "../../state/threads";
import { useWorkspaceState } from "../../state/workspace";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import { goatBotRenderKey } from "./goatBotChatRows";
import { goatBotTime } from "./GoatBotMessageParts";
import { openGoatBotFileLink } from "./goatBotFileLinks";
import { goatBotNativeFeedViewAvailable } from "./goatBotNativeFeedView";
import {
  dispatchGoatBotNativeEvent,
  GoatBotFeedBatcher,
  goatBotNativeDocked,
  goatBotNativeFeedFallback,
  goatBotNativeFeedTheme,
  mapGoatBotNativeRows,
  type GoatBotNativeAction,
  type GoatBotNativeEvent,
  type GoatBotNativeEventContext,
  type GoatBotNativeHandlers,
  type GoatBotNativeRowCache,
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

export interface GoatBotNativeFeedProps {
  /** The RN feed (GoatBotScreen's LegendList), drawn whenever this chat cannot use the native one. */
  readonly fallback: ReactNode;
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
  /** The screen needs the RN list (Find, an alert's row, the unread jump, earlier history): go back to it for good. */
  readonly released: boolean;
  /** The native feed is (true) or is no longer (false) what this chat shows. */
  readonly onShownChange: (shown: boolean) => void;
  /** The feed keeps to its newest row (the user is at the end), as GoatBotScreen's at-end scroll reading. */
  readonly onPinnedChange: (pinned: boolean) => void;
  /** Drawn above the list: the Load earlier control. */
  readonly header: ReactNode;
  /** Drawn under the list: the progress line. */
  readonly footer: ReactNode;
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
  #view: () => GoatThreadFeedHandle | null = () => null;
  #busy = false;
  #undelivered = 0;
  #retry: ReturnType<typeof setTimeout> | null = null;
  #disposed = false;

  constructor(readonly onGiveUp: () => void) {}

  /** Called from an effect: `view` reads the mounted native view's handle. */
  send(rows: ReadonlyArray<FeedRow>, view: () => GoatThreadFeedHandle | null): void {
    this.#wanted = rows;
    this.#view = view;
    if (!this.#busy && this.#retry === null) void this.#drain();
  }

  /** The feed unmounted: nothing more is sent or retried. */
  dispose(): void {
    this.#disposed = true;
    if (this.#retry !== null) clearTimeout(this.#retry);
    this.#retry = null;
  }

  /** Mounted again (an effect re-run in development): sending resumes with what is wanted now. */
  revive(): void {
    if (!this.#disposed) return;
    this.#disposed = false;
    if (!this.#busy && this.#retry === null) void this.#drain();
  }

  /** The native view unmounted while the feed stays (an emptied chat): stop, and start over when it returns. */
  viewGone(): void {
    if (this.#retry !== null) clearTimeout(this.#retry);
    this.#retry = null;
    this.#undelivered = 0;
    this.#wanted = [];
    this.#batcher.viewGone();
  }

  #notDelivered(fromRevision: number): void {
    this.#batcher.notDelivered(fromRevision);
    this.#undelivered += 1;
    if (this.#undelivered > UNDELIVERED_RETRIES) {
      this.onGiveUp();
      return;
    }
    // An idle chat sends nothing new, so try again shortly.
    this.#retry = setTimeout(() => {
      this.#retry = null;
      if (!this.#disposed && !this.#busy) void this.#drain();
    }, RETRY_DELAY_MS);
  }

  async #drain(): Promise<void> {
    if (this.#disposed) return;
    this.#busy = true;
    try {
      for (;;) {
        const batch = this.#batcher.next(this.#wanted);
        if (batch === null) return;
        const view = this.#view();
        if (view === null) {
          this.#notDelivered(batch.fromRevision);
          return;
        }
        let result: Awaited<ReturnType<GoatThreadFeedHandle["applyRowBatch"]>>;
        let timer: ReturnType<typeof setTimeout> | null = null;
        try {
          result = await Promise.race([
            view.applyRowBatch(batch),
            new Promise<never>((_, reject) => {
              timer = setTimeout(() => reject(new Error("GoatThreadFeed did not answer")), APPLY_TIMEOUT_MS);
            }),
          ]);
        } catch {
          // The view may or may not have applied it; the window resent on top of fromRevision is refused with the
          // revision the view holds if it did, and the window after that lands.
          if (timer !== null) clearTimeout(timer);
          this.#notDelivered(batch.fromRevision);
          return;
        }
        if (timer !== null) clearTimeout(timer);
        if (this.#disposed) return;
        this.#undelivered = 0;
        if (result.accepted) {
          this.#batcher.accepted();
          continue;
        }
        this.#batcher.refused(result.revision);
        if (this.#batcher.gaveUp) {
          this.onGiveUp();
          return;
        }
      }
    } finally {
      this.#busy = false;
    }
  }
}

/**
 * GOAT Bot's chat on the native thread feed (mobile.feedBot = native). Which feed a chat shows is chosen once, when
 * its first rows arrive, and only ever changes from native back to RN (a row only RN draws, a palette the native
 * theme refuses, refused batches, or the screen needing the RN list), so a chat never flips back and forth. Open
 * questions and failed sends are drawn by their own RN rows in a strip under the list.
 */
export function GoatBotNativeFeed(props: GoatBotNativeFeedProps) {
  const gt = useSafeGT();
  const navigation = useNavigation();
  const workspace = useWorkspaceState();
  const { themeVariables, appearance } = useAppearancePreferences();
  const [mode, setMode] = useState<Mode>("pending");
  const [heldLiveText, setLiveText] = useState<ReadonlyMap<string, string>>(() => new Map());
  const [settledProposals, setSettledProposals] = useState<ReadonlySet<string>>(() => new Set());
  // Decisions on their way, checked and set in the tap itself, so a second tap before the next render is ignored.
  const [deciding] = useState(() => new Set<string>());
  const [cache] = useState<GoatBotNativeRowCache>(() => new WeakMap());
  const [sender] = useState(() => new GoatBotFeedSender(() => setMode("rn")));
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
    header,
    footer,
  } = props;

  // A reply's live text counts only while it still streams from its source, as its RN row reads it; once the source
  // is gone the committed row is the reply, even before the reader's cleanup has run.
  const liveText = new Map([...heldLiveText].filter(([itemId]) => streamingSources.has(itemId)));
  const theme = goatBotNativeFeedTheme(themeVariables, appearance.baseFontSize);
  const mapped = mapGoatBotNativeRows(
    {
      items,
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
    },
    cache,
  );
  const drawable = !released && theme.ok && mapped.valid && goatBotNativeFeedFallback(items, liveText) === null;
  // Chosen when the first rows arrive (an empty chat shows the RN empty state); after that only native -> RN. A chat
  // that opens with a "New" line stays on RN: its unread pill and seen marking need the RN list's viewability.
  const opensUnread = items.some((item) => item.kind === "unread");
  if (mode === "pending" && (released || items.length > 0)) {
    setMode(drawable && !opensUnread && goatBotNativeFeedViewAvailable() ? "native" : "rn");
  }
  else if (mode === "native" && !drawable) setMode("rn");

  // A chat that empties (a reset) shows the RN empty state; its rows come back to the native list.
  const showing = mode === "native" && theme.ok && items.length > 0;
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
    if (showing) sender.send(mapped.rows, () => handleRef.current);
    else sender.viewGone();
  }, [handleRef, mapped.rows, sender, showing]);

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
  if (!showing) {
    return (
      <>
        {fallback}
        {live}
      </>
    );
  }
  const docked = items.filter(goatBotNativeDocked);
  return (
    <>
      <View testID="goat-bot-native-feed" style={{ flex: 1 }}>
        {header}
        <GoatThreadFeedView
          ref={handleRef}
          theme={theme.theme}
          {...(Platform.OS === "ios" ? { contentInsetTop: props.contentInsetTop } : {})}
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
          onScrollPositionChange={(event) => onPinnedChange(event.nativeEvent.pinned)}
        />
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
