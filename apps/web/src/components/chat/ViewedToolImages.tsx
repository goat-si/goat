// Seam (goat2_chat_media_parity S2 + media-gen): renders inline promoted tool-output images
// (`image_gen` / `view_image`) and rich `MediaGenCard` rows (`media.*`, Grok, Cursor, Antigravity)
// inside lifted ViewedImagesTimelineRow so the lifted file keeps only a minimal seam hook
// verified by timelineWorkEntryRowAdaptation.test.ts.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { use } from "react";
import type { AssetResource, EnvironmentId } from "@goat2/contracts";
import type { InlineToolOutputImageRef } from "./MessagesTimeline.logic.ts";
import { TimelineRowCtx } from "./timelineRowContext.ts";
import { MediaGenCard } from "../../timeline/deferredTimelineParts.tsx";
import { openMediaInThreadPanel } from "../../rightPanel/mediaPanel.ts";
import { usePanelThreadId } from "../../rightPanel/panelThreadContext.ts";
import { useAssetUrlState } from "../../assets/assetUrls.ts";
import { ChatMarkdownAssetImage } from "./ChatMarkdownMedia.tsx";

function resolveMediaGenAssetResource(img: InlineToolOutputImageRef): AssetResource | null {
  const mg = img.mediaGen;
  if (!mg || mg.status !== "completed") return null;
  if (mg.attachmentId) {
    return { _tag: "attachment", attachmentId: mg.attachmentId };
  }
  if (mg.kind === "video") {
    if (mg.savedPath) {
      return { _tag: "media-file", threadId: img.threadId, path: mg.savedPath };
    }
    return null;
  }
  return {
    _tag: "tool-output-image",
    threadId: img.threadId,
    itemId: img.itemId,
    index: img.index,
  };
}

function ViewedMediaGenRow({
  img,
  environmentId,
  workspaceRoot,
}: {
  readonly img: InlineToolOutputImageRef;
  readonly environmentId: EnvironmentId;
  readonly workspaceRoot: string | undefined;
}) {
  const { onImageExpand } = use(TimelineRowCtx);
  const panelThreadId = usePanelThreadId(img.threadId) ?? img.threadId;
  const mg = img.mediaGen;
  const resource = resolveMediaGenAssetResource(img);
  const resolved = useAssetUrlState(
    environmentId,
    mg?.kind === "video" && resource ? resource : null,
  );
  if (!mg) return null;

  if (mg.kind === "video") {
    const mediaSrc = resolved._tag === "Success" ? resolved.url : null;
    return <MediaGenCard threadId={img.threadId} data={mg} mediaSrc={mediaSrc} onInspect={(tab) => openMediaInThreadPanel(panelThreadId, img.threadId, tab)} />;
  }

  const mediaSlot =
    mg.status === "completed" && resource ? (
      <ChatMarkdownAssetImage
        environmentId={environmentId}
        resource={resource}
        alt={mg.prompt ?? img.label}
        workspaceRoot={workspaceRoot}
        maxHeightRem={20}
        onImageExpand={onImageExpand}
      />
    ) : undefined;

  return <MediaGenCard threadId={img.threadId} data={mg} mediaSlot={mediaSlot} onInspect={(tab) => openMediaInThreadPanel(panelThreadId, img.threadId, tab)} />;
}

export function ViewedToolImages({
  toolImages,
}: {
  readonly toolImages?: ReadonlyArray<InlineToolOutputImageRef> | undefined;
}) {
  const { threadRef, workspaceRoot, onImageExpand } = use(TimelineRowCtx);
  if (!threadRef || !toolImages || toolImages.length === 0) return null;
  return (
    <>
      {toolImages.map((img) =>
        img.mediaGen ? (
          <ViewedMediaGenRow
            key={`${img.threadId}:${img.itemId}:${img.index}`}
            img={img}
            environmentId={threadRef.environmentId}
            workspaceRoot={workspaceRoot}
          />
        ) : (
          <ChatMarkdownAssetImage
            key={`${img.threadId}:${img.itemId}:${img.index}`}
            environmentId={threadRef.environmentId}
            resource={{
              _tag: "tool-output-image",
              threadId: img.threadId,
              itemId: img.itemId,
              index: img.index,
            }}
            alt={img.label}
            workspaceRoot={workspaceRoot}
            maxHeightRem={16}
            onImageExpand={onImageExpand}
          />
        ),
      )}
    </>
  );
}
