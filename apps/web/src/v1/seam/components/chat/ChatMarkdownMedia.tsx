// Seam (lane F): replaces v1 apps/web/src/components/chat/ChatMarkdownMedia.tsx @916b5cc. v1 loads markdown media through the asset server, media player and right panel. GOAT 2 serves no assets yet, so the
// image draws only a caller-supplied fallbackSrc. assetMediaActionsSource is v1's function minus the right-panel
// "open file" action (GOAT 2 has no right panel). Planned: GOAT 2 asset route.
// Message markdown (lane F wp7): markdownImageCopy, authoredImageSizeStyle and the link / environment / workspace
// contexts are v1's (ChatMarkdownMedia.tsx:53-121, verbatim). ChatMarkdownDirectMedia draws a web image or video
// straight from its URL with v1's media classes (no environment routing, asset server or media actions in GOAT 2);
// ChatMarkdownImageFallback is v1's unavailable chip without retry or actions; withLinkedImagePage returns the link,
// which is what v1 does without an in-app preview.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { createContext, memo, type ComponentProps, type CSSProperties, type ReactNode } from "react";
import type { Element as HastElement } from "hast";
import type { AtomCommandResult } from "@goat/client-runtime/state/runtime";
import { mediaFileReference, mediaUrlReference } from "../../../packages/client-runtime/src/mediaReference.ts";
import type { AssetResource, EnvironmentId } from "@goat/contracts";
import type { MediaActionSource } from "../media/MediaActions.ts";
import type { ExpandedImagePreview } from "./ExpandedImagePreview.tsx";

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
  if (!props.fallbackSrc) return null;
  return (
    <img
      {...props.imageProps}
      src={props.fallbackSrc}
      alt={props.alt}
      className={props.className}
      style={props.maxHeightRem ? { maxHeight: `${props.maxHeightRem}rem`, ...props.style } : props.style}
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
/** The thread's workspace mutation id, so a host image the agent rewrites gets a fresh URL. */
export const WorkspaceMutationIdContext = createContext<string | null | undefined>(undefined);
export const MarkdownEnvironmentContext = createContext<EnvironmentId | null>(null);

export type OpenUrlInPreview = (url: string) => Promise<AtomCommandResult<unknown, unknown>>;

const MEDIA_CLASS = "inline-block! rounded-lg border border-border/40 h-auto w-auto object-contain max-h-[30rem] max-w-[min(100%,30rem)]";

export function ChatMarkdownImageFallback(props: {
  readonly alt: string;
  readonly copyMarkdown?: string | undefined;
  readonly kind?: "image" | "video" | "audio";
  readonly detail?: string | undefined;
  readonly [key: string]: unknown;
}) {
  const what = props.kind === "video" ? "Video" : props.kind === "audio" ? "Audio" : "Image";
  return (
    <span
      data-markdown-copy={props.copyMarkdown}
      className="inline-block! inline-flex items-center gap-2 rounded-md border border-border/40 bg-muted/40 px-2 py-1 text-xs text-muted-foreground"
    >
      {props.alt ? `${what} unavailable: ${props.alt}` : `${what} unavailable`}
      {props.detail ? ` (${props.detail})` : null}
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
  if (props.kind === "video") {
    return <video src={props.uri} controls preload="metadata" data-markdown-copy={props.copyMarkdown} className={[MEDIA_CLASS, props.className].filter(Boolean).join(" ")} style={props.style} />;
  }
  return (
    <img
      {...props.imageProps}
      src={props.uri}
      alt={props.alt}
      loading="lazy"
      data-markdown-copy={props.copyMarkdown}
      className={[MEDIA_CLASS, props.className].filter(Boolean).join(" ")}
      style={props.style}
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
