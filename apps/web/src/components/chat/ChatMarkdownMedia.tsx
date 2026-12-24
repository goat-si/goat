// Seam (lane F / Wave 2C / goat2_chat_media_parity S2): replaces v1
// apps/web/src/components/chat/ChatMarkdownMedia.tsx @98ff572b9c2.
// Resolves workspace/tool-output/offloaded images and videos via GOAT 2's host asset URLs
// (useAssetUrlState / useAssetUrlRefresh), reserves aspect-ratio frames to prevent layout jump,
// keys by file identity to prevent flicker on URL refresh, uses lifted MediaVideoPlayer +
// MediaActions, enforces strict media URL sanitization, and opens ExpandedImageDialog with full
// turn/message gallery navigation.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import {
  createContext,
  memo,
  use,
  useRef,
  useState,
  type ComponentProps,
  type CSSProperties,
  type ReactNode,
} from "react";
import type { Element as HastElement } from "hast";
import type { AtomCommandResult } from "~/lib/atomCommands.ts";
import { mediaFileReference, mediaUrlReference } from "@goat2/client/runtime/mediaReference";
import type { AssetResource, EnvironmentId } from "@goat2/contracts";
import {
  classifyMarkdownImageSource,
  isAbsoluteMediaPath,
  markdownImageSourceFragment,
} from "@goat2/client";
import { useWebT, webT } from "../../i18n/index.ts";

export { classifyMarkdownImageSource, isAbsoluteMediaPath, markdownImageSourceFragment };
import { RotateCwIcon, TriangleAlertIcon } from "../solar";
import { MediaActions, type MediaActionSource } from "../media/MediaActions.tsx";
import { MediaVideoPlayer } from "../media/MediaVideoPlayer.tsx";
import { OpenMediaLink } from "../media/OpenMediaLink.tsx";
import { cn } from "../../lib/utils";
import { useAssetUrlRefresh, useAssetUrlState } from "../../assets/assetUrls.ts";
import { formatWorkspaceFileReadError } from "../../files/fileReadError.ts";
import { sanitizeMediaUrl } from "../../timeline/assetUrl.ts";
import { MediaRevealFrame } from "../../motion/index.ts";
import { observeVisibleAnimation } from "../../lib/visibleAnimation.ts";
import { trimEndChars } from "@goat2/client/linear-text";
import type { ExpandedImageItem, ExpandedImagePreview } from "./ExpandedImagePreview.tsx";
import { markdownImageGallery, markdownImageItems } from "./markdownImageGallery.ts";
import "../../i18n/groups/threadView.ts";

type ChatMarkdownAssetResource = AssetResource;

export function assetMediaActionsSource(input: {
  readonly environmentId: EnvironmentId;
  readonly resource: ChatMarkdownAssetResource;
  readonly kind: "image" | "video";
  readonly name: string;
  readonly src: string | null;
  readonly workspaceRoot?: string | undefined;
  readonly originalUrl?: string | undefined;
  readonly downloadable?: boolean | undefined;
}): MediaActionSource {
  const { environmentId, resource } = input;
  const path =
    resource._tag === "media-file"
      ? resource.path
      : resource._tag === "workspace-file" && input.workspaceRoot
        // One backward pass replaces the unanchored trailing-separator regex.
        ? `${trimEndChars(input.workspaceRoot, "/\\")}/${resource.path}`
        : undefined;
  const reference = path
    ? mediaFileReference(path, input.workspaceRoot)
    : input.originalUrl
      ? mediaUrlReference(input.originalUrl)
      : undefined;
  return {
    kind: input.kind,
    name: input.name,
    src: input.src,
    ...(input.downloadable === false ? {} : { asset: { environmentId, resource } }),
    ...(reference ? { reference } : {}),
  };
}

function resourceDisplayName(resource: ChatMarkdownAssetResource, alt: string): string {
  if ("path" in resource && typeof resource.path === "string" && resource.path) {
    const base = resource.path.split(/[\\/]/).at(-1);
    if (base) return base;
  }
  if ("fileName" in resource && typeof resource.fileName === "string" && resource.fileName) {
    return resource.fileName;
  }
  return alt || webT("threadView.image");
}

