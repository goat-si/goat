import { filePreviewKind } from "@goat2/shared/filePreview";
import { shouldPreserveAssistantLineBreaks } from "~/lib/markdownPipeline.ts";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import { type RunId, type ThreadId, type TurnItemId } from "@goat2/contracts";
import {
  assistantReplyStatusBadge,
  canForkProjectedAssistantItem,
} from "@goat2/client/runtime/state/threadWorkflows";
import { memo, use, useState } from "react";
import {
  isFileAttachment,
  isImageAttachment,
  isVideoAttachment,
  type ChatMessage,
  type TurnDiffSummary,
} from "../../types";
import { MessageMediaGrid } from "./MessageMediaGrid";
import { InlineAudioPreview } from "../files/InlineAudioPreview";
import ChatMarkdown from "../ChatMarkdown";
import { DownloadIcon, EyeIcon, GitForkIcon, ReplyIcon } from "~/components/solar";
import { PierreEntryIcon } from "./PierreEntryIcon";
import { captureAssistantMessageOpening } from "~/lib/assistantTextSelection";
import { responseContextRecord } from "~/lib/composerContextRecords";
import { readResponseSubagents } from "~/state/responseSubagents";
import { stackedThreadToast, toastManager } from "../ui/toast";
import { replyHolderIsHeld, useReplyToResponseAvailable } from "./composerReply";
import { replyFromTimeline } from "./composerReplyTarget";
import { Button } from "../ui/button";
import { Spinner } from "../ui/spinner";
import { ProposedPlanCard } from "./ProposedPlanCard";
import { HtmlRenderFrame } from "../../timeline/deferredTimelineParts";
import { FeatureSlot } from "../../feature-slots/FeatureSlot.tsx";
import { MCP_APP_DEFAULT_HEIGHT } from "@goat2/client/mcp-app";
import { useWebT } from "../../i18n/index.ts";
import { ChangedFilesCard, useTurnDiffFromHost } from "./ChangedFilesTree";
import { useFileContextMenuHandler } from "../../fileContextMenu";
import {
  useAssistantMessageText,
  useProject,
  useQuietThreadShell,
  useThreadShell,
} from "../../state/entities";
import { MessageCopyButton } from "./MessageCopyButton";
import { ReadAloudButton, useIsReadAloudActive } from "../../speech/ReadAloudButton.tsx";
import { AssistantCitationSource } from "./AssistantCitationSource";
import { resolveAssistantMessageCopyState } from "./MessagesTimeline.logic";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../ui/tooltip";
import { cn } from "~/lib/utils";
import { useUiStateStore } from "~/uiStateStore";
import { formatChatTimestampTooltip, formatDayAwareTimestamp } from "../../timestampFormat";
import { useV2ItemSupport } from "../../state/v2ItemSupport";
import { TimelineRowCtx, TimelineRowActivityCtx, type TimelineRow } from "./timelineRowContext";
import { MESSAGE_HEADING_LEVEL, MessageAuthorHeading } from "./TimelineRowParts";
import { ChatMarkdownVisualScopeContext } from "./chatMarkdownVisualScope";
import { SavedArtifactChip } from "./TurnArtifactCards";
import "../../i18n/groups/threadView.ts";

export function AssistantTimelineRow({
  row,
}: {
  row: Extract<TimelineRow, { kind: "message" | "sent-message" }>;
}) {
  return row.kind === "sent-message" ? (
    <SentMessageTimelineRow text={row.text} />
  ) : (
    <AssistantMessageTimelineRow row={row} />
  );
}

function SentMessageTimelineRow({ text }: { text: string }) {
  const ctx = use(TimelineRowCtx);
  return (
    <div className="min-w-0 px-1 py-0.5">
      <MessageAuthorHeading>GOAT</MessageAuthorHeading>
      <div data-thread-find-text="true">
        <ChatMarkdown
          text={text}
          cwd={ctx.markdownCwd}
          threadRef={ctx.threadRef ?? undefined}
          panelThreadRef={ctx.panelThreadRef ?? undefined}
          lineBreaks={shouldPreserveAssistantLineBreaks(text)}
          skills={ctx.skills}
          headingLevelOffset={MESSAGE_HEADING_LEVEL}
          onUseArtifactTemplate={ctx.onUseArtifactTemplate}
          onRunShellCommand={ctx.onRunShellCommand}
          onImageExpand={ctx.onImageExpand}
        />
      </div>
    </div>
  );
}

