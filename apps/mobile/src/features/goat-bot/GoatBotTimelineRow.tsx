import {
  goatBotEventSubjectSpan,
  hasGoatBotMarkdown,
  type GoatBotAccent,
  type GoatBotReplyRepository,
  type GoatBotRow,
} from "@goat2/client-runtime/goatBot";
import {
  ChannelQuestionId,
  ChannelTaskId,
  type EnvironmentId,
  type GoatBotEventSubject,
} from "@goat2/contracts";
import { mediaMimeTypeFromExtension } from "@goat2/client/media-preview";
import { lazy, memo, Suspense, useCallback, useState, type ReactNode } from "react";
import { Pressable, Text, View } from "react-native";

import type { FilePreviewSource } from "../../components/FilePreviewModal.types";
import { isSessionClearedEntryId, SessionClearedDividerRow } from "../../components/SessionClearedDividerRow";
import { useScaledTextRole } from "../settings/appearance/useScaledTextRole";
import { MemoryReportLink } from "../settings/SettingsMemoryEntryPoints";
import type { GoatBotAnswerTarget } from "./GoatBotAnsweringChip";
import { GoatBotDayStamp } from "./GoatBotDayStamp";
import { GoatBotArtifactRow } from "./GoatBotArtifactRow";
import { GoatBotHtmlRenderRow } from "./GoatBotHtmlRender";
import { GoatBotLinkedText } from "./GoatBotLinkedText";
import { hasGoatBotLiveVisual } from "./goatBotLiveVisuals";
import { splitGoatBotReply } from "./goatBotReplyParts";
import { GoatBotMarkdown } from "./GoatBotMarkdown";
import { GoatBotMessageActions } from "./GoatBotMessageActions";
import {
  GoatBotBotCaption,
  GoatBotPersonCaption,
  GoatBotPersonPill,
  GoatBotQuestionCard,
  GoatBotReplyQuote,
  GoatBotUpdateLabel,
  goatBotRowGap,
  goatBotTime,
} from "./GoatBotMessageParts";
import { GoatBotReplyExecutionCaption } from "./GoatBotModelDock";
import { GoatBotProposalCard } from "./GoatBotProposalCard";
import { GoatBotReplyCards } from "./GoatBotReplyCards";
import { GoatBotReplyFiles } from "./GoatBotReplyFiles";
import { GoatBotTaskRow } from "./GoatBotTaskRow";
import { goatBotVisualScope } from "./goatBotChatRows";
import type { ThreadSelection } from "./goatBotScreenProps";
import { useGoatBotReplyText } from "./useGoatBotReplyText";

const LazyGoatBotUserAttachments = lazy(() =>
  import("./GoatBotUserAttachments").then((module) => ({
    default: module.GoatBotUserAttachments,
  })),
);

/** Text the reply splits into one table card, which has no message menu of its own. */
function isGoatBotTableText(text: string): boolean {
  const parts = splitGoatBotReply(text);
  return parts.length === 1 && parts[0]?.kind === "table";
}

function hasGoatBotMediaAttachment(
  attachments: ReadonlyArray<{ readonly type: string; readonly name: string }>,
): boolean {
  return attachments.some((file) => {
    if (file.type === "image") return true;
    const dot = file.name.lastIndexOf(".");
    if (dot < 0) return false;
    const mime = mediaMimeTypeFromExtension(file.name.slice(dot));
    return mime !== null && (mime.startsWith("image/") || mime.startsWith("video/"));
  });
}