function resourceMediaIdentity(
  environmentId: EnvironmentId,
  resource: ChatMarkdownAssetResource,
  srcFragment?: string,
): string {
  return JSON.stringify([environmentId, resource, srcFragment ?? ""]);
}

const MEDIA_MAX_WIDTH = "max-w-[min(100%,30rem)]";
const MEDIA_BOUNDS = cn("max-h-[30rem]", MEDIA_MAX_WIDTH);
const MEDIA_FRAME = "rounded-lg border border-border/40";
const MEDIA_CLASS = cn("inline-block! h-auto w-auto object-contain", MEDIA_BOUNDS, MEDIA_FRAME);
const TABLE_CELL_MEDIA_CLASS =
  "inline-block! h-auto max-h-40 w-auto max-w-[min(100%,14rem)] min-w-[3rem] object-contain rounded-md border border-border/50";
const TABLE_CELL_LOADING_FRAME_CLASS =
  "inline-flex! h-20 w-32 items-center justify-center overflow-hidden rounded-md border border-border/50 bg-muted/50 text-xs text-muted-foreground animate-pulse";
const LOADING_FRAME_CLASS = cn(
  "inline-flex! aspect-video w-full items-center justify-center overflow-hidden bg-muted/50 text-xs text-muted-foreground",
  MEDIA_MAX_WIDTH,
  MEDIA_FRAME,
);

