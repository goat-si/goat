import { copyMessageSnapshot } from "./copySnapshot";
import { useWebT } from "~/i18n/index";
import { useTimelineBranch, useTimelineCopyToComposer } from "../../timeline/threadContext";
import { BranchSwitcher, RewindUserMessageButton } from "../../timeline/BranchSwitcher";
import { MessageMediaGrid } from "./MessageMediaGrid";
import { InlineAudioPreview } from "../files/InlineAudioPreview";
import { TimelineSentByLabel, type SentBySender } from "./TimelineSentByLabel";
import { useConnectedEnvironmentIds, useEnvironment } from "../../state/environments";
import { filePreviewKind } from "@goat2/shared/filePreview";
import { findRevealRef } from "./markdownFindContext";
import { type MessageId, type ServerProviderSkill, ThreadId } from "@goat2/contracts";
import { resolveUserMessagePresentation } from "@goat2/client-runtime/user-message";
import type { StandingInstructionsBlock } from "@goat2/shared/standingInstructions";
import { Link } from "~/npm-shims/tanstack-react-router.tsx";
import { useQuietThreadShell } from "../../state/entities";
import { useEnvironmentQuery } from "../../state/query";
import { serverEnvironment } from "../../state/server";
import { replaceComposerContextReferences } from "@goat2/shared/composerContextReferences";
import { memo, use, useState, type ReactNode } from "react";
import {
  createMessageAttachmentPreviewProjector,
  selectMessageImageResources,
} from "../../session-logic";
import { isFileAttachment, isImageAttachment, isVideoAttachment } from "../../types";
import ChatMarkdown from "../ChatMarkdown";
import {
  CalendarClockIcon,
  CopyIcon,
  DownloadIcon,
  EyeIcon,
  type IconComponent,
  UndoIcon as Undo2Icon,
} from "~/components/solar";
import { ChevronDownIcon, ChevronRightIcon, LinkIcon } from "~/components/solar";
import { Collapsible, CollapsiblePanel, CollapsibleTrigger } from "../ui/collapsible";
import { Button, InlineButton } from "../ui/button";
import { ModelSwitchRow } from "./V2LifecycleRow";
import { UserMessageIntentMarker } from "./UserMessageIntentMarker";
import { useAssetUrls } from "../../assets/assetUrls";
import { buildAttachmentVideoPreview, buildExpandedImagePreview } from "./ExpandedImagePreview";
import { GuestMessageName, guestBubbleClassName } from "./guestMessageStyle";
import { MessageCopyButton } from "./MessageCopyButton";
import { promptLinkFor } from "../promptLinks/copyPromptLink";
import { PierreEntryIcon } from "./PierreEntryIcon";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../ui/tooltip";
import {
  asKnownContextRecord,
  resolveUserMessageContext,
  selectedMessageContextFragment,
} from "~/lib/composerContextRecords";
import {
  collectComposerContextReferences,
  formatComposerContextReference,
} from "@goat2/shared/composerContextReferences";
import {
  COMPOSER_CONTEXT_CLIPBOARD_MIME,
  encodeComposerContextClipboardHtml,
  encodeComposerContextFragment,
} from "@goat2/shared/composerContextClipboard";
import { chatMarkdownClipboardPayload } from "../../markdown-clipboard";
import type { ChatMarkdownContextReference } from "../ChatMarkdown";
import { cn } from "~/lib/utils";
import { markdownProseDirection } from "~/textDirection";
import { formatChatTimestampTooltip, formatDayAwareTimestamp } from "../../timestampFormat";
import { WorkflowOpeningBlock } from "./WorkflowOpeningBlock";
import { PrWatchEventRow, prWatchWakeOf } from "./PrWatchEventRow";
import { useTallEnoughToFold } from "./useTallEnoughToFold";
import { TimelineCheckpointPendingContext } from "../../state/checkpointPendingContext";
import { useTimelineThreadId } from "../../state/checkpointPendingContext";
import { TimelineRowCtx, TimelineRowActivityCtx, type TimelineRow } from "./timelineRowContext";
import {
  MESSAGE_HEADING_LEVEL,
  MessageAuthorHeading,
  TimelineRowTimestamp,
} from "./TimelineRowParts";
import { UserMessageContextReferenceChip } from "./UserMessageContextChips";
import {
  parseRemoteReports,
  RemoteReportsCards,
  type RemoteReportsMessage,
} from "./RemoteReportsCard";
import {
  resolvePreviewAnnotationImage,
  userMessageFileLabel,
  USER_MESSAGE_REMARK_PLUGINS,
} from "./TimelineUserMessageRow.logic";

export function UserMessageRow({ row }: { row: Extract<TimelineRow, { kind: "message" }> }) {
  const ctx = use(TimelineRowCtx);
  const item = row.projectedItem?.item;
  const modelSwitch = item?.type === "user_message" ? item.modelSwitch : undefined;
  return (
    <>
      {modelSwitch ? (
        <ModelSwitchRow environmentId={ctx.activeThreadEnvironmentId} modelSwitch={modelSwitch} />
      ) : null}
      <UserMessageContent row={row} />
    </>
  );
}