function AssistantMessageTimelineRow({ row }: { row: Extract<TimelineRow, { kind: "message" }> }) {
  const t = useWebT();
  const ctx = use(TimelineRowCtx);
  // The timeline holds a streaming message's row while only its text grows.
  const liveText = useAssistantMessageText(
    row.message.streaming ? ctx.threadRef : null,
    row.projectedItem,
  );
  const text = liveText ?? row.message.text;
  const attachments = row.message.attachments ?? [];
  const assistantImages = attachments.filter(isImageAttachment);
  const assistantFiles = attachments.filter(isFileAttachment);
  const assistantVideos = assistantFiles.filter(isVideoAttachment);
  const assistantAudio = assistantFiles.filter(
    (file) => file.downloadable !== false && filePreviewKind(file) === "audio",
  );
  const otherAssistantFiles = assistantFiles.filter(
    (file) => !isVideoAttachment(file) && !assistantAudio.includes(file),
  );
  const hasAttachments =
    assistantImages.length > 0 ||
    assistantVideos.length > 0 ||
    assistantAudio.length > 0 ||
    otherAssistantFiles.length > 0;
  const messageText =
    text ||
    (row.message.streaming || row.suppressEmptyResponse || hasAttachments ? "" : "(empty response)");
  const isStreaming = Boolean(row.message.streaming);
  const computedLineBreaks = shouldPreserveAssistantLineBreaks(messageText);
  // RENDER-STABILITY-01: keep lineBreaks locked for the active streaming message so
  // MarkdownSource remarkPlugins never flip mid-stream and thrash memoized blocks.
  const [streamingLineBreaks, setStreamingLineBreaks] = useState<{
    readonly messageId: string;
    readonly value: boolean;
  } | null>(() =>
    isStreaming && messageText
      ? { messageId: row.message.id, value: computedLineBreaks }
      : null,
  );
  let lineBreaks = computedLineBreaks;
  if (isStreaming) {
    if (streamingLineBreaks !== null && streamingLineBreaks.messageId === row.message.id) {
      lineBreaks = streamingLineBreaks.value;
    } else if (messageText) {
      setStreamingLineBreaks({ messageId: row.message.id, value: computedLineBreaks });
      lineBreaks = computedLineBreaks;
    }
  } else if (streamingLineBreaks !== null) {
    setStreamingLineBreaks(null);
  }

  return (
    <>
      <div className="relative min-w-0 px-1 py-0.5" data-turn-media-gallery="">
        <MessageAuthorHeading>GOAT</MessageAuthorHeading>
        {messageText ? (
          <div data-thread-find-text="true">
            <AssistantCitationSource
              messageId={row.message.id}
              {...(ctx.threadRef ? { threadRef: ctx.threadRef } : {})}
              itemKey={row.id}
              request={ctx.citationRequest}
              listRef={ctx.listRef}
            >
              <ChatMarkdown
                text={messageText}
                renderInsights
                revealStreamingTail
                cwd={ctx.markdownCwd}
                threadRef={ctx.threadRef ?? undefined}
                panelThreadRef={ctx.panelThreadRef ?? undefined}
                isStreaming={isStreaming}
                streamingId={row.message.id}
                lineBreaks={lineBreaks}
                skills={ctx.skills}
                headingLevelOffset={MESSAGE_HEADING_LEVEL}
                onUseArtifactTemplate={ctx.onUseArtifactTemplate}
                onRunShellCommand={ctx.onRunShellCommand}
                onImageExpand={ctx.onImageExpand}
              />
            </AssistantCitationSource>
          </div>
        ) : null}
        {assistantImages.length > 0 || assistantVideos.length > 0 ? (
          <MessageMediaGrid
            environmentId={ctx.activeThreadEnvironmentId}
            images={assistantImages}
            videos={assistantVideos}
            onImageExpand={ctx.onImageExpand}
            className={messageText ? "mt-2" : undefined}
          />
        ) : null}
        {assistantAudio.length > 0 ? (
          <div className="mt-2 flex max-w-full flex-col gap-1">
            {assistantAudio.map((file) => (
              <InlineAudioPreview
                key={file.id}
                name={file.name}
                environmentId={ctx.activeThreadEnvironmentId}
                resource={{
                  _tag: "attachment",
                  attachmentId: file.id,
                  fileName: file.name,
                  mimeType: file.mimeType,
                  disposition: "inline",
                }}
                onOpen={() => ctx.onFileOpen(file)}
              />
            ))}
          </div>
        ) : null}
        {otherAssistantFiles.length > 0 ? (
          <div className="mt-2 flex flex-col gap-1">
            {otherAssistantFiles.map((file) => (
              <div key={file.id} className="flex min-w-0 items-center gap-1">
                <button
                  type="button"
                  aria-label={t("composer.preview", { label: file.name })}
                  onClick={() => ctx.onFileOpen(file)}
                  className="focus-visible:ring-ring/70 flex min-w-0 flex-1 cursor-pointer items-center gap-2 rounded-md py-1 text-left text-sm hover:underline focus-visible:ring-2 focus-visible:ring-inset focus-visible:outline-none"
                >
                  <PierreEntryIcon pathValue={file.name} kind="file" theme={ctx.resolvedTheme} />
                  <span className="min-w-0 flex-1 truncate">{file.name}</span>
                  <EyeIcon className="size-4 shrink-0" />
                </button>
                {file.downloadable !== false ? (
                  <Button
                    size="icon-xs"
                    variant="ghost-muted"
                    aria-label={t("threadView.downloadNamed", { name: file.name })}
                    onClick={() => ctx.onFileDownload(file)}
                  >
                    <DownloadIcon className="size-3.5" />
                  </Button>
                ) : null}
              </div>
            ))}
          </div>
        ) : null}
        {ctx.onOpenTurnDiff ? (
          <AssistantChangedFilesSection turnSummary={row.assistantTurnDiffSummary} routeThreadKey={ctx.routeThreadKey} resolvedTheme={ctx.resolvedTheme} onOpenTurnDiff={ctx.onOpenTurnDiff} />
        ) : null}
        {!row.showAssistantMeta && assistantReplyStatusBadge(row.projectedItem, false) ? (
          <div className="mt-1.5 flex">
            <AssistantStatusBadge status="interrupted" />
          </div>
        ) : null}
        {row.showAssistantMeta ? (
          <AssistantMessageMeta
            className="mt-1.5"
            projectedItem={row.projectedItem}
            message={row.message}
            showCopyButton={row.showAssistantCopyButton}
            copyStreaming={row.assistantCopyStreaming}
            copyText={row.assistantCopyText}
          />
        ) : null}
      </div>
    </>
  );
}