function ChatMarkdownImageSlot(props: {
  readonly src: string | null;
  readonly sourceFailed: boolean;
  readonly fileFailure?: string | undefined;
  readonly alt: string;
  readonly displayName: string;
  readonly copyMarkdown?: string | undefined;
  readonly standalone: boolean;
  readonly inTableCell?: boolean | undefined;
  readonly framed: boolean;
  readonly style?: CSSProperties | undefined;
  readonly className?: string | undefined;
  readonly imageProps?: Omit<ComponentProps<"img">, "src" | "alt" | "className" | "style"> | undefined;
  readonly galleryItem: ExpandedImageItem | null;
  readonly actionsSource: MediaActionSource;
  readonly originalUrl?: string | undefined;
  readonly onImageExpand?: ((preview: ExpandedImagePreview) => void) | undefined;
  readonly onRetry?: (() => Promise<unknown>) | undefined;
}) {
  const t = useWebT();
  const [loadedSrc, setLoadedSrc] = useState<string | null>(null);
  const [failedSrc, setFailedSrc] = useState<string | null>(null);
  const [retrying, setRetrying] = useState(false);
  const [loadAttempt, setLoadAttempt] = useState(0);
  const imgRef = useRef<HTMLImageElement | null>(null);

  // Keep the decoded image visible across signed-URL refreshes until the next URL settles.
  const activeSrc = props.src ?? loadedSrc;
  const failed = props.sourceFailed || (activeSrc !== null && failedSrc === activeSrc);
  const settled = activeSrc !== null && !failed && loadedSrc !== null;

  const handleRetry = () => {
    if (retrying) return;
    setRetrying(true);
    void Promise.resolve(props.onRetry?.())
      .then(() => {
        setFailedSrc(null);
        setLoadedSrc(null);
        setLoadAttempt((attempt) => attempt + 1);
      })
      .catch(() => {
        // Keep unavailable state visible until retry succeeds.
      })
      .finally(() => setRetrying(false));
  };

  if (activeSrc === null && !failed) {
    if (props.inTableCell) {
      return (
        <span
          role="status"
          aria-label={t("chat.loadingImage")}
          data-markdown-media-state="loading"
          data-markdown-copy={props.copyMarkdown}
          className={TABLE_CELL_LOADING_FRAME_CLASS}
        >
          <span>{t("chat.loadingImage")}</span>
        </span>
      );
    }
    if (!props.standalone) {
      return (
        <span
          ref={observeVisibleAnimation}
          role="status"
          aria-label={t("chat.loadingImage")}
          data-markdown-media-state="loading"
          data-markdown-copy={props.copyMarkdown}
          className="visible-animate-status-pulse inline-block! h-4 w-16 align-middle rounded-sm bg-muted/60"
        />
      );
    }
    return (
      <MediaRevealFrame
        phase="loading"
        aspectRatio={typeof props.style?.aspectRatio === "string" ? props.style.aspectRatio : "16:9"}
        label={t("chat.loadingImage")}
        data-markdown-media-state="loading"
        data-markdown-copy={props.copyMarkdown}
        className={LOADING_FRAME_CLASS}
        style={props.style}
      />
    );
  }

  if (!activeSrc || failed || retrying) {
    return (
      <ChatMarkdownImageFallback
        alt={props.alt || props.displayName}
        detail={props.fileFailure ? formatWorkspaceFileReadError(props.fileFailure) : undefined}
        copyMarkdown={props.copyMarkdown}
        kind="image"
        standalone={props.standalone}
        inTableCell={props.inTableCell}
        style={props.inTableCell ? undefined : props.style}
        actionsSource={props.actionsSource}
        originalUrl={props.originalUrl}
        onRetry={props.onRetry ? handleRetry : undefined}
        retrying={retrying}
      />
    );
  }

  const attachImage = (node: HTMLImageElement | null) => {
    imgRef.current = node;
    if (!node) return;
    if (node.complete && node.naturalWidth > 0 && loadedSrc !== (node.currentSrc || activeSrc)) {
      setLoadedSrc(node.currentSrc || activeSrc);
    }
    if (props.galleryItem) markdownImageItems.set(node, props.galleryItem);
  };

  const handleExpand = () => {
    if (!props.onImageExpand || !props.galleryItem) return;
    if (imgRef.current) {
      props.onImageExpand(markdownImageGallery(imgRef.current, props.galleryItem));
      return;
    }
    props.onImageExpand({ images: [props.galleryItem], index: 0 });
  };

  const combinedClass = cn(
    props.inTableCell
      ? TABLE_CELL_MEDIA_CLASS
      : props.framed
        ? MEDIA_CLASS
        : "inline-block! h-auto w-auto object-contain",
    !settled &&
      !props.inTableCell &&
      props.standalone &&
      !props.style?.aspectRatio &&
      "min-h-24 bg-muted/40",
    props.onImageExpand && "cursor-zoom-in",
    props.className,
  );
  const imageStyle = props.inTableCell ? undefined : props.style;

  const img = (
    <img
      {...props.imageProps}
      key={loadAttempt}
      ref={attachImage}
      src={activeSrc}
      alt={props.alt}
      decoding="async"
      loading="lazy"
      draggable={false}
      data-markdown-copy={props.copyMarkdown}
      className={combinedClass}
      style={imageStyle}
      onLoad={() => {
        setLoadedSrc(activeSrc);
        setFailedSrc(null);
      }}
      onError={() => {
        setFailedSrc(activeSrc);
        setLoadedSrc(null);
      }}
    />
  );

  const wrapped = props.onImageExpand ? (
    <button
      type="button"
      onClick={handleExpand}
      aria-label={props.alt ? t("chat.expandMedia", { name: props.alt }) : t("chat.expandImage")}
      data-markdown-image-expand=""
      className="inline-block! border-0 bg-transparent p-0 text-left align-middle focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring rounded-lg"
    >
      {img}
    </button>
  ) : (
    img
  );

  return <MediaActions source={props.actionsSource}>{wrapped}</MediaActions>;
}

