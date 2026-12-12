import type { BotProposalCard, ChannelQuestionId, EnvironmentId, GoatBotEventSubject } from "@goat2/contracts";
import { ChannelQuestionId as QuestionId, ChannelTaskId, type ChannelResolveBotProposalInput } from "@goat2/contracts";
import { useNavigation } from "@react-navigation/native";
import { useCallback, useEffect, useState, type ReactNode, type RefObject } from "react";
import { Alert, Platform, View, type NativeSyntheticEvent } from "react-native";

import type { FeedEvents, FeedRow } from "../../../modules/goat-thread-feed/src/contract.ts";
import { GoatThreadFeedView, type GoatThreadFeedHandle } from "../../../modules/goat-thread-feed/src/GoatThreadFeedView.tsx";
import { useSafeGT } from "../../i18n/safeGT";
import { tryCopyTextWithHaptic } from "../../lib/copyTextWithHaptic";
import { tryOpenExternalUrl } from "../../lib/openExternalUrl";
import { appAtomRegistry } from "../../state/atom-registry";
import { environmentThreadShells } from "../../state/threads";
import { useWorkspaceState } from "../../state/workspace";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import type { GoatBotAnswerTarget } from "./GoatBotAnsweringChip";
import { GoatBotPersonCaption, GoatBotQuestionCard, goatBotTime } from "./GoatBotMessageParts";
import { openGoatBotFileLink } from "./goatBotFileLinks";
import {
  dispatchGoatBotNativeEvent,
  GoatBotFeedBatcher,
  goatBotNativeFeedFallback,
  goatBotNativeFeedTheme,
  goatBotNativeFeedViewAvailable,
  mapGoatBotNativeRows,
  type GoatBotNativeEvent,
  type GoatBotNativeEventContext,
  type GoatBotNativeHandlers,
  type GoatBotNativeRowCache,
} from "./goatBotNativeRowMapper";
import type { ThreadSelection } from "./goatBotScreenProps";
import type { GoatBotChatItem } from "./GoatBotUnreadMarker";
import { useGoatBotReplyText } from "./useGoatBotReplyText";

type Mode = "pending" | "native" | "rn";

export interface GoatBotNativeFeedProps {
  /** The RN feed (GoatBotScreen's LegendList), drawn whenever this chat cannot use the native one. */
  readonly fallback: ReactNode;
  readonly handleRef: RefObject<GoatThreadFeedHandle | null>;
  readonly items: ReadonlyArray<GoatBotChatItem>;
  readonly environmentId: EnvironmentId | null;
  readonly threadId: string | null;
  readonly streaming: ReadonlySet<string>;
  /** Source thread of each reply still arriving, by row id (useMobileGoatBotSession streamingReplySources). */
  readonly streamingSources: ReadonlyMap<string, string>;
  readonly captions: ReadonlyMap<string, string>;
  readonly botName: string;
  readonly canSend: boolean;
  readonly onAnswer: (answer: string, taskId?: ChannelTaskId, questionId?: ChannelQuestionId) => boolean;
  readonly onSomethingElse?: ((target: GoatBotAnswerTarget | null) => void) | undefined;
  readonly onRetry: (key: string) => void;
  readonly onDiscard?: ((key: string) => void) | undefined;
  readonly onSelectThread: (thread: ThreadSelection) => void;
  readonly onOpenEvent: (subject: GoatBotEventSubject) => (() => void) | undefined;
  readonly resolveProposal?: ((input: ChannelResolveBotProposalInput) => Promise<string | null>) | undefined;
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
 * Sends the rows the feed should show, one batch at a time: later rows replace earlier ones still waiting, so a burst
 * of tokens goes out as one append. A send that never reached the view is resent as a whole window; repeated refused
 * windows give up (onGiveUp) and the chat goes back to the RN feed.
 */
class GoatBotFeedSender {
  readonly #batcher = new GoatBotFeedBatcher();
  #wanted: ReadonlyArray<FeedRow> = [];
  #view: () => GoatThreadFeedHandle | null = () => null;
  #busy = false;

  constructor(readonly onGiveUp: () => void) {}

