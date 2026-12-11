import {
  resolveViewedImageAsset,
  viewedImageMarkdownSource,
} from "@goat2/client-runtime/work-log/presentation";
import type { EnvironmentId, ThreadId } from "@goat2/contracts";
import type { ReactNode } from "react";

import { FilePreviewGallery } from "../../components/FilePreviewGallery";
import type { FilePreviewItem } from "../../components/FilePreviewModal";
import { composerImageGallery } from "../../lib/composerImageGallery";
import { mobileMediaConnection } from "../../lib/environmentMediaUri";
import { resolveMarkdownMediaPreview } from "../../lib/markdownMedia";
import { usePreparedConnection } from "../../state/session";
import { messageImageGallery } from "./messageImageGallery";
import type { ThreadFeedRow } from "./pending-thread-feed";

/** Pages through a message's images; it follows the connection itself, so feed rows need not. */
export function MessageImageGalleryScope(props: {
  entry: ThreadFeedRow;
  environmentId: EnvironmentId;
  threadId: ThreadId;
  workspaceRoot: string | null | undefined;
  children: ReactNode;
}) {
  const { entry, environmentId, threadId, workspaceRoot } = props;
  const environmentConnection = mobileMediaConnection(usePreparedConnection(environmentId));
  const images: ReadonlyArray<FilePreviewItem> =
    entry.type === "message"
      ? [
          ...messageImageGallery(entry.message, {
            environmentId,
            threadId,
            workspaceRoot,
            environmentConnection,
          }),
          ...composerImageGallery(entry.pendingMessage?.attachments ?? [], environmentId),
        ]
      : entry.type === "viewed-images"
        ? [
            ...entry.images.flatMap((img): ReadonlyArray<FilePreviewItem> => {
              if (img.pending) return [];
              const viewed = resolveViewedImageAsset(img.path, { threadId, workspaceRoot });
              if (viewed === null) return [];
              const media = resolveMarkdownMediaPreview(viewedImageMarkdownSource(img.path), {
                environmentId,
                threadId,
                workspaceRoot,
                imageEmbed: true,
              });
              const mediaActionsSource = media?.source.actionsSource;
              const actionsSource =
                mediaActionsSource && "resource" in mediaActionsSource
                  ? { ...mediaActionsSource, resource: viewed.resource }
                  : undefined;
              return [
                {
                  kind: "image",
                  environmentId,
                  resource: viewed.resource,
                  name: viewed.alt,
                  ...(actionsSource ? { actionsSource } : {}),
                },
              ];
            }),
            ...(entry.toolImages ?? []).map((img): FilePreviewItem => {
              const resource = {
                _tag: "tool-output-image" as const,
                threadId: img.threadId,
                itemId: img.itemId,
                index: img.index,
              };
              return {
                kind: "image",
                environmentId,
                resource,
                name: img.label,
                actionsSource: {
                  name: img.label,
                  mimeType: "image/png",
                  environmentId,
                  threadId: img.threadId,
                  resource,
                },
              };
            }),
          ]
        : [];
  return <FilePreviewGallery value={images}>{props.children}</FilePreviewGallery>;
}