function ChatMarkdownVideoSlot(props: {
  readonly src: string | null;
  readonly sourceFailed: boolean;
  readonly label: string;
  readonly copyMarkdown?: string | undefined;
  readonly originalUrl?: string | undefined;
  readonly revision?: string | null | undefined;
  readonly style?: CSSProperties | undefined;
  readonly className?: string | undefined;
  readonly actionsSource?: MediaActionSource | undefined;
  readonly onRetry?: (() => Promise<unknown>) | undefined;
  readonly onExpand?: (() => void) | undefined;
}) {
  const t = useWebT();
  return (
    <span
      data-markdown-video=""
      data-markdown-copy={props.copyMarkdown}
      className={cn("relative inline-block! w-full align-middle", MEDIA_MAX_WIDTH, props.className)}
      style={props.style}
    >
      <MediaVideoPlayer
        src={props.src}
        sourceFailed={props.sourceFailed}
        label={props.label}
        originalUrl={props.originalUrl}
        revision={props.revision}
        preload="visible"
        copyMarkdown={props.copyMarkdown}
        className="block w-full"
        videoClassName={cn(MEDIA_BOUNDS, MEDIA_FRAME)}
        onRetry={props.onRetry}
        actionsSource={props.actionsSource}
      />
      {props.src && !props.sourceFailed && props.onExpand ? (
        <button
          type="button"
          onClick={props.onExpand}
          aria-label={t("chat.expandMedia", { name: props.label })}
          data-video-expand-button=""
          className="absolute top-2 right-2 z-10 cursor-pointer rounded-md bg-black/75 px-2 py-0.5 text-3xs font-medium text-white/95 transition-colors hover:bg-black/90 focus-visible:outline-2 focus-visible:outline-white"
        >
          {t("previewSessions.expand")}
        </button>
      ) : null}
    </span>
  );
}

export const ChatMarkdownAssetImage = memo(function ChatMarkdownAssetImage(props: {
  readonly environmentId: EnvironmentId;
  readonly resource: ChatMarkdownAssetResource;
  readonly kind?: "image" | "video";
  readonly alt: string;
  readonly copyMarkdown?: string;
  readonly srcFragment?: string;
  readonly standalone?: boolean | undefined;
  readonly inTableCell?: boolean | undefined;
  readonly maxHeightRem?: number | undefined;
  readonly style?: CSSProperties | undefined;
  readonly className?: string | undefined;
  readonly imageProps?: Omit<ComponentProps<"img">, "src" | "alt" | "className" | "style"> | undefined;
  readonly originalUrl?: string | undefined;
  readonly framed?: boolean | undefined;
  readonly fallbackSrc?: string | undefined;
  readonly workspaceRoot?: string | undefined;
  readonly workspaceMutationId?: string | null | undefined;
  readonly onImageExpand?: ((preview: ExpandedImagePreview) => void) | undefined;
}) {
  const kind = props.kind ?? "image";
  const threadWorkspaceMutationId = use(WorkspaceMutationIdContext);
  const workspaceMutationId =
    props.workspaceMutationId ??
    (kind !== "video" &&
    (props.resource._tag === "media-file" || props.resource._tag === "workspace-file")
      ? threadWorkspaceMutationId
      : undefined);

  const assetState = useAssetUrlState(
    props.environmentId,
    props.resource,
    workspaceMutationId,
    props.workspaceRoot ?? null,
  );
  const refreshUrl = useAssetUrlRefresh(
    props.environmentId,
    props.resource,
    props.workspaceRoot ?? null,
    workspaceMutationId,
  );

  const rawResolved =
    assetState._tag === "Success"
      ? assetState.url + (props.srcFragment ?? "")
      : props.fallbackSrc ?? null;
  const safeSrc = sanitizeMediaUrl(rawResolved, kind);
  const displayName = resourceDisplayName(props.resource, props.alt);
  const knownDimensions = assetState._tag === "Success" ? assetState.imageDimensions : undefined;
  const fileRevision = assetState._tag === "Success" ? (assetState.fileRevision ?? null) : null;
  const maxHeightRem = props.maxHeightRem ?? 30;

  const dimensionStyle =
    kind === "image" && knownDimensions && !props.inTableCell
      ? authoredImageSizeStyle(knownDimensions.width, knownDimensions.height, maxHeightRem)
      : undefined;
  const combinedStyle: CSSProperties | undefined =
    dimensionStyle || props.maxHeightRem || props.style
      ? {
          ...(props.maxHeightRem ? { maxHeight: `${props.maxHeightRem}rem` } : {}),
          ...dimensionStyle,
          ...props.style,
        }
      : undefined;

  const actionsSource = assetMediaActionsSource({
    environmentId: props.environmentId,
    resource: props.resource,
    kind,
    name: displayName,
    src: safeSrc,
    workspaceRoot: props.workspaceRoot,
    originalUrl: props.originalUrl,
  });

  const galleryItem: ExpandedImageItem | null = safeSrc
    ? {
        src: safeSrc,
        name: displayName,
        ...(kind === "video" ? { type: "video" as const } : {}),
        ...(props.originalUrl ? { originalUrl: props.originalUrl } : {}),
        ...(props.srcFragment ? { srcFragment: props.srcFragment } : {}),
        actionsSource,
      }
    : null;

  const sourceFailed =
    (assetState._tag === "Failure" && safeSrc === null) ||
    (assetState._tag === "Success" && safeSrc === null);

  const identity = resourceMediaIdentity(props.environmentId, props.resource, props.srcFragment);

  if (kind === "video") {
    return (
      <ChatMarkdownVideoSlot
        key={identity}
        src={safeSrc}
        sourceFailed={sourceFailed}
        label={props.alt || displayName}
        copyMarkdown={props.copyMarkdown}
        originalUrl={props.originalUrl}
        revision={fileRevision}
        style={combinedStyle}
        className={props.className}
        actionsSource={actionsSource}
        onRetry={refreshUrl}
        onExpand={
          props.onImageExpand && galleryItem
            ? () => props.onImageExpand?.({ images: [galleryItem], index: 0 })
            : undefined
        }
      />
    );
  }

  return (
    <ChatMarkdownImageSlot
      key={identity}
      src={safeSrc}
      sourceFailed={sourceFailed}
      fileFailure={assetState._tag === "Failure" ? assetState.fileFailure : undefined}
      alt={props.alt}
      displayName={displayName}
      copyMarkdown={props.copyMarkdown}
      standalone={props.standalone !== false && !props.inTableCell}
      inTableCell={props.inTableCell}
      framed={props.framed !== false}
      style={combinedStyle}
      className={props.className}
      imageProps={props.imageProps}
      galleryItem={galleryItem}
      actionsSource={actionsSource}
      originalUrl={props.originalUrl}
      onImageExpand={props.onImageExpand}
      onRetry={refreshUrl}
    />
  );
});