function UserMessageContent({ row }: { row: Extract<TimelineRow, { kind: "message" }> }) {
  const ctx = use(TimelineRowCtx);
  const presentation = resolveUserMessagePresentation(row.message);
  // A report from a thread this one launched arrives framed for the agent; people see clean report cards.
  const reports =
    presentation.attribution === "agent" || presentation.attribution === "t3code"
      ? parseRemoteReports(presentation.text)
      : null;
  // A pull request watch update is GOAT's own event, never a person's message.
  const prWatchWake = prWatchWakeOf(row.message);
  return ctx.workflowOpening?.messageId === row.message.id ? (
    <WorkflowOpeningBlock
      opening={ctx.workflowOpening}
      environmentId={ctx.activeThreadEnvironmentId}
      onOpenThread={(threadId) => ctx.onOpenThread(ThreadId.make(threadId))}
    />
  ) : prWatchWake !== null ? (
    <PrWatchEventRow row={row} wake={prWatchWake} />
  ) : reports !== null ? (
    <RemoteReportsRow row={row} reports={reports} />
  ) : presentation.attribution === "automation" ? (
    <AutomationMessageRow row={row} />
  ) : (
    <UserTimelineRow row={row} />
  );
}

function RemoteReportsRow({
  row,
  reports,
}: {
  row: Extract<TimelineRow, { kind: "message" }>;
  reports: RemoteReportsMessage;
}) {
  const ctx = use(TimelineRowCtx);
  const t = useWebT();
  return (
    <div className="group flex w-full flex-col gap-1" data-user-message-attribution="agent" data-remote-reports-row="">
      <MessageAuthorHeading>{t("chat.remoteReport.heading")}</MessageAuthorHeading>
      <RemoteReportsCards reports={reports.reports} outside={reports.outside} findActive={ctx.findActive} />
      <div className="flex justify-end pe-1">
        <TimelineRowTimestamp createdAt={row.message.createdAt} timestampFormat={ctx.timestampFormat} />
      </div>
    </div>
  );
}

/** Automation prompts are long, repeated runbooks; a folded bubble keeps them out of the way. */
function AutomationMessageRow({ row }: { row: Extract<TimelineRow, { kind: "message" }> }) {
  const ctx = use(TimelineRowCtx);
  const [expanded, setExpanded] = useState(false);
  const revealRef = findRevealRef(() => setExpanded(true));
  const { text, scheduledTaskId } = resolveUserMessagePresentation(row.message);
  const tasksQuery = useEnvironmentQuery(
    scheduledTaskId
      ? serverEnvironment.scheduledTasksLive({
          environmentId: ctx.activeThreadEnvironmentId,
          input: {},
        })
      : null,
  );
  const taskTitle = tasksQuery.data?.tasks.find((task) => task.id === scheduledTaskId)?.title;
  const summary = taskTitle ?? text.trim().split(/\r?\n/, 1)[0] ?? "";

  const revertTurnCount = row.revertTurnCount;
  const promptLink = promptLinkFor(text);
  // Find reads the DOM, so a folded prompt stays mounted but hidden while find is open.
  const bodyMounted = expanded || ctx.findActive;

  return (
    <div className="group flex flex-col items-end gap-1" data-user-message-attribution="automation">
      {row.message.inputIntent === "steer" ||
      row.message.inputIntent === "promoted_queued_to_steer" ? (
        <UserMessageIntentMarker
          intent={row.message.inputIntent}
          unread={row.projectedItem?.item.status === "pending"}
        />
      ) : null}
      <div
        className={cn(
          "min-w-0 max-w-[80%] rounded-2xl bg-message text-message-foreground",
          expanded && "w-full",
        )}
      >
        <MessageAuthorHeading>Automation</MessageAuthorHeading>
        <FoldedMessageHeader
          lead={{ icon: CalendarClockIcon, label: "Automation" }}
          name="Automation"
          summary={summary}
          expanded={expanded}
          onToggle={() => setExpanded((value) => !value)}
        />
        {bodyMounted ? (
          // `beforematch` does not bubble, so the reveal listener sits on the hidden fold itself.
          <div
            ref={revealRef}
            hidden={!expanded}
            className={cn("px-3 pb-3", !ctx.findActive && "max-h-96 overflow-auto")}
            data-thread-find-text="true"
          >
            <UserMessageBody text={text} skills={ctx.skills} markdownCwd={ctx.markdownCwd} />
          </div>
        ) : null}
      </div>
      <UserMessageProjectedStatus row={row} />
      {expanded ? (
        <div className="flex w-full max-w-[80%] items-center justify-end pe-1 text-xs tabular-nums opacity-0 transition-opacity duration-200 pointer-coarse:opacity-100 focus-within:opacity-100 group-hover:opacity-100">
          <div className="flex shrink-0 items-center gap-2">
            {scheduledTaskId ? (
              <Link
                to="/settings/scheduled-tasks"
                search={{ environmentId: ctx.activeThreadEnvironmentId, taskId: scheduledTaskId }}
                className="rounded-sm text-xs text-muted-foreground hover:underline focus-visible:outline-2 focus-visible:outline-ring"
              >
                Open automation
              </Link>
            ) : null}
            <TimelineRowTimestamp
              createdAt={row.message.createdAt}
              timestampFormat={ctx.timestampFormat}
              alwaysVisible
            />
            <div className="flex items-center gap-0.5">
              <RevertUserMessageButton turnCount={revertTurnCount} messageId={row.message.id} sourceThreadId={row.projectedItem?.sourceThreadId} />
              <MessageCopyButton text={text} variant="ghost" />
              <CopyToComposerButton row={row} />
              {promptLink !== null && (
                <MessageCopyButton
                  text={promptLink}
                  label="Copy prompt link"
                  icon={LinkIcon}
                  variant="ghost"
                />
              )}
            </div>
          </div>
        </div>
      ) : null}
    </div>
  );
}