function AssistantForkButton({
  projectedItem,
}: {
  readonly projectedItem: NonNullable<Extract<TimelineRow, { kind: "message" }>["projectedItem"]>;
}) {
  const t = useWebT();
  const ctx = use(TimelineRowCtx);
  const [busy, setBusy] = useState(false);
  const support = useV2ItemSupport({
    environmentId: ctx.activeThreadEnvironmentId,
    sourceThreadId: projectedItem.sourceThreadId,
    sourceItemId: projectedItem.sourceItemId,
  });
  const canFork = canForkProjectedAssistantItem({
    projectedItem,
    capabilities: support.providerSession?.capabilities,
  });

  const onForkFromRun = ctx.onForkFromRun;
  if (!canFork || onForkFromRun === undefined || projectedItem.item.runId === null) return null;
  const runId = projectedItem.item.runId;

  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <Button
            type="button"
            size="xs"
            variant="ghost"
            disabled={busy}
            onClick={(event) => {
              const box = event.currentTarget.getBoundingClientRect();
              setBusy(true);
              void onForkFromRun({
                sourceThreadId: projectedItem.sourceThreadId,
                runId,
                anchor: { x: box.left, y: box.bottom },
              }).finally(() => setBusy(false));
            }}
            aria-label={t("timeline.fork.menuAria")}
          />
        }
      >
        {busy ? <Spinner size="xs" /> : <GitForkIcon className="size-3" />}
      </TooltipTrigger>
      <TooltipPopup side="top">{t("timeline.fork.menuAria")}</TooltipPopup>
    </Tooltip>
  );
}