export function markdownImageCopy(alt: string, src: string, title: string | undefined): string {
  const escapedAlt = alt.replaceAll("\\", "\\\\").replaceAll("[", "\\[").replaceAll("]", "\\]");
  const titleSuffix =
    title === undefined ? "" : ` "${title.replaceAll("\\", "\\\\").replaceAll('"', '\\"')}"`;
  return `![${escapedAlt}](${markdownDestination(src)}${titleSuffix})`;
}

// Raw HTML sources keep spaces and parentheses that a bare Markdown destination cannot hold.
function markdownDestination(src: string): string {
  if (!/[\s<>()]/.test(src)) return src;
  const escaped = src
    .replaceAll("\\", "\\\\")
    .replaceAll("<", "\\<")
    .replaceAll(">", "\\>")
    .replaceAll("\n", "%0A")
    .replaceAll("\r", "%0D");
  return `<${escaped}>`;
}

function parseImageDimension(value: string | number | undefined): number {
  return Number(typeof value === "string" ? value.trim().replace(/px$/i, "") : value);
}

export function authoredImageSizeStyle(
  width: string | number | undefined,
  height: string | number | undefined,
  maxHeightRem = 30,
): CSSProperties | undefined {
  const parsedWidth = parseImageDimension(width);
  const parsedHeight = parseImageDimension(height);
  const hasWidth = Number.isFinite(parsedWidth) && parsedWidth > 0;
  const hasHeight = Number.isFinite(parsedHeight) && parsedHeight > 0;
  if (hasWidth && hasHeight) {
    return {
      width: parsedWidth,
      height: "auto",
      aspectRatio: `${parsedWidth} / ${parsedHeight}`,
      maxWidth: `min(100%, 30rem, ${(maxHeightRem * parsedWidth) / parsedHeight}rem)`,
    };
  }
  if (hasWidth) return { maxWidth: `min(100%, 30rem, ${parsedWidth}px)` };
  if (hasHeight) return { maxHeight: `min(30rem, ${parsedHeight}px)` };
  return undefined;
}

