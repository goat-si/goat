// A chat's file attachment in the right panel (rightPanelStore openAttachment). The host serves an attachment under the
// thread that holds it, and it needs no workspace folder, so it is drawn here instead of in the Files surface.
import { lazy, Suspense } from "react";
import { FileSurfaceLoading } from "../components/files/fileSurfaceChrome";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { AppAtomRegistryProvider } from "../rpc/atomRegistry";
import { TimelineThreadContext } from "../timeline/threadContext.ts";
import type { ChatFileAttachment } from "../types";
import { rightPanelThreadRef } from "./rightPanelControls.ts";

const AttachmentFilePreview = lazy(() =>
  import("../components/files/AttachmentFilePreview").then((module) => ({ default: module.AttachmentFilePreview })),
);

export function AttachmentPanelSurface({ attachment, threadId }: { readonly attachment: ChatFileAttachment; readonly threadId: string }) {
  return (
    <AppAtomRegistryProvider>
      <TimelineThreadContext.Provider value={threadId}>
        <div data-attachment-surface={attachment.id} data-goat-view-enter="" className="flex min-h-0 min-w-0 flex-1 flex-col">
          <Suspense fallback={<FileSurfaceLoading />}>
            <AttachmentFilePreview
              name={attachment.name}
              mimeType={attachment.mimeType}
              sizeBytes={attachment.sizeBytes}
              asset={{ environmentId: GOAT2_ENVIRONMENT_ID, attachmentId: attachment.id }}
              htmlRender={attachment.htmlRender === true}
              threadRef={rightPanelThreadRef(threadId)}
            />
          </Suspense>
        </div>
      </TimelineThreadContext.Provider>
    </AppAtomRegistryProvider>
  );
}