export function AssistantMetaTimelineRow({
  row,
}: {
  row: Extract<TimelineRow, { kind: "assistant-meta" }>;
}) {
  return (
    <div className="px-1">
      <AssistantMessageMeta
        className="mt-0.5"
        projectedItem={row.projectedItem}
        message={row.message}
        showCopyButton={row.showAssistantCopyButton}
        copyStreaming={row.assistantCopyStreaming}
        copyText={row.assistantCopyText}
        alwaysVisible
      />
    </div>
  );
}

function AssistantMessageMeta({
  className,
  projectedItem,
  message,
  showCopyButton,
  copyStreaming,
  copyText,
  alwaysVisible = false,
}: {
  className?: string;
  projectedItem?: Extract<TimelineRow, { kind: "message" }>["projectedItem"];
  message: ChatMessage;
  showCopyButton: boolean;
  copyStreaming: boolean;
  copyText?: string | undefined;
  alwaysVisible?: boolean;
}) {
  const ctx = use(TimelineRowCtx);
  const statusBadge = assistantReplyStatusBadge(projectedItem, true);
  const isReadingAloud = useIsReadAloudActive(message.id, ctx.routeThreadKey);
  const assistantCopyState = resolveAssistantMessageCopyState({
    text: copyText ?? message.text ?? null,
    showCopyButton,
    streaming: copyStreaming,
  });

  return (
    <div
      className={cn(
        "flex items-center gap-2 text-xs tabular-nums transition-opacity duration-200",
        alwaysVisible || isReadingAloud
          ? "opacity-100"
          : "opacity-0 pointer-coarse:opacity-100 focus-within:opacity-100 group-hover/assistant:opacity-100",
        className,
      )}
    >
      {statusBadge ? <AssistantStatusBadge status={statusBadge} /> : null}
      {assistantCopyState.visible ? (
        <MessageCopyButton text={assistantCopyState.text ?? ""} variant="ghost" />
      ) : null}
      <ReadAloudButton
        messageId={message.id}
        scopeKey={ctx.routeThreadKey}
        text={assistantCopyState.text ?? ""}
        streaming={copyStreaming || Boolean(message.streaming)}
        visible={assistantCopyState.visible}
      />
      {projectedItem?.item.type === "assistant_message" ? (
        <AssistantForkButton projectedItem={projectedItem} />
      ) : null}
      {!message.streaming && projectedItem ? (
        <AssistantReplyButton
          message={message}
          sourceThreadId={projectedItem.sourceThreadId}
          itemId={projectedItem.sourceItemId}
        />
      ) : null}
      {!message.streaming && (
        <Tooltip>
          <TooltipTrigger render={<p className="text-muted-foreground text-xs tabular-nums" />}>
            {formatDayAwareTimestamp(message.updatedAt, ctx.timestampFormat)}
          </TooltipTrigger>
          <TooltipPopup>
            {formatChatTimestampTooltip(message.updatedAt, ctx.timestampFormat)}
          </TooltipPopup>
        </Tooltip>
      )}
    </div>
  );
}

function AssistantReplyButton({
  message,
  sourceThreadId,
  itemId,
}: {
  message: ChatMessage;
  /** The thread that holds the response; a side chat or fork inherits its source's rows. */
  sourceThreadId: ThreadId;
  itemId: TurnItemId;
}) {
  const t = useWebT();
  const { threadRef } = use(TimelineRowCtx);
  const available = useReplyToResponseAvailable(threadRef?.environmentId ?? null);
  const inheritedFrom =
    threadRef && sourceThreadId !== threadRef.threadId
      ? scopeThreadRef(threadRef.environmentId, sourceThreadId)
      : null;
  const holderShell = useThreadShell(inheritedFrom);
  if (
    !threadRef ||
    !available ||
    !replyHolderIsHeld(threadRef.threadId, sourceThreadId, holderShell) ||
    !message.text.trim()
  ) {
    return null;
  }

  const reply = (button: HTMLButtonElement) => {
    // The meta row can sit below trailing tool rows, so the message may be virtualized away.
    const source = [
      ...document.querySelectorAll<HTMLElement>("[data-assistant-citation-source]"),
    ].find(
      (element) =>
        element.dataset.assistantCitationSource === message.id &&
        element.dataset.assistantCitationThread === threadRef.threadId &&
        element.dataset.assistantCitationEnvironment === threadRef.environmentId,
    );
    const opening = captureAssistantMessageOpening(source ?? null, message.text);
    if (!opening) return;
    const outcome = replyFromTimeline(
      button,
      responseContextRecord({
        citation: {
          version: 1,
          environmentId: threadRef.environmentId,
          threadId: sourceThreadId,
          messageId: message.id,
          ...opening,
        },
        itemId,
        // The server keeps only subagents the holding thread ran, as this thread's projection lists.
        subagents:
          sourceThreadId === threadRef.threadId ? readResponseSubagents(threadRef, itemId) : [],
      }),
    );
    if (outcome === "replying") return;
    toastManager.add(
      stackedThreadToast(
        outcome === "refused"
          ? { type: "warning", title: t("threadView.answerQuestionFirst") }
          : {
              type: "warning",
              title: t("threadView.replyNoComposer"),
            },
      ),
    );
  };

  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <Button
            type="button"
            size="xs"
            variant="ghost-muted"
            onClick={(event) => reply(event.currentTarget)}
            aria-label={t("threadView.replyToResponse")}
          />
        }
      >
        <ReplyIcon className="size-3" />
      </TooltipTrigger>
      <TooltipPopup side="top">{t("threadView.replyToResponse")}</TooltipPopup>
    </Tooltip>
  );
}