export const GoatBotTimelineRow = memo(function GoatBotTimelineRow(props: {
  readonly row: GoatBotRow;
  readonly canSend: boolean;
  /** Sends an answer, to the task whose question offered it when the row names one. */
  readonly onSend: (
    answer: string,
    taskId?: ChannelTaskId,
    questionId?: ChannelQuestionId,
  ) => boolean;
  /** A question's Something else: the message box answers it, or takes a plain message. */
  readonly onSomethingElse?: ((target: GoatBotAnswerTarget | null) => void) | undefined;
  readonly onRetry: (key: string) => void;
  readonly onEdit?: ((key: string, text: string) => void) | undefined;
  readonly onDiscard?: (key: string) => void;
  readonly onSelectThread: (thread: ThreadSelection) => void;
  readonly resolveProposal?: Parameters<typeof GoatBotProposalCard>[0]["resolve"];
  /** Where an event line's routine or task opens; undefined leaves the line plain. */
  readonly onOpenEvent?: ((subject: GoatBotEventSubject) => (() => void) | undefined) | undefined;
  /** The environment whose bot history is shown; thread links in bot text open there. */
  readonly environmentId?: EnvironmentId | null;
  /** The shown conversation's thread, where a page the bot made (html.render) lives. */
  readonly threadId?: string | null;
  /** The shown conversation's workspace root, for workspace-relative and `~/` inline media. */
  readonly workspaceRoot?: string | null | undefined;
  /** Who the conversation belongs to; its name heads each run of bot messages. */
  readonly botName?: string;
  /** The bot's profile avatar, shown beside its name. */
  readonly profilePhoto?: ReactNode;
  readonly botEmoji?: string | null | undefined;
  /** A member bot's color, on its avatar beside an update; messages and controls stay neutral. */
  readonly accent?: GoatBotAccent | null | undefined;
  /** The reply is still arriving; it reads as a document only once it has finished. */
  readonly streaming?: boolean | undefined;
  /**
   * The source thread of a reply still arriving. Its row was built from items held through the
   * reply's plain streamed text, so the row reads that text live; null for every other row.
   */
  readonly liveSourceThreadId?: string | null | undefined;
  /** S5c-C2: what this reply ran on (confirmed facts only) and the caption's locale. */
  readonly execution?: { readonly text: string; readonly locale: "en" | "ko" } | undefined;
  /** Primitive form of `execution` so memoized rows avoid fresh object allocations per render. */
  readonly executionText?: string | undefined;
  readonly executionLocale?: "en" | "ko" | undefined;
  readonly onPressMediaPreview?: ((source: FilePreviewSource) => void) | undefined;
  /** A GenUI command proposal fills the composer without sending or executing it. */
  readonly onComposerPrefill?: ((command: string) => void) | undefined;
}) {
  const { canSend, onPressMediaPreview, onSend, environmentId, onSelectThread, streaming } = props;
  const conversationThreadId = props.threadId ?? null;
  const workspaceRoot = props.workspaceRoot ?? null;
  const liveText = useGoatBotReplyText(
    environmentId ?? null,
    props.threadId ?? null,
    props.row.kind === "bot" ? (props.liveSourceThreadId ?? null) : null,
    props.row.id,
  );
  const row = props.row.kind === "bot" && liveText !== null ? { ...props.row, text: liveText } : props.row;
  const botName = props.botName ?? "GOAT Bot";
  const bodyText = useScaledTextRole("body");
  const [nowMs] = useState(() => Date.now());
  const visualScopeId = row.kind === "bot" ? goatBotVisualScope(row) : undefined;
  const rowTone = row.kind === "bot" ? row.tone : undefined;
  const onVisualFollowUp = useCallback(
    (prompt: string) => {
      const trimmed = prompt.trim();
      if (trimmed) onSend(trimmed);
    },
    [onSend],
  );
  const renderText = useCallback(
    (text: string, repository?: GoatBotReplyRepository | null) =>
      hasGoatBotMarkdown(text) ? (
        <GoatBotMarkdown
          text={text}
          repository={repository}
          // The bubble's long press opens the message menu; Select text there picks part of it.
          // A table card and a live visual have no message menu, so they keep native selection.
          selectable={hasGoatBotLiveVisual(text) || isGoatBotTableText(text)}
          failed={rowTone === "failure"}
          environmentId={environmentId ?? null}
          threadId={conversationThreadId}
          workspaceRoot={workspaceRoot}
          onSelectThread={onSelectThread}
          onPressMediaPreview={onPressMediaPreview}
          streaming={streaming}
          visualScopeId={visualScopeId}
          onVisualFollowUp={canSend ? onVisualFollowUp : undefined}
          onComposerPrefill={canSend ? props.onComposerPrefill : undefined}
        />
      ) : (
        <Text
          // The bubble's long press offers Copy, Select text and Share; a native selection would
          // start under the same finger.
          className={rowTone === "failure" ? "text-danger-foreground" : "text-foreground"}
          style={bodyText}
          accessibilityLabel={rowTone === "failure" ? `Failed: ${text}` : undefined}
        >
          <GoatBotLinkedText text={text} repository={repository} />
        </Text>
      ),
    [
      bodyText,
      canSend,
      conversationThreadId,
      environmentId,
      onPressMediaPreview,
      onSelectThread,
      onVisualFollowUp,
      props.onComposerPrefill,
      rowTone,
      streaming,
      visualScopeId,
      workspaceRoot,
    ],
  );
  if (row.kind === "day") {
    return <GoatBotDayStamp at={row.at} nowMs={nowMs} formatTime={goatBotTime} />;
  }
  if (row.kind === "html-render") {
    return (
      <GoatBotHtmlRenderRow
        row={row}
        environmentId={props.environmentId ?? null}
        threadId={props.threadId ?? null}
      />
    );
  }
  if (row.kind === "artifact") {
    return <GoatBotArtifactRow row={row} environmentId={props.environmentId ?? null} />;
  }
  if (row.kind === "event") {
    if (isSessionClearedEntryId(row.id)) {
      return <SessionClearedDividerRow entryId={row.id} />;
    }
    if (row.botProposal) {
      return <GoatBotProposalCard card={row.botProposal} resolve={props.resolveProposal} />;
    }
    const subject = row.subject;
    const span = goatBotEventSubjectSpan(row);
    const open =
      subject === undefined || span === undefined ? undefined : props.onOpenEvent?.(subject);
    if (subject === undefined || span === undefined || open === undefined) {
      return (
        <Text accessibilityRole="text" className="my-2 text-center text-xs text-foreground-muted">
          {row.text}
        </Text>
      );
    }
    // The whole line is the target, so a thumb need not find the name in small type.
    return (
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={`${row.text}. Open ${subject.kind} ${subject.name}`}
        onPress={open}
        className="min-h-[44px] justify-center"
      >
        <Text className="text-center text-xs text-foreground-muted">
          {span.before}
          <Text className="text-foreground underline">{span.name}</Text>
          {span.after}
        </Text>
      </Pressable>
    );
  }
  const marginTop = goatBotRowGap(row.groupPosition);
  if (row.kind === "task") {
    // Only a server without task threads keeps work cards in the chat: nothing else lists them.
    return (
      <View className="gap-1.5" style={{ marginTop }}>
        <GoatBotTaskRow card={row.card} onSelectThread={props.onSelectThread} />
        <GoatBotBotCaption at={row.createdAt} groupPosition={row.groupPosition} />
      </View>
    );
  }
  if (row.kind === "user") {
    const time = goatBotTime(row.createdAt);
    const spoken = time ? `You, ${time}: ${row.text}` : `You: ${row.text}`;
    // A pill holding files keeps them separate for screen readers; its words then are their own
    // element with the same actions.
    const holdsFiles = row.attachments !== undefined && row.attachments.length > 0;
    const words = row.text ? (
      <Text
        // The element that speaks the words is the one around them, never a second stop.
        accessible={false}
        className="text-goat-person-message-foreground"
        style={bodyText}
      >
        {row.text}
      </Text>
    ) : null;
    return (
      <View className="items-end gap-1" style={{ marginTop }}>
        <GoatBotPersonPill
          actions={
            row.text
              ? { text: row.text, accessibilityLabel: holdsFiles ? undefined : spoken }
              : undefined
          }
        >
          <View className="gap-1">
            {words !== null && holdsFiles ? (
              <GoatBotMessageActions text={row.text} accessibilityLabel={spoken}>
                {words}
              </GoatBotMessageActions>
            ) : (
              words
            )}
            {row.attachments && row.attachments.length > 0 ? (
              props.environmentId != null &&
              props.onPressMediaPreview !== undefined &&
              hasGoatBotMediaAttachment(row.attachments) ? (
                <Suspense
                  fallback={row.attachments.map((file) => (
                    <Text
                      key={file.id}
                      numberOfLines={1}
                      className="text-goat-person-message-foreground"
                      style={{ opacity: 0.85, ...bodyText }}
                    >
                      {(file.type === "image" ? "Photo · " : "File · ") + file.name}
                    </Text>
                  ))}
                >
                  <LazyGoatBotUserAttachments
                    environmentId={props.environmentId}
                    messageId={row.id}
                    attachments={row.attachments}
                    bodyTextStyle={bodyText}
                    onPressPreview={props.onPressMediaPreview}
                  />
                </Suspense>
              ) : (
                row.attachments.map((file) => (
                  <Text
                    key={file.id}
                    numberOfLines={1}
                    className="text-goat-person-message-foreground"
                    style={{ opacity: 0.85, ...bodyText }}
                  >
                    {(file.type === "image" ? "Photo · " : "File · ") + file.name}
                  </Text>
                ))
              )
            ) : null}
          </View>
        </GoatBotPersonPill>
        <GoatBotPersonCaption
          row={row}
          botName={botName}
          canSend={props.canSend}
          onRetry={props.onRetry}
          onEdit={props.onEdit}
          onDiscard={props.onDiscard}
        />
      </View>
    );
  }
  const memory = row.memory ? <MemoryReportLink reference={row.memory} /> : null;
  const executionText = props.executionText ?? props.execution?.text;
  const executionLocale = props.executionLocale ?? props.execution?.locale ?? "en";
  // Words, plain or Markdown, take a long press for the menu with Copy, Select text and Share.
  const actionsText = row.text.trim() && !hasGoatBotLiveVisual(row.text) ? row.text : undefined;
  return (
    <View className="gap-1.5" style={{ marginTop }}>
      {row.firstInGroup && row.proactive ? (
        <GoatBotUpdateLabel
          at={row.createdAt}
          name={botName}
          profilePhoto={props.profilePhoto}
          emoji={props.botEmoji}
          accent={props.accent}
        />
      ) : null}
      {row.replyTo ? <GoatBotReplyQuote text={row.replyTo} /> : null}
      {row.options.length > 0 || row.answer !== undefined ? (
        <GoatBotQuestionCard
          row={row}
          canAnswer={props.canSend}
          actionsText={actionsText}
          onPick={(answer) =>
            props.onSend(
              answer,
              row.answerTaskId === undefined ? undefined : ChannelTaskId.make(row.answerTaskId),
              row.answerQuestionId === undefined
                ? undefined
                : ChannelQuestionId.make(row.answerQuestionId),
            )
          }
          onSomethingElse={
            props.onSomethingElse
              ? () =>
                  props.onSomethingElse?.(
                    row.answerTaskId === undefined
                      ? null
                      : {
                          rowId: row.id,
                          taskId: ChannelTaskId.make(row.answerTaskId),
                          ...(row.answerQuestionId === undefined
                            ? {}
                            : { questionId: ChannelQuestionId.make(row.answerQuestionId) }),
                          question: row.text,
                        },
                  )
              : undefined
          }
        >
          {renderText(row.text)}
          {memory}
        </GoatBotQuestionCard>
      ) : (
        <GoatBotReplyCards
          text={row.text}
          renderText={renderText}
          footer={memory}
          groupPosition={row.groupPosition}
          collapsible
          streaming={props.streaming}
          messageActions
        />
      )}
      <GoatBotReplyFiles text={row.text} />
      {executionText ? (
        <GoatBotReplyExecutionCaption text={executionText} locale={executionLocale} />
      ) : null}
      <GoatBotBotCaption at={row.createdAt} groupPosition={row.groupPosition} />
    </View>
  );
});
