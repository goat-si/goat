import { useRef, useState } from "react";
import {
  canUnwrapPastedTextInline,
  estimatePastedTextTokens,
  formatComposerByteSize,
  summarizeComposerContextBudget,
} from "@goat2/client";
import { useWebLocale, useWebT } from "../i18n/index.ts";
import {
  ChevronDownIcon,
  ChevronRightIcon,
  CircleAlertIcon,
  CopyIcon,
  FileTextIcon,
  MaximizeIcon,
  XIcon,
} from "../components/solar";
import { RefreshIcon } from "../components/ui/refresh-icon";
import { formatAttachmentUploadProgress } from "../lib/attachmentUploadState";
import type { ComposerUploadItem } from "../useComposerAttachmentUploads.ts";
import { HintTooltip } from "../HintTooltip.tsx";
import { useEscapeLayer } from "../cua/useEscapeLayer.ts";
import { escapeOwnedAbove } from "../ui-state/escapeStack.ts";
import { canSendPastedTextInline, formatLargePasteLabel, type LargePasteChip } from "./largePaste.ts";
import { PastedTextViewerDialog } from "./deferredPastedTextViewer.ts";

// Compact strip displaying collapsed `.txt` pasted-text chips above the composer editor.
// Each chip surfaces its filename/preview, byte/line/token metadata, upload state, expandable preview,
// 1-click size-gated reverse inline unwrap, and remove action using monochrome DESIGN.md tokens.
// A chip without a live upload (failed, or uploads unavailable here) says "Sent inline": its body goes in the message.
// Open shows the whole paste in the pasted-text viewer, its own chunk (deferredPastedTextViewer.ts).

const PREVIEW_MAX_CHARS = 8_000;
const DEFAULT_PASTED_TEXT_FILENAME = "pasted-text.txt";
// Keyboard focus shows on every control of the strip, as on the chip's own toggle.
const FOCUS_RING = "focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring";

function copyTextSafe(text: string, onCopied: () => void): void {
  if (typeof navigator === "undefined" || !navigator.clipboard?.writeText) return;
  void navigator.clipboard.writeText(text).then(onCopied, () => undefined);
}