function FoldedMessageHeader(props: {
  /** Shown before the summary; an agent message names its sender above the bubble instead. */
  lead?: { icon: IconComponent; label: string } | undefined;
  /** Names the toggle when the message has no text to summarize. */
  name: string;
  summary: string;
  expanded: boolean;
  onToggle: () => void;
}) {
  const Lead = props.lead?.icon;
  return (
    <button
      type="button"
      aria-expanded={props.expanded}
      aria-label={props.summary ? undefined : `Message from ${props.name}`}
      data-scroll-anchor-ignore
      onClick={props.onToggle}
      className="flex w-full min-w-0 items-center gap-1.5 rounded-2xl px-3 py-2 text-left text-sm focus-visible:outline-2 focus-visible:outline-ring"
    >
      {Lead ? <Lead className="size-4 shrink-0 stroke-2 text-muted-foreground" /> : null}
      {props.lead ? (
        <span className="max-w-1/2 shrink-0 truncate text-muted-foreground">
          {props.lead.label}
        </span>
      ) : null}
      <span className="min-w-0 flex-1 truncate">{props.summary.normalize("NFC")}</span>
      <ChevronDownIcon
        className={cn(
          "size-3.5 shrink-0 text-muted-foreground transition-transform",
          props.expanded && "rotate-180",
        )}
      />
    </button>
  );
}

function UserMessageProjectedStatus({ row }: { row: Extract<TimelineRow, { kind: "message" }> }) {
  const status = row.projectedItem?.item.status;
  if (
    status === undefined ||
    status === "completed" ||
    status === "pending" ||
    status === "waiting"
  )
    return null;
  return (
    <div className="me-1 flex items-center gap-1.5">
      <span className="rounded-full border border-destructive/25 bg-destructive/8 px-1.5 py-0.5 text-3xs font-medium text-destructive">
        {status}
      </span>
    </div>
  );
}

