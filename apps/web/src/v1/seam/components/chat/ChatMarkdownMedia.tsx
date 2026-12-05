import { useWebT } from "../../../../i18n/index.ts";
// Seam (lane F / Wave 2C): replaces v1 apps/web/src/components/chat/ChatMarkdownMedia.tsx @916b5cc.
// Resolves workspace/tool-output images and videos via GOAT 2's host asset URLs (useAssetUrlState / useAssetUrlRefresh),
// enforces strict media URL sanitization (blocking javascript:/file:/vbscript:/data:text/html), and opens the
// ExpandedImageDialog lightbox on click via onImageExpand.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { createContext, memo, useCallback, useRef, useState, type ComponentProps, type CSSProperties, type ReactNode } from "react";
import type { Element as HastElement } from "hast";
import type { AtomCommandResult } from "@goat/client-runtime/state/runtime";
import { mediaFileReference, mediaUrlReference } from "../../../packages/client-runtime/src/mediaReference.ts";
import type { AssetResource, EnvironmentId } from "@goat/contracts";
import { useAssetUrlRefresh, useAssetUrlState } from "../../assets/assetUrls.ts";
import { sanitizeMediaUrl } from "../../goat2/timeline/assetUrl.ts";
import type { MediaActionSource } from "../media/MediaActions.ts";
import type { ExpandedImageItem, ExpandedImagePreview } from "./ExpandedImagePreview.tsx";
import { markdownImageGallery, markdownImageItems } from "./markdownImageGallery.ts";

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
        ? `${input.workspaceRoot.replace(/[\\/]+$/, "")}/${resource.path}`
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
  return alt || "Image";
}

const MEDIA_CLASS = "inline-block! rounded-lg border border-border/40 h-auto w-auto object-contain max-h-[30rem] max-w-[min(100%,30rem)]";