export function LargePasteStrip(props: {
  readonly pastes: ReadonlyArray<LargePasteChip>;
  readonly uploadItems?: ReadonlyArray<ComposerUploadItem> | undefined;
  /** Whether chips upload in this composer now; without an upload a chip is sent inline. */
  readonly uploadsAvailable?: boolean | undefined;
  readonly draftChars?: number | undefined;
  readonly disabled?: boolean;
  readonly onRemove: (id: string) => void;
  readonly onExpandInline?: (id: string) => void;
  readonly onRetryUpload?: ((uploadId: string) => void) | undefined;
  /** Swaps a chip for a revision edited in the viewer; without it the viewer is read-only. */
  readonly onReplace?: ((id: string, next: LargePasteChip) => boolean) | undefined;
}) {
  const t = useWebT();
  const locale = useWebLocale();
  const {
    pastes,
    uploadItems = [],
    uploadsAvailable = false,
    draftChars = 0,
    disabled = false,
    onRemove,
    onExpandInline,
    onRetryUpload,
    onReplace,
  } = props;
  const [previewId, setPreviewId] = useState<string | null>(null);
  const [viewerId, setViewerId] = useState<string | null>(null);
  const [copiedId, setCopiedId] = useState<string | null>(null);
  const stripRef = useRef<HTMLDivElement | null>(null);
  const previewOpen = pastes.some((paste) => paste.id === previewId);

  // PR-037: Escape with focus in the strip collapses the open preview and puts focus back on its chip (the escape stack's
  // overlay tier, like the preview session cards). With no preview open, or a dialog or menu above, the key is not ours.
  useEscapeLayer({
    tier: "overlayPanel",
    enabled: previewOpen,
    claims: (event) =>
      !event.altKey && !event.ctrlKey && !event.metaKey && !event.shiftKey &&
      event.target instanceof Node && stripRef.current?.contains(event.target) === true && !escapeOwnedAbove(event.target),
    onEscape: () => {
      const toggle = stripRef.current?.querySelector<HTMLButtonElement>(`[data-large-paste-toggle="${CSS.escape(previewId ?? "")}"]`);
      setPreviewId(null);
      toggle?.focus();
    },
  });

  const pastedTextBytes = pastes.reduce((sum, item) => sum + item.byteLength, 0);
  const budget = summarizeComposerContextBudget({
    draftChars,
    pastedTextBytes,
    attachmentCount: pastes.length,
  });

  if (pastes.length === 0 && !budget.draftNearLimit) return null;

  const activePreview = pastes.find((paste) => paste.id === previewId) ?? null;
  const activePreviewFileName = activePreview
    ? activePreview.fileName || DEFAULT_PASTED_TEXT_FILENAME
    : "";
  const activePreviewTokens = activePreview
    ? typeof activePreview.estimatedTokens === "number" && activePreview.estimatedTokens > 0
      ? activePreview.estimatedTokens
      : estimatePastedTextTokens(activePreview.byteLength)
    : 0;
  const uploadByPasteId = new Map<string, ComposerUploadItem>();
  for (const item of uploadItems) {
    if (item.pasteChipId) uploadByPasteId.set(item.pasteChipId, item);
  }
  const viewerChip = pastes.find((paste) => paste.id === viewerId) ?? null;
  // A revision edited in the viewer takes the chip's place under a new id: the viewer and the preview follow it.
  const replaceFromViewer = (id: string, next: LargePasteChip): boolean => {
    if (!onReplace || !onReplace(id, next)) return false;
    setViewerId((current) => (current === id ? next.id : current));
    setPreviewId((current) => (current === id ? next.id : current));
    return true;
  };

  return (
    <div ref={stripRef} data-composer-large-pastes="true" className="mb-2 flex flex-col gap-1.5">
      {pastes.length > 0 ? (
        <div
          className="flex flex-wrap items-center gap-1.5"
          role="list"
          aria-label={t("composer.collapsedPastedText")}
        >
          {pastes.map((paste) => {
            const expanded = activePreview?.id === paste.id;
            const label = formatLargePasteLabel(paste.byteLength, paste.lineCount, t);
            const upload = uploadByPasteId.get(paste.id);
            const fileName = paste.fileName || DEFAULT_PASTED_TEXT_FILENAME;
            const preview = paste.preview ?? "";
            const estimatedTokens =
              typeof paste.estimatedTokens === "number" && paste.estimatedTokens > 0
                ? paste.estimatedTokens
                : estimatePastedTextTokens(paste.byteLength);
            const canUnwrap =
              (paste.canInlineUnwrap ?? true) && canUnwrapPastedTextInline(paste.text, draftChars);
            const showPreviewSnippet = preview.length > 0 && preview !== fileName;
            // No live upload: the body is sent inside the message (expandComposerPayload) when it fits there.
            const sendsInline = upload?.status === "failed" || (upload === undefined && !uploadsAvailable);
            const inlineFits = canSendPastedTextInline(paste);
            return (
              <div
                key={paste.id}
                role="listitem"
                data-large-paste-chip={paste.id}
                data-paste-filename={fileName}
                data-paste-upload-status={upload?.status}
                className="inline-flex max-w-full items-center gap-1 rounded-md border border-border/80 bg-muted/60 px-2 py-1 text-xs text-foreground"
              >
                <button
                  type="button"
                  data-large-paste-toggle={paste.id}
                  className={"inline-flex min-w-0 items-center gap-1.5 text-left hover:text-foreground " + FOCUS_RING}
                  aria-expanded={expanded}
                  aria-label={t(expanded ? "composer.hidePreview" : "composer.preview", {
                    label,
                  })}
                  onClick={() => {
                    setCopiedId(null);
                    void PastedTextViewerDialog.preload().catch(() => undefined);
                    setPreviewId((current) => (current === paste.id ? null : paste.id));
                  }}
                >
                  <FileTextIcon
                    className="size-3.5 shrink-0 text-muted-foreground"
                    aria-hidden="true"
                  />
                  <span className="truncate font-medium">{label}</span>
                  <span className="hidden shrink-0 font-mono text-xs text-muted-foreground sm:inline">
                    {fileName}
                  </span>
                  <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
                    {t("composer.pastedTextTokens", { tokens: estimatedTokens })}
                  </span>
                  {expanded ? (
                    <ChevronDownIcon
                      className="size-3 shrink-0 text-muted-foreground"
                      aria-hidden="true"
                    />
                  ) : (
                    <ChevronRightIcon
                      className="size-3 shrink-0 text-muted-foreground"
                      aria-hidden="true"
                    />
                  )}
                </button>
                {upload?.status === "uploading" ? (
                  <span
                    data-large-paste-uploading={paste.id}
                    className="shrink-0 text-xs text-muted-foreground tabular-nums"
                  >
                    {formatAttachmentUploadProgress(upload.progress ?? 0)}
                  </span>
                ) : sendsInline ? (
                  <span className="inline-flex shrink-0 items-center gap-0.5 text-xs">
                    {inlineFits ? (
                      <HintTooltip
                        label={
                          upload?.status === "failed"
                            ? t("composer.pastedTextSentInlineFailed", { reason: upload.reason ?? t("composer.uploadFailed") })
                            : t("composer.pastedTextSentInlineHint")
                        }
                        describe
                      >
                        <span
                          data-large-paste-sent-inline={paste.id}
                          className="rounded-sm border border-border/80 px-1 text-muted-foreground"
                        >
                          {t("composer.pastedTextSentInline")}
                        </span>
                      </HintTooltip>
                    ) : (
                      <HintTooltip label={upload?.reason ?? t("composer.pastedTextInlineTooLarge")} describe>
                        <span
                          data-large-paste-inline-too-large={paste.id}
                          className="inline-flex items-center gap-0.5 text-destructive"
                        >
                          <CircleAlertIcon className="size-3" aria-hidden="true" />
                          {t("composer.pastedTextInlineTooLarge")}
                        </span>
                      </HintTooltip>
                    )}
                    {upload?.status === "failed" && upload.retryable && onRetryUpload ? (
                      <button
                        type="button"
                        data-large-paste-retry={paste.id}
                        className={"inline-flex size-4 items-center justify-center rounded-sm text-muted-foreground hover:bg-accent hover:text-foreground " + FOCUS_RING}
                        aria-label={t("composer.retryUpload", { name: fileName })}
                        onClick={() => onRetryUpload(upload.id)}
                      >
                        <RefreshIcon className="size-3" />
                      </button>
                    ) : null}
                  </span>
                ) : null}
                {onExpandInline && !disabled ? (
                  <HintTooltip
                    label={
                      canUnwrap
                        ? t("composer.expandIntoEditor")
                        : t("composer.pasteInlineTooLarge")
                    }
                    describe
                  >
                    <button
                      type="button"
                      data-large-paste-inline={paste.id}
                      aria-disabled={!canUnwrap || undefined}
                      className={
                        canUnwrap
                          ? "shrink-0 rounded-sm px-1 text-xs text-muted-foreground hover:bg-accent hover:text-foreground " + FOCUS_RING
                          : "shrink-0 cursor-not-allowed rounded-sm px-1 text-xs text-muted-foreground/50 " + FOCUS_RING
                      }
                      aria-label={
                        canUnwrap
                          ? t("composer.expandPaste", { label })
                          : t("composer.pasteInlineTooLarge")
                      }
                      onClick={() => {
                        if (!canUnwrap) return;
                        if (previewId === paste.id) setPreviewId(null);
                        onExpandInline(paste.id);
                      }}
                    >
                      {t("composer.pasteInline")}
                    </button>
                  </HintTooltip>
                ) : null}
                {!disabled ? (
                  <button
                    type="button"
                    data-large-paste-remove={paste.id}
                    className={"inline-flex size-4 shrink-0 items-center justify-center rounded-sm text-muted-foreground hover:bg-accent hover:text-foreground " + FOCUS_RING}
                    aria-label={t("composer.remove", { label })}
                    onClick={() => {
                      if (previewId === paste.id) setPreviewId(null);
                      onRemove(paste.id);
                    }}
                  >
                    <XIcon className="size-3" aria-hidden="true" />
                  </button>
                ) : null}
                {showPreviewSnippet ? (
                  <span className="sr-only">{preview}</span>
                ) : null}
              </div>
            );
          })}
        </div>
      ) : null}
      {pastes.length > 0 || budget.draftNearLimit ? (
        <div
          data-composer-context-budget="true"
          className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground tabular-nums"
        >
          {pastes.length > 0 ? (
            <span data-pasted-text-budget="true">
              {t("composer.pastedTextBudget", {
                count: pastes.length,
                size: formatComposerByteSize(budget.pastedTextBytes),
                tokens: budget.estimatedPastedTokens,
              })}
            </span>
          ) : null}
          {budget.draftNearLimit ? (
            <span
              data-draft-limit-pill={budget.draftOverLimit ? "over" : "near"}
              className={budget.draftOverLimit ? "font-medium text-destructive" : undefined}
            >
              {budget.draftOverLimit
                ? t("composer.draftOverLimit", { max: budget.maxInputChars.toLocaleString(locale) })
                : t("composer.draftNearLimit", {
                    count: budget.draftChars.toLocaleString(locale),
                    max: budget.maxInputChars.toLocaleString(locale),
                  })}
            </span>
          ) : null}
        </div>
      ) : null}
      {activePreview ? (
        <div
          data-large-paste-preview={activePreview.id}
          className="rounded-md border border-border/70 bg-muted/40"
        >
          <div className="flex items-center justify-between gap-2 border-b border-border/60 px-2.5 py-1 text-xs text-muted-foreground">
            <span className="min-w-0 truncate font-mono">{activePreviewFileName}</span>
            <div className="flex shrink-0 items-center gap-2">
              <span className="tabular-nums">
                {formatComposerByteSize(activePreview.byteLength)} ·{" "}
                {t("composer.pastedTextTokens", { tokens: activePreviewTokens })}
              </span>
              <button
                type="button"
                data-large-paste-open={activePreview.id}
                className={"inline-flex items-center gap-1 rounded-sm px-1.5 py-0.5 text-xs text-muted-foreground hover:bg-accent hover:text-foreground " + FOCUS_RING}
                aria-label={t("composer.pastedTextOpenViewer", { name: activePreviewFileName })}
                onPointerEnter={() => void PastedTextViewerDialog.preload().catch(() => undefined)}
                onClick={() => setViewerId(activePreview.id)}
              >
                <MaximizeIcon className="size-3" aria-hidden="true" />
                <span>{t("composer.pastedTextOpen")}</span>
              </button>
              <button
                type="button"
                data-large-paste-copy={activePreview.id}
                className={"inline-flex items-center gap-1 rounded-sm px-1.5 py-0.5 text-xs text-muted-foreground hover:bg-accent hover:text-foreground " + FOCUS_RING}
                aria-label={t("composer.pastedTextCopy")}
                onClick={() =>
                  copyTextSafe(activePreview.text, () => setCopiedId(activePreview.id))
                }
              >
                <CopyIcon className="size-3" aria-hidden="true" />
                <span>
                  {copiedId === activePreview.id
                    ? t("composer.pastedTextCopied")
                    : t("composer.pastedTextCopy")}
                </span>
              </button>
            </div>
          </div>
          {/* Focusable so a keyboard can scroll a long paste; Escape from here collapses it too. */}
          <pre
            tabIndex={0}
            aria-label={activePreviewFileName}
            className={"max-h-48 overflow-y-auto rounded-b-md px-2.5 py-1.5 font-mono text-xs leading-relaxed whitespace-pre-wrap break-words text-muted-foreground " + FOCUS_RING}
          >
            {activePreview.text.length > PREVIEW_MAX_CHARS
              ? `${activePreview.text.slice(0, PREVIEW_MAX_CHARS)}…`
              : activePreview.text}
          </pre>
        </div>
      ) : null}
      <PastedTextViewerDialog
        chip={viewerChip}
        editable={!disabled && onReplace !== undefined}
        onClose={() => setViewerId(null)}
        onReplace={replaceFromViewer}
      />
    </div>
  );
}