export const MarkdownLinkContext = createContext(false);
export const MarkdownTableCellContext = createContext(false);
/** The thread's workspace mutation id, so a host image the agent rewrites gets a fresh URL. */
export const WorkspaceMutationIdContext = createContext<string | null | undefined>(undefined);
export const MarkdownEnvironmentContext = createContext<EnvironmentId | null>(null);

export type OpenUrlInPreview = (url: string) => Promise<AtomCommandResult<unknown, unknown>>;

export function ChatMarkdownImageFallback(props: {
  readonly alt: string;
  readonly copyMarkdown?: string | undefined;
  readonly kind?: "image" | "video" | "audio";
  readonly detail?: string | undefined;
  readonly standalone?: boolean | undefined;
  readonly inTableCell?: boolean | undefined;
  readonly style?: CSSProperties | undefined;
  readonly actionsSource?: MediaActionSource | undefined;
  readonly originalUrl?: string | undefined;
  readonly onRetry?: (() => void) | undefined;
  readonly retrying?: boolean | undefined;
  readonly [key: string]: unknown;
}) {
  const t = useWebT();
  const key =
    props.kind === "video"
      ? props.alt
        ? "chat.mediaVideoUnavailableAlt"
        : "chat.videoUnavailable"
      : props.kind === "audio"
        ? props.alt
          ? "chat.mediaAudioUnavailableAlt"
          : "chat.mediaAudioUnavailable"
        : props.alt
          ? "chat.mediaImageUnavailableAlt"
          : "chat.mediaImageUnavailable";

  const content =
    props.standalone && !props.inTableCell ? (
      <span
        role="alert"
        data-markdown-media-state="fallback"
        data-markdown-copy={props.copyMarkdown}
        className={cn(
          "inline-flex! min-h-24 w-full flex-col items-center justify-center gap-2 rounded-lg border border-border/50 bg-muted/40 px-4 py-4 text-center text-xs text-muted-foreground",
          MEDIA_MAX_WIDTH,
        )}
        style={props.style}
      >
        <span className="inline-flex items-center gap-1.5">
          <TriangleAlertIcon aria-hidden="true" className="size-3.5 shrink-0 text-muted-foreground" />
          <span>
            {t(key, { name: props.alt })}
            {props.detail ? ` (${props.detail})` : null}
          </span>
        </span>
        <span className="flex flex-wrap items-center justify-center gap-2">
          {props.onRetry ? (
            <button
              type="button"
              disabled={props.retrying}
              onClick={props.onRetry}
              className="inline-flex cursor-pointer items-center gap-1 rounded-md border border-border/70 bg-background px-2.5 py-1 text-xs font-medium text-foreground transition-colors hover:bg-muted focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-50"
            >
              <RotateCwIcon aria-hidden="true" className="size-3" />
              <span>{t(props.retrying ? "search.retrying" : "status.action.retry")}</span>
            </button>
          ) : null}
          {props.originalUrl ? <OpenMediaLink originalUrl={props.originalUrl} /> : null}
        </span>
      </span>
    ) : (
      <span
        role="alert"
        data-markdown-media-state="fallback"
        data-markdown-copy={props.copyMarkdown}
        className={cn(
          "inline-flex! items-center gap-1.5 rounded-md border border-border/50 bg-muted/40 px-2 py-1 text-xs text-muted-foreground",
          props.inTableCell && "max-w-[min(100%,18rem)] flex-wrap",
        )}
      >
        <TriangleAlertIcon aria-hidden="true" className="size-3 shrink-0" />
        <span className="min-w-0 break-words">
          {t(key, { name: props.alt })}
          {props.detail ? ` (${props.detail})` : null}
        </span>
        {props.onRetry ? (
          <button
            type="button"
            disabled={props.retrying}
            onClick={props.onRetry}
            className="inline-flex cursor-pointer items-center gap-1 rounded-sm border border-border/70 bg-background px-2 py-0.5 text-xs font-medium text-foreground transition-colors hover:bg-muted focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-50"
          >
            <RotateCwIcon aria-hidden="true" className="size-2.5" />
            <span>{t(props.retrying ? "search.retrying" : "status.action.retry")}</span>
          </button>
        ) : null}
      </span>
    );

  return props.actionsSource ? <MediaActions source={props.actionsSource}>{content}</MediaActions> : content;
}

