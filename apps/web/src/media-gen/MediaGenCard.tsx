import { useState, type ReactNode } from "react";
import {
  formatMediaDimensions,
  formatMediaDuration,
  mediaAspect,
  validateMediaOutputPath,
  type MediaGenCardData,
} from "@goat2/client";
import { useWebT } from "../i18n/index.ts";
import { DisclosureFold, MediaRevealFrame } from "../motion/index.ts";
import { fetchMediaLibraryItemForAttachment, saveMediaOutputViaApi } from "./api.ts";
import { useMediaCapabilities } from "./capabilitiesStore.ts";
import { formatMediaModelDisplayName, sanitizeMediaErrorMessage } from "./displayFormat.ts";
import { openMediaStudio } from "./studio.ts";
import {
  AlertSmallIcon,
  CheckSmallIcon,
  CopyPathIcon,
  EditPencilIcon,
  GalleryIcon,
  InfoIcon,
  RerollIcon,
  SavePathIcon,
} from "./icons.tsx";
import { HintButton } from "./HintButton.tsx";
import { localizeFixedMessage } from "../settings/fixedMessages.ts";

export interface MediaGenCardProps {
  readonly threadId: string;
  readonly data: MediaGenCardData;
  /** Resolved HTTP/blob URL for direct rendering when no custom media slot is provided. */
  readonly mediaSrc?: string | null | undefined;
  /** Optional custom media preview node (e.g. ChatMarkdownAssetImage inside timeline seam). */
  readonly mediaSlot?: ReactNode;
  readonly onOpenViewer?: (() => void) | undefined;
  readonly onSavedPathChange?: ((savedPath: string) => void) | undefined;
  /** Opens the item in the thread's right panel (the timeline seam passes it). */
  readonly onInspect?: ((tab: { readonly attachmentId: string; readonly title: string }) => void) | undefined;
}

function statusHeadingKey(data: MediaGenCardData) {
  if (data.status === "failed") return "mediaGen.card.failed" as const;
  if (data.status === "interrupted") return "mediaGen.card.interrupted" as const;
  if (data.kind === "video") return "mediaGen.card.generatingVideo" as const;
  if (data.operation === "edit_image") return "mediaGen.card.editingImage" as const;
  return "mediaGen.card.generatingImage" as const;
}