function UserTimelineRow({ row }: { row: Extract<TimelineRow, { kind: "message" }> }) {
  const ctx = use(TimelineRowCtx);
  const activity = use(TimelineRowActivityCtx);
  const branchCtx = useTimelineBranch();
  const { onImageExpand, onFileOpen } = ctx;
  const senderThreadId = row.message.senderThreadId;
  const resources = selectMessageImageResources(row.message.attachments);
  const previewUrls = useAssetUrls(ctx.activeThreadEnvironmentId, resources);
  const [projectPreviews] = useState(createMessageAttachmentPreviewProjector);
  const previewUrlsById = new Map(
    resources.flatMap((resource, index) => {
      const url = previewUrls[index];
      return url ? [[resource.attachmentId, url] as const] : [];
    }),
  );
  const messageWithPreviews = projectPreviews(row.message, (attachment) =>
    previewUrlsById.get(attachment.id),
  );
  const userImages = (messageWithPreviews.attachments ?? []).filter(isImageAttachment);
  const userFiles = (row.message.attachments ?? []).filter(isFileAttachment);
  const userVideos = userFiles.filter(isVideoAttachment);
  const userAudio = userFiles.filter(
    (file) => file.downloadable !== false && filePreviewKind(file) === "audio",
  );
  const otherUserFiles = userFiles.filter(
    (file) => !isVideoAttachment(file) && !userAudio.includes(file),
  );
  const unknownAttachments = (row.message.attachments ?? []).filter(
    (attachment) => !isImageAttachment(attachment) && !isFileAttachment(attachment),
  );
  const userMessage = resolveUserMessagePresentation(row.message);
  // Messages from other agents fold to one line so the user's own messages stay easy to find.
  const folded = userMessage.attribution === "agent";
  const [expanded, setExpanded] = useState(false);
  const revealFoldRef = findRevealRef(() => setExpanded(true));
  const senderShell = useQuietThreadShell(
    folded && senderThreadId
      ? { environmentId: ctx.activeThreadEnvironmentId, threadId: senderThreadId }
      : null,
  );
  const senderTitle = senderShell?.title.trim() || "Untitled thread";
  // An inherited message in a fork was delivered to the thread it was forked from.
  const destinationThreadId = row.projectedItem?.item.threadId ?? ctx.threadRef?.threadId ?? null;
  // A send from another machine names its sender in the context, as that machine described it.
  const remoteSender = senderThreadId ? undefined : row.message.context?.remoteSender;
  const connectedEnvironmentIds = useConnectedEnvironmentIds();
  const localMachine = useEnvironment(folded ? ctx.activeThreadEnvironmentId : null)?.label ?? null;
  const machine = remoteSender?.environmentLabel ?? localMachine;
  // Only a sender this environment still holds gets a link; anything else would open nowhere.
  const sender: SentBySender = remoteSender
    ? {
        kind: "remote",
        environmentId: remoteSender.environmentId,
        threadId: remoteSender.threadId,
        title: remoteSender.title,
        connected: connectedEnvironmentIds.includes(remoteSender.environmentId),
      }
    : !senderThreadId
      ? { kind: "unrecorded" }
      : senderShell === null
        ? { kind: "unknown" }
        : senderShell.deletedAt !== null
          ? { kind: "deleted", title: senderTitle }
          : { kind: "open", threadId: senderThreadId, title: senderTitle };
  const footerSender =
    folded && senderThreadId
      ? { threadId: senderThreadId }
      : sender.kind === "remote" && sender.connected
        ? { threadId: sender.threadId, environmentId: sender.environmentId }
        : null;
  const resolvedContext = resolveUserMessageContext({ ...row.message, text: userMessage.text });
  const previewImages = userImages.filter((image) => image.name.startsWith("preview-annotation-"));
  const revertTurnCount = row.revertTurnCount;
  const chippedAttachmentIds = new Set(
    collectComposerContextReferences(resolvedContext.text).flatMap((occurrence) => {
      const record = asKnownContextRecord(resolvedContext.recordsById.get(occurrence.contextId));
      return record?.kind === "file" || record?.kind === "image" ? [record.attachmentId] : [];
    }),
  );
  const regularImages = userImages.filter((image) => !image.name.startsWith("preview-annotation-"));
  const unchippedFiles = otherUserFiles.filter((file) => !chippedAttachmentIds.has(file.id));
  const annotationRecordIds = resolvedContext.records
    .filter((record) => record.kind === "preview-annotation")
    .map((record) => record.contextId);
  const plainText = replaceComposerContextReferences(
    resolvedContext.text,
    (reference) => reference.label,
  );
  const promptLink = promptLinkFor(plainText);
  const foldSummary =
    plainText
      .split(/\r?\n/)
      .find((line) => line.trim().length > 0)
      ?.trim() ?? "";
  const mediaRecords = resolvedContext.records.flatMap((record) => {
    const known = asKnownContextRecord(record);
    return (known?.kind === "image" || known?.kind === "file") &&
      (regularImages.some((image) => image.id === known.attachmentId) ||
        userVideos.some((file) => file.id === known.attachmentId))
      ? [known]
      : [];
  });
  const mediaOnly =
    regularImages.length + userVideos.length > 0 &&
    userAudio.length + otherUserFiles.length + unknownAttachments.length === 0 &&
    replaceComposerContextReferences(resolvedContext.text, (reference) =>
      mediaRecords.some((record) => record.contextId === reference.contextId)
        ? ""
        : reference.label,
    ).trim() === "";
  const copyRecords = mediaOnly ? mediaRecords : resolvedContext.records;
  const copyText =
    resolvedContext.text ||
    (mediaOnly ? mediaRecords.map(formatComposerContextReference).join("\n") : "");
  const contextClipboardFragment =
    copyRecords.length === 0
      ? null
      : encodeComposerContextFragment({
          version: 1,
          source: {
            environmentId: ctx.activeThreadEnvironmentId,
            ...(ctx.threadRef ? { threadId: ctx.threadRef.threadId } : {}),
            messageId: row.message.id,
          },
          records: copyRecords,
        });
  const copySnapshot = (id: string) =>
    copyMessageSnapshot(
      userImages.find((image) => image.id === id),
      {
        environmentId: ctx.activeThreadEnvironmentId,
        ...(ctx.threadRef ? { threadId: ctx.threadRef.threadId } : {}),
        messageId: row.message.id,
      },
    );
  const onBodyCopyCapture = (event: React.ClipboardEvent<HTMLDivElement>) => {
    if (resolvedContext.records.length === 0 || !event.clipboardData) return;
    const selection = window.getSelection();
    if (!selection || selection.isCollapsed) return;
    const copiedMarkdown: string[] = [];
    for (let index = 0; index < selection.rangeCount; index += 1) {
      const container = document.createElement("div");
      container.appendChild(selection.getRangeAt(index).cloneContents());
      // Diagram source is copied text, not authority to export context records.
      for (const element of container.querySelectorAll(
        "[data-markdown-copy]:not([data-markdown-mermaid])",
      )) {
        copiedMarkdown.push(element.getAttribute("data-markdown-copy") ?? "");
      }
    }
    const fragment = selectedMessageContextFragment({
      markdown: copiedMarkdown.join("\n"),
      records: resolvedContext.records,
      environmentId: ctx.activeThreadEnvironmentId,
      ...(ctx.threadRef ? { threadId: ctx.threadRef.threadId } : {}),
      messageId: row.message.id,
    });
    if (!fragment) return;
    // Claim the copy: without preventDefault the browser default overwrites the
    // custom MIME type. The default content must then be written back explicitly.
    const payload = chatMarkdownClipboardPayload(selection);
    event.preventDefault();
    event.clipboardData.setData("text/plain", payload?.text ?? selection.toString());
    if (payload) {
      event.clipboardData.setData(
        "text/html",
        encodeComposerContextClipboardHtml(payload.text, fragment, payload.html),
      );
    }
    event.clipboardData.setData(COMPOSER_CONTEXT_CLIPBOARD_MIME, fragment);
  };
  const renderContextReference = (reference: ChatMarkdownContextReference) => {
    const record = asKnownContextRecord(resolvedContext.recordsById.get(reference.contextId));
    if (record?.kind === "file" && userAudio.some((file) => file.id === record.attachmentId))
      return null;
    const annotationImage =
      record?.kind === "preview-annotation"
        ? resolvePreviewAnnotationImage({
            record,
            recordsById: resolvedContext.recordsById,
            userImages,
            previewImages,
            annotationRecordIds,
          })
        : null;
    const attachment =
      record?.kind === "image"
        ? (userImages.find((image) => image.id === record.attachmentId) ?? null)
        : record?.kind === "file"
          ? (userFiles.find((file) => file.id === record.attachmentId) ?? null)
          : null;
    return (
      <span data-thread-find-ignore>
        <UserMessageContextReferenceChip
          reference={reference}
          record={record}
          annotationImage={annotationImage}
          attachment={attachment}
          onExpandImage={(image) => {
            const preview = buildExpandedImagePreview(userImages, image.id, copySnapshot);
            if (preview) onImageExpand(preview);
          }}
          onOpenFile={onFileOpen}
          onExpandVideo={(file) => {
            const preview = buildAttachmentVideoPreview(ctx.activeThreadEnvironmentId, file);
            if (preview) onImageExpand(preview);
          }}
        />
      </span>
    );
  };

  const isSteerRow = row.message.inputIntent === "steer" || row.message.inputIntent === "promoted_queued_to_steer";
  const runId = !isSteerRow && branchCtx && row.projectedItem?.item.runId ? branchCtx.resolveLocalRunId(row.projectedItem.item.runId) : null;
  const siblingInfo = runId ? (branchCtx?.branches.siblingsByRunId.get(runId) ?? null) : null;
  const canRewindThisRow = branchCtx !== null && runId !== null && !folded && userMessage.attribution !== "t3code" && userMessage.attribution !== "guest";
  const branchDisabled = activity.isWorking || (branchCtx?.switching ?? false);
  return (
    <div
      className="group flex flex-col items-end gap-1"
      data-user-message-attribution={folded ? "agent" : undefined}
    >
      {folded ? (
        <TimelineSentByLabel
          sender={sender}
          destination={
            destinationThreadId === null
              ? null
              : { threadId: destinationThreadId, messageId: row.message.id }
          }
          machine={machine}
          sentAt={formatChatTimestampTooltip(row.message.createdAt, ctx.timestampFormat)}
          onOpenThread={ctx.onOpenThread}
        />
      ) : null}
      {userMessage.attribution === "t3code" ? (
        <p
          className="me-1 text-2xs text-muted-foreground/70"
          data-user-message-attribution="t3code"
        >
          Sent by GOAT
        </p>
      ) : null}
      {/* The row's heading already names the guest for screen readers. */}
      {userMessage.guestName !== undefined ? (
        <div aria-hidden>
          <GuestMessageName name={userMessage.guestName} />
        </div>
      ) : null}
      {/* A message from another thread names its sender instead; how it arrived adds nothing. */}
      {!folded &&
      (row.message.inputIntent === "steer" ||
        row.message.inputIntent === "promoted_queued_to_steer") ? (
        <UserMessageIntentMarker
          intent={row.message.inputIntent}
          unread={row.projectedItem?.item.status === "pending"}
        />
      ) : null}
      <div
        className={cn(
          "relative min-w-0 rounded-2xl text-message-foreground",
          userMessage.attribution === "guest" ? guestBubbleClassName(false) : "bg-message",
          folded ? "max-w-[80%]" : "max-w-[70%] px-4 py-2.5",
          folded && expanded && "w-full",
        )}
      >
        <MessageAuthorHeading>
          {folded
            ? sender.kind === "open" || sender.kind === "deleted"
              ? sender.title
              : "Agent"
            : userMessage.guestName === undefined
              ? "You"
              : `${userMessage.guestName} (guest)`}
        </MessageAuthorHeading>
        {folded ? (
          <FoldedMessageHeader
            name={
              sender.kind === "open" || sender.kind === "deleted" ? sender.title : "another thread"
            }
            summary={foldSummary}
            expanded={expanded}
            onToggle={() => setExpanded((value) => !value)}
          />
        ) : null}
        {/* Find reads the DOM, so a folded message stays mounted but hidden while find is open. */}
        {!folded || expanded || ctx.findActive ? (
          <div
            ref={folded ? revealFoldRef : undefined}
            hidden={folded && !expanded}
            className={cn(
              folded && "px-3 pb-3",
              folded && !ctx.findActive && "max-h-96 overflow-auto",
            )}
          >
            {(regularImages.length > 0 || userVideos.length > 0) && (
              <MessageMediaGrid
                environmentId={ctx.activeThreadEnvironmentId}
                images={regularImages}
                videos={userVideos}
                onImageExpand={ctx.onImageExpand}
                copySnapshot={copySnapshot}
              />
            )}
            {userAudio.length > 0 ? (
              <div className="mb-2 flex max-w-full flex-col gap-1">
                {userAudio.map((file) => (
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
            {unchippedFiles.length > 0 || unknownAttachments.length > 0 ? (
              <div className="mb-2 flex flex-col gap-1">
                {unchippedFiles.map((file) => {
                  const label = userMessageFileLabel(file);
                  const fileIdentity = (
                    <>
                      <PierreEntryIcon
                        pathValue={file.name}
                        kind="file"
                        theme={ctx.resolvedTheme}
                      />
                      <span className="min-w-0 flex-1 truncate">
                        {label}
                        {file.downloadable === false ? " · Sending…" : ""}
                      </span>
                    </>
                  );
                  if (file.downloadable !== false) {
                    return (
                      <div key={file.id} className="flex min-w-0 items-center gap-1">
                        <button
                          type="button"
                          aria-label={`Preview ${label}`}
                          onClick={() => ctx.onFileOpen(file)}
                          className="focus-visible:ring-ring/70 flex min-w-0 flex-1 cursor-pointer items-center gap-2 rounded-md py-1 text-left text-sm hover:underline focus-visible:ring-2 focus-visible:ring-inset focus-visible:outline-none"
                        >
                          {fileIdentity}
                          <EyeIcon className="size-4 shrink-0" />
                        </button>
                        <Tooltip>
                          <TooltipTrigger
                            render={
                              <Button
                                size="icon-xs"
                                variant="ghost-muted"
                                aria-label={`Download ${label}`}
                                onClick={() => ctx.onFileDownload(file)}
                              />
                            }
                          >
                            <DownloadIcon />
                          </TooltipTrigger>
                          <TooltipPopup side="top">Download {label}</TooltipPopup>
                        </Tooltip>
                      </div>
                    );
                  }

                  return (
                    <div key={file.id} className="flex min-w-0 items-center gap-2 py-1 text-sm">
                      {fileIdentity}
                    </div>
                  );
                })}
                {unknownAttachments.map((attachment) => (
                  <div key={attachment.id} className="flex min-w-0 items-center gap-2 py-1 text-sm">
                    <PierreEntryIcon
                      pathValue={attachment.name}
                      kind="file"
                      theme={ctx.resolvedTheme}
                    />
                    <span className="min-w-0 flex-1 truncate">{attachment.name}</span>
                  </div>
                ))}
              </div>
            ) : null}
            {userMessage.standingInstructions ? (
              <UserMessageStandingInstructions block={userMessage.standingInstructions} />
            ) : null}
            <div onCopyCapture={onBodyCopyCapture}>
              <CollapsibleUserMessageBody
                text={resolvedContext.text}
                renderContextReference={renderContextReference}
                skills={ctx.skills}
                markdownCwd={ctx.markdownCwd}
                collapsible={!folded}
              />
            </div>
          </div>
        ) : null}
      </div>
      <UserMessageProjectedStatus row={row} />
      {!folded || expanded ? (
        // GOAT 2: data-user-message-meta / data-user-message-time let the Bot chat put its read receipt on this line.
        <div
          className={cn(
            "flex w-full items-center justify-end gap-2 pe-1 text-xs tabular-nums",
            folded ? "max-w-[80%]" : "max-w-[70%]",
          )}
          data-user-message-meta=""
        >
          <div className="flex shrink-0 items-center gap-2 opacity-0 transition-opacity duration-200 pointer-coarse:opacity-100 focus-within:opacity-100 group-hover:opacity-100">
            {sender.kind === "remote" && !sender.connected ? (
              <Tooltip>
                <TooltipTrigger
                  render={<span tabIndex={0} className="text-muted-foreground/70 text-xs" />}
                >
                  Open thread
                </TooltipTrigger>
                <TooltipPopup>{`Connect ${machine ?? "that machine"} to open this thread`}</TooltipPopup>
              </Tooltip>
            ) : null}
            {footerSender !== null ? (
              <InlineButton
                onClick={() =>
                  "environmentId" in footerSender
                    ? ctx.onOpenThread(footerSender.threadId, {
                        environmentId: footerSender.environmentId,
                      })
                    : ctx.onOpenThread(footerSender.threadId)
                }
                tone="muted"
              >
                Open thread
              </InlineButton>
            ) : null}
            <Tooltip>
              <TooltipTrigger render={<p className="text-muted-foreground text-xs tabular-nums" data-user-message-time="" />}>
                {formatDayAwareTimestamp(row.message.createdAt, ctx.timestampFormat)}
              </TooltipTrigger>
              <TooltipPopup>
                {formatChatTimestampTooltip(row.message.createdAt, ctx.timestampFormat)}
              </TooltipPopup>
            </Tooltip>
            <div className="flex items-center gap-0.5">
              {canRewindThisRow ? (
                <RewindUserMessageButton disabled={branchDisabled} onClick={() => branchCtx.onOpenRewind({ runId, messageText: plainText })} />
              ) : null}
              <RevertUserMessageButton turnCount={revertTurnCount} messageId={row.message.id} sourceThreadId={row.projectedItem?.sourceThreadId} />
              {copyText && (
                <MessageCopyButton
                  text={contextClipboardFragment ? copyText : plainText}
                  {...(contextClipboardFragment
                    ? {
                        extraFlavors: {
                          [COMPOSER_CONTEXT_CLIPBOARD_MIME]: contextClipboardFragment,
                        },
                      }
                    : {})}
                  variant="ghost"
                />
              )}
              <CopyToComposerButton row={row} />
              {promptLink !== null && (
                <MessageCopyButton
                  text={promptLink}
                  label="Copy prompt link"
                  icon={LinkIcon}
                  variant="ghost"
                />
              )}
            </div>
          </div>
          {siblingInfo !== null && branchCtx !== null ? (
            <BranchSwitcher info={siblingInfo} disabled={branchDisabled} onSwitch={branchCtx.onSwitchBranch} />
          ) : null}
        </div>
      ) : null}
    </div>
  );
}

function CopyToComposerButton({ row }: { row: Extract<TimelineRow, { kind: "message" }> }) {
  const t = useWebT();
  const onCopyToComposer = useTimelineCopyToComposer();
  const pending = use(TimelineCheckpointPendingContext);
  if (!onCopyToComposer || row.message.role !== "user" || row.revertTurnCount !== undefined || !row.message.text.trim()) {
    return null;
  }
  const label = t(pending === "checking" || pending === "error" ? "rollback.checkpoints.copyPrompt" : "timeline.copyToComposer");
  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <Button
            type="button"
            size="xs"
            variant="ghost-muted"
            data-copy-to-composer=""
            aria-label={label}
            onClick={() => onCopyToComposer(row.message.text)}
          />
        }
      >
        <CopyIcon className="size-3" />
      </TooltipTrigger>
      <TooltipPopup><p>{pending === "error" ? t("rollback.checkpoints.failed") : pending === "checking" ? t("rollback.checkpoints.checking") : label}</p></TooltipPopup>
    </Tooltip>
  );
}

/** What GOAT put in front of a launched thread's first message, collapsed until asked for. */
function UserMessageStandingInstructions({ block }: { readonly block: StandingInstructionsBlock }) {
  const [open, setOpen] = useState(false);
  const Icon = open ? ChevronDownIcon : ChevronRightIcon;
  return (
    <div
      className="mb-2 border-b border-message-foreground/10 pb-2"
      data-user-message-standing-instructions={block.version}
    >
      <Collapsible open={open} onOpenChange={setOpen}>
        <CollapsibleTrigger
          data-scroll-anchor-ignore
          className="flex items-center gap-1 text-xs text-muted-foreground hover:text-foreground"
        >
          <Icon aria-hidden="true" className="size-3" />
          Standing instructions
          <span className="font-mono text-2xs opacity-70">{block.version}</span>
        </CollapsibleTrigger>
        <CollapsiblePanel animate={false}>
          <p className="mt-1.5 text-xs whitespace-pre-wrap text-muted-foreground">{block.text}</p>
        </CollapsiblePanel>
      </Collapsible>
    </div>
  );
}

function RevertUserMessageButton({
  turnCount,
  messageId,
  sourceThreadId,
}: {
  turnCount: number | undefined;
  messageId: MessageId;
  sourceThreadId: string | undefined;
}) {
  const ctx = use(TimelineRowCtx);
  const activity = use(TimelineRowActivityCtx);
  const threadId = useTimelineThreadId();
  const contextPending = use(TimelineCheckpointPendingContext);
  const pending = sourceThreadId && threadId && sourceThreadId !== threadId ? null : contextPending;
  const tr = useWebT();
  if (turnCount === undefined && (pending === null || pending === "hidden")) return null;
  const unavailable = turnCount === undefined;

  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <Button
            type="button"
            size="xs"
            variant="ghost"
            disabled={!unavailable && (activity.isRevertingCheckpoint || activity.isWorking)}
            aria-disabled={unavailable || undefined}
            onClick={() => { if (turnCount !== undefined) ctx.onRevertToTurnCount(turnCount, messageId); }}
            aria-label="Edit from here"
          />
        }
      >
        <Undo2Icon className="size-3" />
      </TooltipTrigger>
      <TooltipPopup side="top">{unavailable ? tr(pending === "error" ? "rollback.checkpoints.failed" : "rollback.checkpoints.checking") : "Edit from here"}</TooltipPopup>
    </Tooltip>
  );
}

const COLLAPSED_USER_MESSAGE_FADE_HEIGHT_REM = 1.75;

const COLLAPSED_USER_MESSAGE_FADE_MASK = `linear-gradient(to bottom, black calc(100% - ${COLLAPSED_USER_MESSAGE_FADE_HEIGHT_REM}rem), transparent)`;

const CollapsibleUserMessageBody = memo(function CollapsibleUserMessageBody(props: {
  text: string;
  renderContextReference: (reference: ChatMarkdownContextReference) => ReactNode;
  skills: ReadonlyArray<ServerProviderSkill>;
  markdownCwd: string | undefined;
  collapsible?: boolean;
  footer?: ReactNode;
}) {
  const [expanded, setExpanded] = useState(false);
  const revealForFind = () => setExpanded(true);
  const revealRef = findRevealRef(revealForFind);
  const hasVisibleBody = props.text.trim().length > 0;
  const { ref: contentRef, tallEnough: canCollapse } = useTallEnoughToFold(
    props.collapsible !== false && hasVisibleBody,
  );
  const isCollapsed = canCollapse && !expanded;
  const showCollapseControl = canCollapse;

  return (
    <div>
      {hasVisibleBody ? (
        <div
          ref={revealRef}
          className={cn("relative", isCollapsed && "max-h-44 overflow-hidden")}
          dir={markdownProseDirection(props.text)}
          data-user-message-body="true"
          data-thread-find-text="true"
          data-thread-find-fold={isCollapsed ? "" : undefined}
          data-user-message-collapsed={isCollapsed ? "true" : "false"}
          data-user-message-collapsible={canCollapse ? "true" : "false"}
          data-user-message-fade={isCollapsed ? "true" : "false"}
          style={
            isCollapsed
              ? {
                  WebkitMaskImage: COLLAPSED_USER_MESSAGE_FADE_MASK,
                  maskImage: COLLAPSED_USER_MESSAGE_FADE_MASK,
                }
              : undefined
          }
        >
          <div ref={contentRef}>
            <UserMessageBody
              text={props.text}
              renderContextReference={props.renderContextReference}
              skills={props.skills}
              markdownCwd={props.markdownCwd}
            />
          </div>
        </div>
      ) : null}
      {showCollapseControl || props.footer ? (
        <div
          className={cn(
            "mt-1.5 flex items-center gap-2",
            showCollapseControl && props.footer ? "justify-between" : "justify-end",
          )}
          data-user-message-footer="true"
        >
          {showCollapseControl ? (
            <Button
              type="button"
              size="xs"
              variant="ghost-muted"
              aria-expanded={expanded}
              data-scroll-anchor-ignore
              onClick={() => setExpanded((value) => !value)}
              className="-ml-1"
            >
              {expanded ? "Show less" : "Show full message"}
            </Button>
          ) : null}
          {props.footer ? (
            <div className="ml-auto flex items-center gap-2">{props.footer}</div>
          ) : null}
        </div>
      ) : null}
    </div>
  );
});

const UserMessageBody = memo(function UserMessageBody(props: {
  text: string;
  renderContextReference?: (reference: ChatMarkdownContextReference) => ReactNode;
  skills: ReadonlyArray<ServerProviderSkill>;
  markdownCwd: string | undefined;
}) {
  const ctx = use(TimelineRowCtx);
  if (props.text.length === 0) {
    return null;
  }
  return (
    <ChatMarkdown
      text={props.text}
      cwd={props.markdownCwd}
      threadRef={ctx.threadRef ?? undefined}
      panelThreadRef={ctx.panelThreadRef ?? undefined}
      skills={props.skills}
      className="text-message-foreground user-message-markdown"
      lineBreaks
      parseRawHtml={false}
      extraRemarkPlugins={USER_MESSAGE_REMARK_PLUGINS}
      renderContextReference={props.renderContextReference}
      headingLevelOffset={MESSAGE_HEADING_LEVEL}
    />
  );
});