export function ChatMarkdownDirectMedia(props: {
  readonly environmentId: EnvironmentId | null;
  readonly uri: string;
  readonly kind: "image" | "video";
  readonly alt: string;
  readonly copyMarkdown: string | undefined;
  readonly standalone: boolean;
  readonly inTableCell?: boolean | undefined;
  readonly className?: string | undefined;
  readonly style?: CSSProperties | undefined;
  readonly imageProps?: Omit<ComponentProps<"img">, "src" | "alt" | "className" | "style"> | undefined;
  readonly onImageExpand?: ((preview: ExpandedImagePreview) => void) | undefined;
  readonly openInPreview?: OpenUrlInPreview | undefined;
}) {
  const t = useWebT();
  const safeUri = sanitizeMediaUrl(props.uri, props.kind);
  const displayName = props.alt || (safeUri ? safeUri.split("/").at(-1) : null) || t("botSidebar.libraryImage");

  const urlReference = safeUri ? mediaUrlReference(safeUri) : undefined;
  const actionsSource: MediaActionSource = {
    kind: props.kind,
    name: displayName,
    src: safeUri,
    ...(urlReference ? { reference: urlReference } : {}),
  };

  if (props.kind === "video") {
    const videoItem: ExpandedImageItem | null = safeUri
      ? {
          src: safeUri,
          name: displayName,
          type: "video",
          originalUrl: safeUri,
          actionsSource,
        }
      : null;
    return (
      <ChatMarkdownVideoSlot
        key={props.uri}
        src={safeUri}
        sourceFailed={safeUri === null}
        label={props.alt || displayName}
        copyMarkdown={props.copyMarkdown}
        originalUrl={safeUri ?? undefined}
        style={props.style}
        className={props.className}
        actionsSource={actionsSource}
        onExpand={
          props.onImageExpand && videoItem
            ? () => props.onImageExpand?.({ images: [videoItem], index: 0 })
            : undefined
        }
      />
    );
  }

  // Keep directItem shape minimal (src, name, originalUrl) so existing consumers/tests receive the
  // exact contract; ExpandedImageDialog synthesizes default MediaActions from src/name/originalUrl.
  const directItem: ExpandedImageItem | null = safeUri
    ? {
        src: safeUri,
        name: displayName,
        originalUrl: safeUri,
      }
    : null;

  return (
    <ChatMarkdownImageSlot
      key={props.uri}
      src={safeUri}
      sourceFailed={safeUri === null}
      alt={props.alt}
      displayName={displayName}
      copyMarkdown={props.copyMarkdown}
      standalone={props.standalone && !props.inTableCell}
      inTableCell={props.inTableCell}
      framed
      style={props.style}
      className={props.className}
      imageProps={props.imageProps}
      galleryItem={directItem}
      actionsSource={actionsSource}
      originalUrl={safeUri ?? undefined}
      onImageExpand={props.onImageExpand}
      onRetry={safeUri ? async () => undefined : undefined}
    />
  );
}

export function withLinkedImagePage(
  link: ReactNode,
  _input: {
    readonly node: HastElement | undefined;
    readonly environmentId: EnvironmentId | null;
    readonly openInPreview: OpenUrlInPreview | undefined;
  },
): ReactNode {
  return link;
}
