// Seam (goat2_chat_media_parity S2): renders inline promoted tool-output images
// (`image_gen` / `view_image`) inside lifted ViewedImagesTimelineRow so the lifted file keeps
// only a minimal seam hook verified by timelineWorkEntryRowAdaptation.test.ts.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { use } from "react";

import type { InlineToolOutputImageRef } from "../../../components/chat/MessagesTimeline.logic.ts";
import { TimelineRowCtx } from "../../../components/chat/timelineRowContext.ts";
import { ChatMarkdownAssetImage } from "./ChatMarkdownMedia.tsx";

export function ViewedToolImages({
  toolImages,
}: {
  readonly toolImages?: ReadonlyArray<InlineToolOutputImageRef> | undefined;
}) {
  const { threadRef, workspaceRoot, onImageExpand } = use(TimelineRowCtx);
  if (!threadRef || !toolImages || toolImages.length === 0) return null;
  return (
    <>
      {toolImages.map((img) => (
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
      ))}
    </>
  );
}