  /** Called from an effect: `view` reads the mounted native view's handle. */
  send(rows: ReadonlyArray<FeedRow>, view: () => GoatThreadFeedHandle | null): void {
    this.#wanted = rows;
    this.#view = view;
    if (!this.#busy) void this.#drain();
  }

  async #drain(): Promise<void> {
    this.#busy = true;
    try {
      for (;;) {
        const batch = this.#batcher.next(this.#wanted);
        if (batch === null) return;
        const view = this.#view();
        if (view === null) {
          this.#batcher.notDelivered(batch.fromRevision);
          return;
        }
        let result: Awaited<ReturnType<GoatThreadFeedHandle["applyRowBatch"]>>;
        try {
          result = await view.applyRowBatch(batch);
        } catch {
          this.#batcher.notDelivered(batch.fromRevision);
          return;
        }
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
 * theme refuses, or refused batches), so a chat never flips back and forth. Open questions' answer buttons and failed
 * sends' Retry / Discard sit in an RN strip under the list.
 */
export function GoatBotNativeFeed(props: GoatBotNativeFeedProps) {
  const gt = useSafeGT();
  const navigation = useNavigation();
  const workspace = useWorkspaceState();
  const { themeVariables, appearance } = useAppearancePreferences();
  const [mode, setMode] = useState<Mode>("pending");
  const [liveText, setLiveText] = useState<ReadonlyMap<string, string>>(() => new Map());
  const [settledProposals, setSettledProposals] = useState<ReadonlySet<string>>(() => new Set());
  const [cache] = useState<GoatBotNativeRowCache>(() => new WeakMap());
  const [nowMs] = useState(Date.now);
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
    botName,
    canSend,
    onAnswer,
    onSomethingElse,
    onRetry,
    onDiscard,
    onOpenEvent,
    onSelectThread,
    resolveProposal,
    onShownChange,
    onPinnedChange,
    header,
    footer,
  } = props;

  const theme = goatBotNativeFeedTheme(themeVariables, appearance.baseFontSize);
  const mapped = mapGoatBotNativeRows(
    {
      items,
      liveText,
      streaming,
      captions,
      settledProposals,
      opensEvent: (subject) => onOpenEvent(subject) !== undefined,
      nowMs,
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
  const drawable = theme.ok && mapped.valid && goatBotNativeFeedFallback(items, liveText) === null;
  // Chosen when the first rows arrive (an empty chat shows the RN empty state); after that only native -> RN.
  if (mode === "pending" && items.length > 0) setMode(drawable && goatBotNativeFeedViewAvailable() ? "native" : "rn");
  else if (mode === "native" && !drawable) setMode("rn");

  useEffect(() => {
    onShownChange(mode === "native");
  }, [mode, onShownChange]);
  useEffect(() => () => onShownChange(false), [onShownChange]);
  useEffect(() => {
    if (mode === "native") sender.send(mapped.rows, () => handleRef.current);
  }, [handleRef, mapped.rows, mode, sender]);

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
    resolveProposal: (proposalId, accept) => void decideProposal(proposalId, accept),
    copyCode: (code) => void tryCopyTextWithHaptic(code, { target: "code" }),
  };
  // As GoatBotProposalCard: the buttons go away while the decision is on its way, and come back if it fails.
  async function decideProposal(proposalId: BotProposalCard["proposalId"], accept: boolean) {
    if (!resolveProposal) return;
    setSettledProposals((current) => new Set(current).add(proposalId));
    const failure = await resolveProposal({ proposalId, accept });
    if (failure === null) return;
    setSettledProposals((current) => {
      const next = new Set(current);
      next.delete(proposalId);
      return next;
    });
    Alert.alert("Couldn't resolve proposal", failure);
  }
  const context: GoatBotNativeEventContext = {
    environmentId,
    threadId,
    threadRefs: () => appAtomRegistry.get(environmentThreadShells.threadRefsAtom),
    actions: mapped.actions,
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
  if (mode !== "native" || !theme.ok) {
    return (
      <>
        {fallback}
        {live}
      </>
    );
  }
  const openQuestions = items.flatMap((item) => (item.kind === "bot" && item.options.length > 0 ? [item] : []));
  const failedSends = items.flatMap((item) => (item.kind === "user" && item.delivery.state === "failed" ? [item] : []));
  return (
    <>
      <View testID="goat-bot-native-feed" style={{ flex: 1 }}>
        {header}
        <GoatThreadFeedView
          ref={handleRef}
          theme={theme.theme}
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
        {openQuestions.length > 0 || failedSends.length > 0 ? (
          <View testID="goat-bot-native-dock" className="gap-2 px-4 pb-2">
            {openQuestions.map((row) => (
              <GoatBotQuestionCard
                key={row.id}
                row={row}
                canAnswer={canSend}
                onPick={(answer) =>
                  onAnswer(
                    answer,
                    row.answerTaskId === undefined ? undefined : ChannelTaskId.make(row.answerTaskId),
                    row.answerQuestionId === undefined ? undefined : QuestionId.make(row.answerQuestionId),
                  )
                }
                onSomethingElse={
                  onSomethingElse
                    ? () =>
                        onSomethingElse(
                          row.answerTaskId === undefined
                            ? null
                            : {
                                rowId: row.id,
                                taskId: ChannelTaskId.make(row.answerTaskId),
                                ...(row.answerQuestionId === undefined
                                  ? {}
                                  : { questionId: QuestionId.make(row.answerQuestionId) }),
                                question: row.text,
                              },
                        )
                    : undefined
                }
              >
                {null}
              </GoatBotQuestionCard>
            ))}
            {failedSends.map((row) => (
              <GoatBotPersonCaption
                key={row.id}
                row={row}
                botName={botName}
                canSend={canSend}
                onRetry={onRetry}
                onDiscard={onDiscard}
              />
            ))}
          </View>
        ) : null}
        {footer}
      </View>
      {live}
    </>
  );
}