function AssistantStatusBadge({ status }: { status: string }) {
  return (
    <span className="rounded-full border border-border/70 px-1.5 py-0.5 font-mono text-3xs text-muted-foreground">
      {status}
    </span>
  );
}

export function ProposedPlanTimelineRow({
  row,
}: {
  row: Extract<TimelineRow, { kind: "proposed-plan" }>;
}) {
  const ctx = use(TimelineRowCtx);

  return (
    <div className="min-w-0 px-1 py-0.5">
      {/* GOAT 2: the plan's live-html visuals are keyed by its row (chatMarkdownVisualScope.ts). */}
      <ChatMarkdownVisualScopeContext value={`plan:${row.id}`}>
        <ProposedPlanCard
          planMarkdown={row.proposedPlan.planMarkdown}
          environmentId={ctx.activeThreadEnvironmentId}
          threadRef={ctx.threadRef ?? undefined}
          panelThreadRef={ctx.panelThreadRef ?? undefined}
          cwd={ctx.markdownCwd}
          workspaceRoot={ctx.workspaceRoot}
          findActive={ctx.findActive}
        />
      </ChatMarkdownVisualScopeContext>
    </div>
  );
}

export function HtmlRenderTimelineRow({
  row,
}: {
  row: Extract<TimelineRow, { kind: "html-render" }>;
}) {
  const ctx = use(TimelineRowCtx);
  const { onAppFullscreenChange } = ctx;
  const onFullscreenChange = (fullscreen: boolean) => onAppFullscreenChange(row.id, fullscreen);

  if (ctx.renderHtmlRender) {
    return <div className="min-w-0 px-1">{ctx.renderHtmlRender(row)}</div>;
  }
  return (
    <div className="min-w-0 px-1">
      <HtmlRenderFrame
        key={row.htmlRender.attachmentId}
        environmentId={ctx.activeThreadEnvironmentId}
        htmlRender={row.htmlRender}
        threadRef={ctx.threadRef ?? undefined}
        onFullscreenChange={onFullscreenChange}
      />
      <SavedArtifactChip threadId={ctx.threadRef ? String(ctx.threadRef.threadId) : null} sourceKey={row.htmlRender.attachmentId} />
    </div>
  );
}

const MCP_APP_ITEM = { item: "mcp-app" };

/** The MCP app frame's own loading look (frame, header, skeleton at its default height) while its chunk loads. */
function McpAppRowPending() {
  const t = useWebT();
  return (
    <section data-mcp-app-pending="" className="min-w-0 overflow-hidden rounded-(--radius-card) border border-border/70 bg-card/50 text-foreground shadow-xs">
      <header className="flex items-center justify-between gap-2 border-b border-border/60 bg-background/80 px-3 py-2">
        <div className="h-4 w-1/3 animate-pulse rounded-sm bg-muted" />
      </header>
      <div className="relative w-full bg-background" style={{ height: MCP_APP_DEFAULT_HEIGHT }}>
        <div role="status" aria-label={t("mcpApp.loadingAria")} className="flex size-full flex-col justify-center gap-2.5 p-4">
          <div className="h-4 w-1/3 animate-pulse rounded-sm bg-muted" />
          <div className="h-24 w-full animate-pulse rounded-lg bg-muted/70" />
          <div className="h-4 w-2/3 animate-pulse rounded-sm bg-muted/60" />
        </div>
      </div>
    </section>
  );
}