export const ChatMarkdownAssetImage = memo(function ChatMarkdownAssetImage(props: {
  readonly environmentId: EnvironmentId;
  readonly resource: ChatMarkdownAssetResource;
  readonly kind?: "image" | "video";
  readonly alt: string;
  readonly copyMarkdown?: string;
  readonly srcFragment?: string;
  readonly standalone?: boolean | undefined;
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
  const t = useWebT();
  const kind = props.kind ?? "image";
  const assetState = useAssetUrlState(
    props.environmentId,
    props.resource,
    props.workspaceMutationId,
    props.workspaceRoot ?? null,
  );
  const refreshUrl = useAssetUrlRefresh(
    props.environmentId,
    props.resource,
    props.workspaceRoot ?? null,
    props.workspaceMutationId,
  );
  const [failedUrl, setFailedUrl] = useState<string | null>(null);
  const [retrying, setRetrying] = useState(false);
  const imgRef = useRef<HTMLImageElement | null>(null);

  const rawResolved =
    assetState._tag === "Success"
      ? assetState.url + (props.srcFragment ?? "")
      : props.fallbackSrc ?? null;
  const safeSrc = sanitizeMediaUrl(rawResolved, kind);
  const displayName = resourceDisplayName(props.resource, props.alt);

  const handleRetry = useCallback(() => {
    if (retrying) return;
    setRetrying(true);
    void refreshUrl()
      .then((nextUrl) => {
        if (nextUrl) setFailedUrl(null);
      })
      .finally(() => setRetrying(false));
  }, [refreshUrl, retrying]);

  const buildGalleryItem = (): ExpandedImageItem | null => {
    if (!safeSrc) return null;
    const actionsSource = assetMediaActionsSource({
      environmentId: props.environmentId,
      resource: props.resource,
      kind,
      name: displayName,
      src: safeSrc,
      workspaceRoot: props.workspaceRoot,
      originalUrl: props.originalUrl,
    });
    return {
      src: safeSrc,
      name: displayName,
      ...(kind === "video" ? { type: "video" as const } : {}),
      ...(props.originalUrl ? { originalUrl: props.originalUrl } : {}),
      ...(props.srcFragment ? { srcFragment: props.srcFragment } : {}),
      actionsSource,
    };
  };

  const attachImage = (node: HTMLImageElement | null) => {
    imgRef.current = node;
    if (!node) return;
    const item = buildGalleryItem();
    if (item && kind === "image") markdownImageItems.set(node, item);
  };

  const handleExpand = useCallback(() => {
    if (!props.onImageExpand) return;
    const item = buildGalleryItem();
    if (!item) return;
    if (kind === "image" && imgRef.current) {
      props.onImageExpand(markdownImageGallery(imgRef.current, item));
      return;
    }
    props.onImageExpand({ images: [item], index: 0 });
  }, [props.onImageExpand, safeSrc, props.environmentId, props.resource, kind, displayName, props.workspaceRoot, props.originalUrl, props.srcFragment]);

  if (assetState._tag === "Loading" && !safeSrc) {
    return (
      <span
        data-markdown-media-state="loading"
        data-markdown-copy={props.copyMarkdown}
        className="inline-block! inline-flex items-center gap-2 rounded-md border border-border/40 bg-muted/40 px-2 py-1 text-xs text-muted-foreground"
      >
        {t(kind === "video" ? "chat.loadingVideo" : "chat.loadingImage")}
      </span>
    );
  }

  if (!safeSrc || failedUrl === safeSrc || retrying) {
    return (
      <ChatMarkdownImageFallback
        alt={props.alt || displayName}
        copyMarkdown={props.copyMarkdown}
        kind={kind}
        onRetry={handleRetry}
        retrying={retrying}
      />
    );
  }

  const combinedStyle = props.maxHeightRem
    ? { maxHeight: `${props.maxHeightRem}rem`, ...props.style }
    : props.style;
  const combinedClass = [
    props.framed === false ? "" : MEDIA_CLASS,
    props.onImageExpand && kind === "image" ? "cursor-zoom-in" : "",
    props.className,
  ]
    .filter(Boolean)
    .join(" ");

  if (kind === "video") {
    return (
      <video
        src={safeSrc}
        controls
        preload="metadata"
        data-markdown-copy={props.copyMarkdown}
        className={combinedClass}
        style={combinedStyle}
        onError={() => setFailedUrl(safeSrc)}
      />
    );
  }

  const img = (
    <img
      {...props.imageProps}
      ref={attachImage}
      src={safeSrc}
      alt={props.alt}
      decoding="async"
      loading="lazy"
      data-markdown-copy={props.copyMarkdown}
      className={combinedClass}
      style={combinedStyle}
      onError={() => setFailedUrl(safeSrc)}
    />
  );

  if (!props.onImageExpand) return img;
  return (
    <button
      type="button"
      onClick={handleExpand}
      aria-label={t("chat.expandMedia", { name: props.alt || displayName })}
      data-markdown-image-expand=""
      className="inline-block! border-0 bg-transparent p-0 text-left align-middle focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring rounded-lg"
    >
      {img}
    </button>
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
/** The thread's workspace mutation id, so a host image the agent rewrites gets a fresh URL. */
export const WorkspaceMutationIdContext = createContext<string | null | undefined>(undefined);
export const MarkdownEnvironmentContext = createContext<EnvironmentId | null>(null);

export type OpenUrlInPreview = (url: string) => Promise<AtomCommandResult<unknown, unknown>>;

export function ChatMarkdownImageFallback(props: {
  readonly alt: string;
  readonly copyMarkdown?: string | undefined;
  readonly kind?: "image" | "video" | "audio";
  readonly detail?: string | undefined;
  readonly onRetry?: (() => void) | undefined;
  readonly retrying?: boolean | undefined;
  readonly [key: string]: unknown;
}) {
  const t = useWebT();
  const key = props.kind === "video" ? (props.alt ? "chat.mediaVideoUnavailableAlt" : "chat.videoUnavailable") : props.kind === "audio" ? (props.alt ? "chat.mediaAudioUnavailableAlt" : "chat.mediaAudioUnavailable") : (props.alt ? "chat.mediaImageUnavailableAlt" : "chat.mediaImageUnavailable");
  return (
    <span
      data-markdown-media-state="fallback"
      data-markdown-copy={props.copyMarkdown}
      className="inline-block! inline-flex items-center gap-2 rounded-md border border-border/40 bg-muted/40 px-2 py-1 text-xs text-muted-foreground"
    >
      {t(key, { name: props.alt })}
      {props.detail ? ` (${props.detail})` : null}
      {props.onRetry ? (
        <button
          type="button"
          disabled={props.retrying}
          onClick={props.onRetry}
          className="underline hover:text-foreground disabled:opacity-50"
        >
          {t(props.retrying ? "search.retrying" : "status.action.retry")}
        </button>
      ) : null}
    </span>
  );
}

export function ChatMarkdownDirectMedia(props: {
  readonly environmentId: EnvironmentId | null;
  readonly uri: string;
  readonly kind: "image" | "video";
  readonly alt: string;
  readonly copyMarkdown: string | undefined;
  readonly standalone: boolean;
  readonly className?: string | undefined;
  readonly style?: CSSProperties | undefined;
  readonly imageProps?: Omit<ComponentProps<"img">, "src" | "alt" | "className" | "style"> | undefined;
  readonly onImageExpand?: ((preview: ExpandedImagePreview) => void) | undefined;
  readonly openInPreview?: OpenUrlInPreview | undefined;
}) {
  const t = useWebT();
  const safeUri = sanitizeMediaUrl(props.uri, props.kind);
  const [failedUri, setFailedUri] = useState<string | null>(null);
  const imgRef = useRef<HTMLImageElement | null>(null);

  if (!safeUri || failedUri === safeUri) {
    return <ChatMarkdownImageFallback alt={props.alt} copyMarkdown={props.copyMarkdown} kind={props.kind} />;
  }

  if (props.kind === "video") {
    return (
      <video
        src={safeUri}
        controls
        preload="metadata"
        data-markdown-copy={props.copyMarkdown}
        className={[MEDIA_CLASS, props.className].filter(Boolean).join(" ")}
        style={props.style}
        onError={() => setFailedUri(safeUri)}
      />
    );
  }

  const directItem: ExpandedImageItem = {
    src: safeUri,
    name: props.alt || safeUri.split("/").at(-1) || t("botSidebar.libraryImage"),
    originalUrl: safeUri,
  };

  const attachDirectImage = (node: HTMLImageElement | null) => {
    imgRef.current = node;
    if (node) markdownImageItems.set(node, directItem);
  };

  const img = (
    <img
      {...props.imageProps}
      ref={attachDirectImage}
      src={safeUri}
      alt={props.alt}
      decoding="async"
      loading="lazy"
      data-markdown-copy={props.copyMarkdown}
      className={[MEDIA_CLASS, props.onImageExpand ? "cursor-zoom-in" : "", props.className]
        .filter(Boolean)
        .join(" ")}
      style={props.style}
      onError={() => setFailedUri(safeUri)}
    />
  );

  if (!props.onImageExpand) return img;
  return (
    <button
      type="button"
      onClick={() =>
        props.onImageExpand?.(
          imgRef.current
            ? markdownImageGallery(imgRef.current, directItem)
            : { images: [directItem], index: 0 },
        )
      }
      aria-label={props.alt ? t("chat.expandMedia", { name: props.alt }) : t("chat.expandImage")}
      data-markdown-image-expand=""
      className="inline-block! border-0 bg-transparent p-0 text-left align-middle focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring rounded-lg"
    >
      {img}
    </button>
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
