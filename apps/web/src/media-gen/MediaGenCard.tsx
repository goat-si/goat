import { useState, type ReactNode } from "react";
import {
  formatMediaDimensions,
  formatMediaDuration,
  formatMediaProviderLabel,
  validateMediaOutputPath,
  type MediaGenCardData,
} from "@goat2/client";
import { useWebT } from "../i18n/index.ts";
import { saveMediaOutputViaApi } from "./api.ts";
import { requestOpenMediaGenStudio } from "./events.ts";
import {
  AlertSmallIcon,
  CheckSmallIcon,
  CopyPathIcon,
  EditPencilIcon,
  ExpandViewerIcon,
  MediaImageIcon,
  MediaVideoIcon,
  RerollIcon,
  SavePathIcon,
} from "./icons.tsx";

export interface MediaGenCardProps {
  readonly threadId: string;
  readonly data: MediaGenCardData;
  /** Resolved HTTP/blob URL for direct rendering when no custom media slot is provided. */
  readonly mediaSrc?: string | null | undefined;
  /** Optional custom media preview node (e.g. ChatMarkdownAssetImage inside timeline seam). */
  readonly mediaSlot?: ReactNode;
  readonly onOpenViewer?: (() => void) | undefined;
  readonly onSavedPathChange?: ((savedPath: string) => void) | undefined;
}

function statusHeadingKey(data: MediaGenCardData) {
  if (data.status === "failed") return "mediaGen.card.failed" as const;
  if (data.status === "interrupted") return "mediaGen.card.interrupted" as const;
  if (data.status === "running") {
    if (data.kind === "video") return "mediaGen.card.generatingVideo" as const;
    if (data.operation === "edit_image") return "mediaGen.card.editingImage" as const;
    return "mediaGen.card.generatingImage" as const;
  }
  if (data.kind === "video") return "mediaGen.card.generatedVideo" as const;
  if (data.operation === "edit_image") return "mediaGen.card.editedImage" as const;
  return "mediaGen.card.generatedImage" as const;
}

