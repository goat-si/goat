// Seam (lane F / Wave 6-W5 / goat2_chat_media_parity S2): replaces v1
// apps/web/src/components/chat/UserVideoAttachment.tsx @98ff572b9c2.
// Renders inline user/assistant video attachments using lifted MediaVideoPlayer (lazy
// IntersectionObserver preload, first-frame poster seek, auto-pause when hidden, format-vs-network
// failure probe, retry, MediaActions right-click) with strict URL scheme sanitization and lightbox
// expansion via TimelineRowCtx.onImageExpand.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { useContext, useState } from "react";
import type { AssetResource } from "@goat2/contracts";
import { videoMimeType } from "../../goat2/composer/videoMime";
import { RotateCwIcon, TriangleAlertIcon } from "~/components/solar";
import { useWebT } from "../../../../i18n/index.ts";
import { MediaActions } from "../../../components/media/MediaActions.tsx";
import { MediaVideoPlayer } from "../../../components/media/MediaVideoPlayer.tsx";
import { Button } from "../../../components/ui/button.tsx";
import {
  TimelineRowCtx,
  type TimelineRowSharedState,
} from "../../../components/chat/timelineRowContext";
import type { ChatFileAttachment } from "../../../types";
import { useAssetUrlRefresh, useAssetUrlState } from "../../assets/assetUrls.ts";
import { sanitizeMediaUrl } from "../../goat2/timeline/assetUrl.ts";
import { buildAttachmentVideoPreview } from "./ExpandedImagePreview.tsx";

// Outside the component: React Compiler does not compile try/finally.
async function retryVideoSource(
  retrying: boolean,
  resource: AssetResource | null,
  setRetrying: (retrying: boolean) => void,
  refreshAssetUrl: () => Promise<unknown>,
) {
  if (retrying || resource === null) return;
  setRetrying(true);
  try {
    await refreshAssetUrl();
  } finally {
    setRetrying(false);
  }
}

export function UserVideoAttachment({ file }: { readonly file: ChatFileAttachment }) {
  const t = useWebT();
  const ctx = useContext(TimelineRowCtx) as TimelineRowSharedState | null;
  const environmentId = ctx?.activeThreadEnvironmentId ?? null;

  const resource: AssetResource | null =
    file.downloadable === false || environmentId === null
      ? null
      : {
          _tag: "attachment",
          attachmentId: file.id,
          fileName: file.name,
          mimeType: videoMimeType(file) ?? file.mimeType,
        };

  const assetUrl = useAssetUrlState(environmentId, resource);
  const refreshAssetUrl = useAssetUrlRefresh(environmentId, resource);
  const [retrying, setRetrying] = useState(false);

  const rawSrc = assetUrl._tag === "Success" ? assetUrl.url : (file.previewUrl ?? null);
  const safeSrc = sanitizeMediaUrl(rawSrc, "video");
  const isLoading = resource !== null && assetUrl._tag === "Loading" && safeSrc === null;
  const sourceFailed = !isLoading && safeSrc === null;
  const videoState = isLoading ? "loading" : sourceFailed ? "unavailable" : "ready";

  const handleRetrySource = () => retryVideoSource(retrying, resource, setRetrying, refreshAssetUrl);

  const handleExpand = () => {
    if (!ctx?.onImageExpand || environmentId === null) return;
    const preview = buildAttachmentVideoPreview(environmentId, file);
    if (preview) ctx.onImageExpand(preview);
  };

  const actionsSource =
    resource !== null && environmentId !== null
      ? {
          kind: "video" as const,
          name: file.name,
          src: safeSrc,
          asset: { environmentId, resource },
        }
      : {
          kind: "video" as const,
          name: file.name,
          src: safeSrc,
        };

  return (
    <div
      data-user-video-attachment={file.id}
      data-video-state={videoState}
      className="relative flex aspect-video w-full overflow-hidden rounded-lg border border-border/80 bg-black"
    >
      {sourceFailed ? (
        <MediaActions source={actionsSource}>
          <span
            role="alert"
            className="flex size-full flex-col items-center justify-center gap-2 bg-black px-3 py-3 text-center text-2xs text-white/80"
          >
            <span className="inline-flex items-center gap-1.5">
              <TriangleAlertIcon aria-hidden className="size-3.5 shrink-0" />
              {t("chat.videoUnavailable")}
              {file.name ? ` · ${file.name}` : ""}
            </span>
            {resource !== null ? (
              <Button
                size="sm"
                variant="secondary"
                disabled={retrying}
                onClick={() => void handleRetrySource()}
              >
                <RotateCwIcon aria-hidden />
                {retrying ? t("search.retrying") : t("status.action.retry")}
              </Button>
            ) : null}
          </span>
        </MediaActions>
      ) : (
        <MediaVideoPlayer
          src={safeSrc}
          sourceFailed={false}
          label={file.name}
          revision={assetUrl._tag === "Success" ? (assetUrl.fileRevision ?? null) : null}
          preload="visible"
          className="block size-full"
          videoClassName="aspect-auto size-full object-contain"
          stateClassName="aspect-auto min-h-full rounded-lg border-0 bg-black px-3 py-3 text-2xs text-white/80"
          onRetry={resource !== null ? refreshAssetUrl : undefined}
          actionsSource={actionsSource}
        />
      )}
      {safeSrc !== null && ctx?.onImageExpand && environmentId !== null ? (
        <button
          type="button"
          onClick={handleExpand}
          aria-label={t("chat.expandMedia", { name: file.name })}
          data-video-expand-button=""
          className="absolute top-1.5 right-1.5 z-10 cursor-pointer rounded-md bg-black/75 px-1.5 py-0.5 text-3xs font-medium text-white/95 transition-colors hover:bg-black/90 focus-visible:outline-2 focus-visible:outline-white"
        >
          {t("previewSessions.expand")}
        </button>
      ) : null}
    </div>
  );
}
