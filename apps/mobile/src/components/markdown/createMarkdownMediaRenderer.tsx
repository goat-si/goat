import { classifyMarkdownImageSource } from "@goat2/client";
import type { EnvironmentId, ThreadId } from "@goat2/contracts";
import type { ComponentType, ReactNode } from "react";

import type { FilePreviewSource } from "../FilePreviewModal";
import { AppText as Text } from "../ui/AppText";
import { resolveMarkdownLinkPresentation } from "../../lib/markdownLinks";
import { resolveMarkdownMediaPreview } from "../../lib/markdownMedia";
import type {
  MarkdownImageRenderer,
  MarkdownImageRequest,
} from "../../native/SelectableMarkdownText";
import type {
  ThreadMarkdownDirectImage,
  ThreadMarkdownImage,
  ThreadMarkdownImageUnavailable,
} from "./MarkdownImage";
import type { ThreadMarkdownVideo } from "./MarkdownVideo";

export interface MarkdownMediaComponents {
  readonly getImage: () => ComponentType<Parameters<typeof ThreadMarkdownImage>[0]>;
  readonly getDirectImage: () => ComponentType<Parameters<typeof ThreadMarkdownDirectImage>[0]>;
  readonly getUnavailable: () => ComponentType<Parameters<typeof ThreadMarkdownImageUnavailable>[0]>;
  readonly getVideo: () => ComponentType<Parameters<typeof ThreadMarkdownVideo>[0]>;
}

export interface MarkdownMediaRendererOptions {
  readonly environmentId: EnvironmentId | null;
  readonly threadId: ThreadId | null | undefined;
  readonly workspaceRoot: string | null | undefined;
  readonly linkTextStyle: {
    readonly color: string;
    readonly fontSize?: number;
    readonly lineHeight?: number;
  };
  readonly onOpenFileLink: (href: string) => void;
  readonly onPressPreview: (source: FilePreviewSource) => void;
  readonly onPlaybackStart?: (() => void) | undefined;
  readonly videoThumbnailVisible?: boolean | undefined;
  /** Optional inline audio player renderer (e.g. ThreadInlineFilePreview in coding threads). */
  readonly renderAudio?: ((source: FilePreviewSource, href: string) => ReactNode) | undefined;
  readonly components: MarkdownMediaComponents;
}

/**
 * Shared Markdown image/video/audio/document embed renderer used by the coding thread feed and
 * GOAT Bot chat so host-local, `~/`, workspace-relative and direct media all resolve consistently
 * and unavailable embeds show an explicit retryable state instead of an empty block.
 */
export function renderMarkdownMediaImage(
  image: MarkdownImageRequest,
  options: MarkdownMediaRendererOptions,
): ReturnType<MarkdownImageRenderer> {
  const {
    environmentId,
    threadId,
    workspaceRoot,
    linkTextStyle,
    onOpenFileLink,
    onPressPreview,
    onPlaybackStart,
    videoThumbnailVisible,
    renderAudio,
    components,
  } = options;

  if (environmentId === null) {
    const Unavailable = components.getUnavailable();
    return <Unavailable alt={image.alt} />;
  }
  const media = resolveMarkdownMediaPreview(image.href, {
    environmentId,
    threadId: threadId ?? undefined,
    workspaceRoot,
    imageEmbed: true,
  });
  if (media?.kind === "video") {
    const Video = components.getVideo();
    return (
      <Video
        key={image.href}
        source={{ ...media.source, name: image.alt ?? media.source.name }}
        environmentId={environmentId}
        thumbnailVisible={videoThumbnailVisible}
        onPlaybackStart={onPlaybackStart}
      />
    );
  }
  if (media?.kind === "audio" && renderAudio !== undefined) {
    return renderAudio(media.source, image.href);
  }
  const fileLink = resolveMarkdownLinkPresentation(image.href);
  if (
    (media &&
      (media.kind === "audio" ||
        media.kind === "pdf" ||
        media.kind === "document" ||
        media.kind === "file")) ||
    (fileLink.kind === "file" && fileLink.line !== undefined)
  ) {
    const name = media?.source.name ?? (fileLink.kind === "file" ? fileLink.label : "Open file");
    return (
      <Text
        accessibilityRole="link"
        accessibilityLabel={`Open ${name}`}
        onPress={() => onOpenFileLink(image.href)}
        style={linkTextStyle}
      >
        {name}
      </Text>
    );
  }
  const imageSource = classifyMarkdownImageSource(image.href, workspaceRoot ?? null);
  if (imageSource._tag === "Direct") {
    const DirectImage = components.getDirectImage();
    return (
      <DirectImage
        environmentId={environmentId}
        uri={imageSource.uri}
        alt={image.alt}
        actionsSource={media?.source.actionsSource}
        onPressPreview={onPressPreview}
      />
    );
  }
  if (
    media?.kind !== "image" ||
    !("resource" in media.source) ||
    (media.source.resource._tag !== "media-file" &&
      media.source.resource._tag !== "draft-workspace-file" &&
      media.source.resource._tag !== "attachment")
  ) {
    const Unavailable = components.getUnavailable();
    return <Unavailable alt={image.alt} />;
  }
  const Image = components.getImage();
  return (
    <Image
      environmentId={media.source.environmentId}
      resource={media.source.resource}
      alt={image.alt}
      srcFragment={media.source.srcFragment}
      actionsSource={media.source.actionsSource}
      onPressPreview={onPressPreview}
    />
  );
}

export function createMarkdownMediaRendererWith(
  options: MarkdownMediaRendererOptions,
): MarkdownImageRenderer {
  return (image) => renderMarkdownMediaImage(image, options);
}