export function MediaGenCard({
  threadId,
  data,
  mediaSrc,
  mediaSlot,
  onOpenViewer,
  onSavedPathChange,
}: MediaGenCardProps) {
  const t = useWebT();
  const [savedPath, setSavedPath] = useState<string | undefined>(data.savedPath);
  const [saveOpen, setSaveOpen] = useState(false);
  const [saveInput, setSaveInput] = useState(
    data.savedPath ?? (data.kind === "video" ? "assets/render.mp4" : "assets/render.png"),
  );
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [saveNotice, setSaveNotice] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);

  const effectivePath = savedPath ?? data.savedPath ?? data.blobPath;
  const providerLabel = formatMediaProviderLabel(data.provider, data.model);
  const dimensionsLabel = formatMediaDimensions(data.width, data.height);
  const durationLabel = formatMediaDuration(data.durationMs);
  const canSaveToPath = Boolean(data.attachmentId) && data.status === "completed";

  async function handleCopyPath() {
    if (!effectivePath) return;
    try {
      await navigator.clipboard.writeText(effectivePath);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1800);
    } catch {
      setCopied(false);
    }
  }

  async function handleSaveSubmit() {
    if (!data.attachmentId) return;
    const trimmed = saveInput.trim();
    const issue = validateMediaOutputPath(trimmed);
    if (!trimmed || issue) {
      setSaveError(issue?.message ?? "Enter a destination path.");
      return;
    }
    setSaving(true);
    setSaveError(null);
    setSaveNotice(null);
    try {
      const result = await saveMediaOutputViaApi(threadId, {
        attachmentId: data.attachmentId,
        outputPath: trimmed,
      });
      setSavedPath(result.savedPath);
      setSaveNotice(t("mediaGen.card.savedTo", { path: result.savedPath }));
      setSaveOpen(false);
      onSavedPathChange?.(result.savedPath);
    } catch (err: unknown) {
      const msg =
        typeof err === "object" && err !== null && "message" in err && typeof err.message === "string"
          ? err.message
          : "Failed to save file.";
      setSaveError(msg);
    }
    setSaving(false);
  }

  function handleReroll() {
    requestOpenMediaGenStudio({
      threadId,
      operation: data.operation,
      prompt: data.prompt,
      model: data.model,
      aspectRatio: data.aspectRatio,
      resolution: data.resolution,
      outputPath: savedPath ?? data.savedPath,
    });
  }

  function handleEdit() {
    requestOpenMediaGenStudio({
      threadId,
      operation: data.kind === "video" ? "generate_video" : "edit_image",
      prompt: data.prompt,
      model: data.model,
      aspectRatio: data.aspectRatio,
      resolution: data.resolution,
      referenceImage: effectivePath,
    });
  }

  return (
    <article
      data-media-gen-card={data.kind}
      data-media-gen-status={data.status}
      className="my-2 w-full max-w-[32rem] overflow-hidden rounded-[12px] border border-border/60 bg-card text-card-foreground"
    >
      <header className="flex flex-wrap items-center justify-between gap-2 border-b border-border/50 px-3 py-2">
        <div className="flex min-w-0 items-center gap-1.5 text-xs font-medium text-foreground">
          {data.kind === "video" ? (
            <MediaVideoIcon className="size-3.5 shrink-0 text-muted-foreground" />
          ) : (
            <MediaImageIcon className="size-3.5 shrink-0 text-muted-foreground" />
          )}
          <span className="truncate">{t(statusHeadingKey(data))}</span>
        </div>
        {providerLabel ? (
          <span className="truncate rounded-md border border-border/60 bg-muted/40 px-1.5 py-0.5 font-mono text-[11px] text-muted-foreground">
            {providerLabel}
          </span>
        ) : null}
      </header>

      <div className="bg-muted/25">
        {data.status === "running" ? (
          <div
            data-media-gen-loading="true"
            className="flex aspect-video w-full flex-col items-center justify-center gap-2 bg-muted/40 px-4 text-center"
          >
            <div className="h-1.5 w-24 animate-pulse rounded-full bg-foreground/20" />
            <span className="text-xs text-muted-foreground">{t(statusHeadingKey(data))}</span>
          </div>
        ) : data.status === "failed" ? (
          <div
            role="alert"
            className="flex items-start gap-2 px-3 py-3 text-xs text-destructive"
          >
            <AlertSmallIcon className="mt-0.5 size-3.5 shrink-0" />
            <span className="min-w-0 break-words">
              {data.errorMessage ?? t("mediaGen.card.failed")}
            </span>
          </div>
        ) : mediaSlot ? (
          <div className="flex items-center justify-center p-2">{mediaSlot}</div>
        ) : mediaSrc ? (
          data.kind === "video" ? (
            <video
              controls
              playsInline
              preload="metadata"
              src={mediaSrc}
              className="block max-h-[24rem] w-full bg-black object-contain"
            />
          ) : (
            <img
              src={mediaSrc}
              alt={data.prompt ?? t("mediaGen.card.generatedImage")}
              className="block max-h-[24rem] w-full object-contain"
            />
          )
        ) : null}
      </div>

      <div className="space-y-2 px-3 py-2.5">
        <div className="flex flex-wrap items-center gap-1.5 text-[11px] text-muted-foreground">
          {dimensionsLabel ? (
            <span className="rounded-md border border-border/50 bg-muted/35 px-1.5 py-0.5 font-mono">
              {dimensionsLabel}
            </span>
          ) : null}
          {durationLabel ? (
            <span className="rounded-md border border-border/50 bg-muted/35 px-1.5 py-0.5 font-mono">
              {durationLabel}
            </span>
          ) : null}
          {data.aspectRatio ? (
            <span className="rounded-md border border-border/50 bg-muted/35 px-1.5 py-0.5 font-mono">
              {data.aspectRatio}
            </span>
          ) : null}
          {data.resolution ? (
            <span className="rounded-md border border-border/50 bg-muted/35 px-1.5 py-0.5 font-mono">
              {data.resolution}
            </span>
          ) : null}
          {data.referenceCount > 0 ? (
            <span className="rounded-md border border-border/50 bg-muted/35 px-1.5 py-0.5">
              {t("mediaGen.card.references", { count: data.referenceCount })}
            </span>
          ) : null}
          {data.keyframeCount > 0 ? (
            <span className="rounded-md border border-border/50 bg-muted/35 px-1.5 py-0.5">
              {t("mediaGen.card.keyframes", { count: data.keyframeCount })}
            </span>
          ) : null}
          {data.hasAudio ? (
            <span className="rounded-md border border-border/50 bg-muted/35 px-1.5 py-0.5">
              {t("mediaGen.card.audio")}
            </span>
          ) : null}
          {data.transparentBackground ? (
            <span className="rounded-md border border-border/50 bg-muted/35 px-1.5 py-0.5">
              {t("mediaGen.card.transparent")}
            </span>
          ) : null}
        </div>

        {data.prompt ? (
          <p className="line-clamp-2 text-xs leading-relaxed text-foreground/90">{data.prompt}</p>
        ) : null}

        {data.revisedPrompt && data.revisedPrompt !== data.prompt ? (
          <details className="text-[11px] text-muted-foreground">
            <summary className="cursor-pointer select-none hover:text-foreground">
              {t("mediaGen.card.revisedPrompt")}
            </summary>
            <p className="mt-1 leading-relaxed text-muted-foreground">{data.revisedPrompt}</p>
          </details>
        ) : null}

        {effectivePath ? (
          <div className="truncate font-mono text-[11px] text-muted-foreground">
            {effectivePath}
          </div>
        ) : null}

        {saveNotice ? (
          <div className="text-[11px] text-foreground">{saveNotice}</div>
        ) : null}

        {saveOpen ? (
          <div className="flex flex-col gap-1.5 rounded-lg border border-border/60 bg-muted/30 p-2">
            <div className="flex items-center gap-1.5">
              <input
                type="text"
                value={saveInput}
                onChange={(e) => {
                  setSaveInput(e.target.value);
                  setSaveError(null);
                }}
                placeholder={t("mediaGen.card.savePlaceholder")}
                aria-label={t("mediaGen.card.saveToPath")}
                className="min-w-0 flex-1 rounded-md border border-border bg-background px-2 py-1 font-mono text-xs text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
              />
              <button
                type="button"
                disabled={saving}
                onClick={() => void handleSaveSubmit()}
                className="inline-flex h-7 shrink-0 items-center rounded-md bg-foreground px-2.5 text-xs font-medium text-background transition-opacity hover:opacity-90 disabled:opacity-50"
              >
                {saving ? t("mediaGen.card.saving") : t("mediaGen.card.saveConfirm")}
              </button>
            </div>
            {saveError ? (
              <div role="alert" className="text-[11px] text-destructive">
                {saveError}
              </div>
            ) : null}
          </div>
        ) : null}

        <div className="flex flex-wrap items-center gap-1 pt-0.5">
          {canSaveToPath ? (
            <button
              type="button"
              onClick={() => {
                setSaveOpen((prev) => !prev);
                setSaveError(null);
              }}
              className="inline-flex h-7 items-center gap-1 rounded-md border border-border/60 bg-background px-2 text-xs text-foreground transition-colors hover:bg-muted/60 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
            >
              <SavePathIcon className="size-3.5 text-muted-foreground" />
              <span>{t("mediaGen.card.saveToPath")}</span>
            </button>
          ) : null}
          {effectivePath ? (
            <button
              type="button"
              onClick={() => void handleCopyPath()}
              className="inline-flex h-7 items-center gap-1 rounded-md border border-border/60 bg-background px-2 text-xs text-foreground transition-colors hover:bg-muted/60 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
            >
              {copied ? (
                <CheckSmallIcon className="size-3.5 text-foreground" />
              ) : (
                <CopyPathIcon className="size-3.5 text-muted-foreground" />
              )}
              <span>{copied ? t("mediaGen.card.copied") : t("mediaGen.card.copyPath")}</span>
            </button>
          ) : null}
          {onOpenViewer && data.status === "completed" ? (
            <button
              type="button"
              onClick={onOpenViewer}
              className="inline-flex h-7 items-center gap-1 rounded-md border border-border/60 bg-background px-2 text-xs text-foreground transition-colors hover:bg-muted/60 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
            >
              <ExpandViewerIcon className="size-3.5 text-muted-foreground" />
              <span>{t("mediaGen.card.openViewer")}</span>
            </button>
          ) : null}
          <button
            type="button"
            onClick={handleReroll}
            className="inline-flex h-7 items-center gap-1 rounded-md border border-border/60 bg-background px-2 text-xs text-foreground transition-colors hover:bg-muted/60 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
          >
            <RerollIcon className="size-3.5 text-muted-foreground" />
            <span>{t("mediaGen.card.reroll")}</span>
          </button>
          {data.status === "completed" ? (
            <button
              type="button"
              onClick={handleEdit}
              className="inline-flex h-7 items-center gap-1 rounded-md border border-border/60 bg-background px-2 text-xs text-foreground transition-colors hover:bg-muted/60 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
            >
              <EditPencilIcon className="size-3.5 text-muted-foreground" />
              <span>{t("mediaGen.card.edit")}</span>
            </button>
          ) : null}
        </div>
      </div>
    </article>
  );
}