/** A generated image or video in the chat: the media first, one quiet line under it, actions on hover or as icons. */
export function MediaGenCard({ threadId, data, mediaSrc, mediaSlot, onOpenViewer, onSavedPathChange, onInspect }: MediaGenCardProps) {
  const t = useWebT();
  const caps = useMediaCapabilities();
  const [savedPath, setSavedPath] = useState<string | undefined>(data.savedPath);
  const [saveOpen, setSaveOpen] = useState(false);
  const [saveInput, setSaveInput] = useState(
    data.savedPath ?? (data.kind === "video" ? "assets/render.mp4" : "assets/render.png"),
  );
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const [loadedSrc, setLoadedSrc] = useState<string | null>(null);
  const completed = data.status === "completed";
  const imgReady = mediaSrc !== null && mediaSrc !== undefined && loadedSrc === mediaSrc;
  const effectivePath = savedPath ?? data.savedPath ?? data.blobPath;
  const modelLabel = formatMediaModelDisplayName(data.provider, data.model, caps.data);
  const meta = [modelLabel, formatMediaDimensions(data.width, data.height), formatMediaDuration(data.durationMs)]
    .filter((part) => part && part.length > 0)
    .join(" · ");
  const attachmentId = data.attachmentId;
  const cardAspect = data.aspectRatio ? String(mediaAspect(data.aspectRatio)) : "16 / 9";

  async function handleCopyPath() {
    if (!effectivePath) return;
    try {
      await navigator.clipboard.writeText(effectivePath);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1600);
    } catch {
      setCopied(false);
    }
  }

  async function handleSaveSubmit() {
    if (!attachmentId) return;
    const trimmed = saveInput.trim();
    const issue = validateMediaOutputPath(trimmed);
    if (!trimmed || issue) {
      setSaveError(issue?.message ?? t("mediaGen.card.savePlaceholder"));
      return;
    }
    setSaving(true);
    setSaveError(null);
    try {
      const result = await saveMediaOutputViaApi(threadId, { attachmentId, outputPath: trimmed });
      setSavedPath(result.savedPath);
      setSaveOpen(false);
      onSavedPathChange?.(result.savedPath);
    } catch (err: unknown) {
      const rawMessage =
        typeof err === "object" && err !== null && "message" in err && typeof err.message === "string"
          ? err.message
          : null;
      setSaveError(localizeFixedMessage(sanitizeMediaErrorMessage(rawMessage, t("mediaGen.card.failed"), t)));
    }
    setSaving(false);
  }

  /** Edit / Reuse open the Studio with this item; without a library entry Reuse still carries the prompt. */
  async function openInStudio(intent: "edit" | "reuse") {
    const item = attachmentId ? await fetchMediaLibraryItemForAttachment(attachmentId, threadId).catch(() => null) : null;
    if (item) openMediaStudio({ item, intent });
    else openMediaStudio({ prompt: data.prompt ?? "" });
  }

  function inspect() {
    if (attachmentId && onInspect) onInspect({ attachmentId, title: data.prompt?.slice(0, 40) || t("mediaGen.panel.title") });
    else onOpenViewer?.();
  }

  const iconBtn =
    "inline-flex size-7 items-center justify-center rounded-md text-muted-foreground transition-[background-color,color,transform] duration-[90ms] hover:bg-muted/60 hover:text-foreground hover:duration-0 active:scale-95 active:duration-[30ms] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring";

  return (
    <article
      data-media-gen-card={data.kind}
      data-media-gen-status={data.status}
      className="group/media my-2 w-full max-w-[32rem]"
    >
      <div className="relative overflow-hidden rounded-[10px] bg-muted/30">
        {data.status === "running" ? (
          <div
            data-media-gen-loading="true"
            className="relative mx-auto flex max-h-[24rem] w-full items-end overflow-hidden bg-muted/40 p-3"
            style={{ aspectRatio: cardAspect }}
          >
            <div className="ms-pending-bg" aria-hidden="true">
              <MediaRevealFrame phase="loading" className="ms-reveal-fill" style={{ aspectRatio: cardAspect }} />
            </div>
            <span className="relative z-10 text-xs text-muted-foreground">{t(statusHeadingKey(data))}</span>
          </div>
        ) : data.status === "failed" || data.status === "interrupted" ? (
          <div role="alert" className="flex items-start gap-2 px-3 py-3 text-xs text-foreground">
            <AlertSmallIcon className="mt-0.5 size-3.5 shrink-0 text-muted-foreground" />
            <span className="min-w-0 break-words">
              {sanitizeMediaErrorMessage(data.errorMessage, t(statusHeadingKey(data)), t)}
            </span>
          </div>
        ) : mediaSlot ? (
          <div className="flex items-center justify-center">{mediaSlot}</div>
        ) : mediaSrc ? (
          data.kind === "video" ? (
            <video controls playsInline preload="metadata" src={mediaSrc} className="block max-h-[24rem] w-full bg-black object-contain" />
          ) : (
            <MediaRevealFrame
              phase={imgReady ? "ready" : "loading"}
              className="ms-reveal-inline"
              style={{ aspectRatio: data.width && data.height ? `${data.width} / ${data.height}` : cardAspect }}
            >
              <img
                ref={(node) => {
                  if (node && node.complete && node.naturalWidth > 0 && loadedSrc !== mediaSrc) {
                    setLoadedSrc(mediaSrc);
                  }
                }}
                src={mediaSrc}
                alt={data.prompt ?? ""}
                onLoad={() => setLoadedSrc(mediaSrc)}
                onError={() => setLoadedSrc(mediaSrc)}
                className="block h-full max-h-[24rem] w-full object-contain"
              />
            </MediaRevealFrame>
          )
        ) : null}
        {completed && attachmentId && onInspect ? (
          <div className="pointer-events-none absolute right-2 top-2 z-20 flex gap-1 opacity-0 transition-opacity duration-[90ms] group-hover/media:pointer-events-auto group-hover/media:opacity-100 group-hover/media:duration-0 group-focus-within/media:pointer-events-auto group-focus-within/media:opacity-100">
            <HintButton type="button" className="ms-chip-btn" data-media-gen-inspect="" aria-label={t("mediaGen.action.inspect")} hint={t("mediaGen.action.inspect")} onClick={inspect}>
              <InfoIcon className="size-3.5" />
            </HintButton>
            <HintButton type="button" className="ms-chip-btn" data-media-gen-open-studio="" aria-label={t("mediaGen.action.openStudio")} hint={t("mediaGen.action.openStudio")} onClick={() => void openInStudio("reuse")}>
              <GalleryIcon className="size-3.5" />
            </HintButton>
          </div>
        ) : null}
      </div>

      <div className="mt-1 flex items-center gap-1">
        <div className="min-w-0 flex-1 px-0.5">
          {data.prompt ? <p className="truncate text-xs text-foreground/85">{data.prompt}</p> : null}
          {meta ? <p className="truncate text-xs text-muted-foreground">{meta}</p> : null}
        </div>
        <HintButton type="button" className={iconBtn} aria-label={t("mediaGen.action.reuse")} hint={t("mediaGen.action.reuse")} onClick={() => void openInStudio("reuse")} data-media-gen-reuse="">
          <RerollIcon className="size-3.5" />
        </HintButton>
        {completed && data.kind === "image" ? (
          <HintButton type="button" className={iconBtn} aria-label={t("mediaGen.action.edit")} hint={t("mediaGen.action.edit")} onClick={() => void openInStudio("edit")} data-media-gen-edit="">
            <EditPencilIcon className="size-3.5" />
          </HintButton>
        ) : null}
        {completed && attachmentId ? (
          <HintButton
            type="button"
            className={iconBtn}
            aria-label={t("mediaGen.card.saveToPath")}
            hint={savedPath ? t("mediaGen.card.savedTo", { path: savedPath }) : t("mediaGen.card.saveToPath")}
            aria-expanded={saveOpen}
            onClick={() => { setSaveOpen((v) => !v); setSaveError(null); }}
          >
            {savedPath ? <CheckSmallIcon className="size-3.5" /> : <SavePathIcon className="size-3.5" />}
          </HintButton>
        ) : null}
        {effectivePath ? (
          <HintButton type="button" className={iconBtn} aria-label={t("mediaGen.card.copyPath")} hint={t("mediaGen.card.copyPath")} onClick={() => void handleCopyPath()}>
            {copied ? <CheckSmallIcon className="size-3.5" /> : <CopyPathIcon className="size-3.5" />}
          </HintButton>
        ) : null}
      </div>

      <DisclosureFold open={saveOpen}>
        <div className="mt-1 flex flex-col gap-1">
          <div className="flex items-center gap-1.5">
            <input
              type="text"
              value={saveInput}
              onChange={(e) => { setSaveInput(e.target.value); setSaveError(null); }}
              onKeyDown={(e) => { if (e.key === "Enter" && !e.nativeEvent.isComposing) void handleSaveSubmit(); }}
              placeholder={t("mediaGen.card.savePlaceholder")}
              aria-label={t("mediaGen.card.saveToPath")}
              className="h-7 min-w-0 flex-1 rounded-md border border-border bg-background px-2 font-mono text-xs text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
            />
            <button
              type="button"
              disabled={saving}
              onClick={() => void handleSaveSubmit()}
              className="inline-flex h-7 shrink-0 items-center rounded-md bg-foreground px-2.5 text-xs font-medium text-background transition-[opacity,transform] duration-[90ms] hover:opacity-90 active:scale-[0.98] disabled:opacity-50"
            >
              {saving ? t("mediaGen.card.saving") : t("mediaGen.card.saveConfirm")}
            </button>
          </div>
          {saveError ? <div role="alert" className="text-xs text-destructive">{saveError}</div> : null}
        </div>
      </DisclosureFold>
    </article>
  );
}