/** An MCP app row renders through the timeline.itemRenderer slot (slot-features/mcp-app). */
export function McpAppTimelineRow({ row }: { row: Extract<TimelineRow, { kind: "mcp-app" }> }) {
  const ctx = use(TimelineRowCtx);
  const { awaitingUser } = use(TimelineRowActivityCtx);

  return (
    <div className="min-w-0 px-1">
      <FeatureSlot
        slot="timeline.itemRenderer"
        context={MCP_APP_ITEM}
        pending={<McpAppRowPending />}
        props={{
          row,
          environmentId: ctx.activeThreadEnvironmentId,
          conversationThreadId: ctx.threadRef?.threadId,
          awaitingUser,
          onSendAppMessage: ctx.onSendAppMessage,
          onFullscreenChange: (fullscreen) => ctx.onAppFullscreenChange(row.id, fullscreen),
        }}
      />
    </div>
  );
}

/** Subscribes directly to the UI state store for expand/collapse state,
 *  so toggling re-renders only this component — not the entire list. */
export const AssistantChangedFilesSection = memo(function AssistantChangedFilesSection({
  turnSummary,
  routeThreadKey,
  resolvedTheme,
  onOpenTurnDiff,
}: {
  turnSummary: TurnDiffSummary | undefined;
  routeThreadKey: string;
  resolvedTheme: "light" | "dark";
  displayThreadKey?: string;
  onOpenTurnDiff: (runId: RunId, filePath?: string) => void;
}) {
  if (!turnSummary) return null;
  return (
    <AssistantChangedFilesSectionInner
      turnSummary={turnSummary}
      routeThreadKey={routeThreadKey}
      resolvedTheme={resolvedTheme}
      onOpenTurnDiff={onOpenTurnDiff}
    />
  );
});

function AssistantChangedFilesSectionInner({
  turnSummary,
  routeThreadKey,
  resolvedTheme,
  onOpenTurnDiff,
}: {
  turnSummary: TurnDiffSummary;
  routeThreadKey: string;
  resolvedTheme: "light" | "dark";
  displayThreadKey?: string;
  onOpenTurnDiff: (runId: RunId, filePath?: string) => void;
}) {
  const ctx = use(TimelineRowCtx);
  const displaySummary = useTurnDiffFromHost(turnSummary, ctx.threadRef?.threadId);
  const persistedExpanded = useUiStateStore(
    (store) => store.threadChangedFilesExpandedById[routeThreadKey]?.[turnSummary.runId],
  );
  const setExpanded = useUiStateStore((store) => store.setThreadChangedFilesExpanded);
  const allDirectoriesExpanded = persistedExpanded ?? false;

  const thread = useQuietThreadShell(ctx.threadRef);
  const activeProject = useProject(
    thread && thread.projectId
      ? { environmentId: thread.environmentId, projectId: thread.projectId }
      : null,
  );
  const onFileContextMenu = useFileContextMenuHandler(ctx.activeThreadEnvironmentId);

  if (displaySummary.files.length === 0) return null;

  return (
    <ChangedFilesCard
      runId={turnSummary.runId}
      files={displaySummary.files}
      totals={displaySummary.filesTotal ?? { count: displaySummary.files.length }}
      reverted={displaySummary.reverted}
      allDirectoriesExpanded={allDirectoriesExpanded}
      resolvedTheme={resolvedTheme}
      onToggleAllDirectories={() =>
        setExpanded(routeThreadKey, turnSummary.runId, !allDirectoriesExpanded)
      }
      onOpenTurnDiff={onOpenTurnDiff}
      onFileContextMenu={(filePath, event) =>
        onFileContextMenu(
          {
            environmentId: ctx.activeThreadEnvironmentId,
            filePath,
            workspaceRoot: ctx.workspaceRoot,
            repositoryRoot:
              thread?.worktreePath == null
                ? activeProject?.repositoryIdentity?.rootPath
                : undefined,
          },
          event,
        )
      }
    />
  );
}
