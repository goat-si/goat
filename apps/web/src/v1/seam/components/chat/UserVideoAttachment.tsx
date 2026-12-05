import { useWebT } from "../../../../i18n/index.ts";
// Seam (lane F / Wave 6-W5): replaces v1 apps/web/src/components/chat/UserVideoAttachment.tsx @916b5ccc1b2.
// Renders a sandboxed HTML5 <video controls playsInline preload="metadata"> attachment card with strict
// URL scheme sanitization (allowing only blob:, data:video/*, http:, https:, or relative / host asset paths),
// lightbox expansion via TimelineRowCtx.onImageExpand, and clean loading/unavailable fallback UI.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { useCallback, useContext, useState } from "react";
import type { AssetResource } from "@goat/contracts";
import { videoMimeType } from "@goat/shared/video";
import { RotateCwIcon, TriangleAlertIcon } from "../../../components/solar";
import {
  TimelineRowCtx,
  type TimelineRowSharedState,
} from "../../../components/chat/timelineRowContext";
import type { ChatFileAttachment } from "../../../types";
import { useAssetUrlRefresh, useAssetUrlState } from "../../assets/assetUrls.ts";
import { sanitizeMediaUrl } from "../../goat2/timeline/assetUrl.ts";
import { buildAttachmentVideoPreview } from "./ExpandedImagePreview.tsx";

export function UserVideoAttachment({ file }: { readonly file: ChatFileAttachment }) {
  const t = useWebT();
  const ctx = useContext(TimelineRowCtx) as TimelineRowSharedState | null;
  const environmentId = ctx?.activeThreadEnvironmentId ?? null;
  const [failedSrc, setFailedSrc] = useState<string | null>(null);
  const [retrying, setRetrying] = useState(false);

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

  const rawSrc = assetUrl._tag === "Success" ? assetUrl.url : (file.previewUrl ?? null);
  const safeSrc = sanitizeMediaUrl(rawSrc, "video");
  const isLoading = resource !== null && assetUrl._tag === "Loading" && safeSrc === null;
  const loadFailed = safeSrc !== null && failedSrc === safeSrc;
  const unavailable = !isLoading && (safeSrc === null || loadFailed);

  const handleRetry = useCallback(() => {
    if (retrying) return;
    if (resource === null) {
      setFailedSrc(null);
      return;
    }
    setRetrying(true);
    void refreshAssetUrl()
      .then((nextUrl) => {
        if (nextUrl) setFailedSrc(null);
      })
      .finally(() => setRetrying(false));
  }, [refreshAssetUrl, resource, retrying]);

  const handleExpand = useCallback(() => {
    if (!ctx?.onImageExpand || environmentId === null) return;
    const preview = buildAttachmentVideoPreview(environmentId, file);
    if (preview) ctx.onImageExpand(preview);
  }, [ctx, environmentId, file]);

  if (isLoading) {
    return (
      <div
        data-user-video-attachment={file.id}
        data-video-state="loading"
        className="flex aspect-[4/3] w-full flex-col items-center justify-center gap-1.5 rounded-lg border border-border/80 bg-black px-2 py-3 text-center text-2xs text-white/75"
      >
        <span className="truncate max-w-full font-medium">{file.name}</span>
        <span className="text-white/60">{t("chat.loadingVideo")}</span>
      </div>
    );
  }

  if (unavailable) {
    return (
      <div
        data-user-video-attachment={file.id}
        data-video-state="unavailable"
        className="flex aspect-[4/3] w-full flex-col items-center justify-center gap-2 rounded-lg border border-border/80 bg-black px-3 py-3 text-center text-2xs text-white/75"
      >
        <TriangleAlertIcon aria-hidden="true" className="size-4 text-destructive" />
        <span className="max-w-full truncate font-medium text-white/90" title={file.name}>
          {file.name}
        </span>
        <span className="text-white/60">{t("chat.videoUnavailable")}</span>
        {resource !== null || loadFailed ? (
          <button
            type="button"
            disabled={retrying}
            onClick={handleRetry}
            className="inline-flex cursor-pointer items-center gap-1 rounded-md border border-white/20 px-2 py-0.5 text-2xs text-white/85 transition-colors hover:bg-white/10 disabled:opacity-50 focus-visible:outline-2 focus-visible:outline-white"
          >
            <RotateCwIcon aria-hidden="true" className="size-3" />
            <span>{t(retrying ? "search.retrying" : "status.action.retry")}</span>
          </button>
        ) : null}
      </div>
    );
  }

  return (
    <div
      data-user-video-attachment={file.id}
      data-video-state="ready"
      className="relative flex aspect-[4/3] w-full flex-col overflow-hidden rounded-lg border border-border/80 bg-black"
    >
      <video
        controls
        playsInline
        preload="metadata"
        src={safeSrc!}
        aria-label={file.name}
        className="size-full object-contain"
        onError={() => setFailedSrc(safeSrc)}
      />
      {ctx?.onImageExpand && environmentId !== null ? (
        <button
          type="button"
          onClick={handleExpand}
          aria-label={t("chat.expandMedia", { name: file.name })}
          data-video-expand-button=""
          className="absolute top-1.5 right-1.5 cursor-pointer rounded-md bg-black/70 px-1.5 py-0.5 text-3xs font-medium text-white/90 transition-colors hover:bg-black/90 focus-visible:outline-2 focus-visible:outline-white"
        >
          {t("previewSessions.expand")}
        </button>
      ) : null}
    </div>
  );
}
