// Media Studio: a chat's generated image or video in the thread's right panel. The item comes from the host's media
// library (looked up by the chat attachment), shown first, with the same actions as the Studio and its lightbox.
import { useEffect, useState } from "react";
import type { MediaLibraryItem } from "@goat2/client";
import { useWebT } from "../i18n/index.ts";
import { MediaRevealFrame } from "../motion/index.ts";
import { deleteMediaLibraryItemViaApi, fetchMediaLibraryItemForAttachment, updateMediaLibraryItemViaApi } from "./api.ts";
import { formatBytes } from "../lib/formatBytes.ts";
import { useStableCallback } from "../lib/useLatest.ts";
import { AlertSmallIcon, ExpandViewerIcon, GalleryIcon, PlayIcon, RerollIcon } from "./icons.tsx";
import { HintButton } from "./HintButton.tsx";
import { MediaInspector } from "./MediaInspector.tsx";
import { MediaLightbox } from "./MediaLightbox.tsx";
import { openMediaStudio } from "./studio.ts";
import { useMediaItemFile } from "./useMediaFileSrc.ts";
import "./media-studio.css";

type Lookup =
  | { readonly key: string; readonly status: "ready"; readonly item: MediaLibraryItem }
  | { readonly key: string; readonly status: "missing" | "error" | "deleted" };

export function MediaPanelSurface({ threadId, attachmentId }: { readonly threadId: string; readonly attachmentId: string }) {
  const t = useWebT();
  const key = `${threadId}\u0000${attachmentId}`;
  const [lookup, setLookup] = useState<Lookup | null>(null);
  const [expanded, setExpanded] = useState(false);
  const [retryNonce, setRetryNonce] = useState(0);
  const current = lookup && lookup.key === key ? lookup : null;
  const item = current?.status === "ready" ? current.item : null;

  // ratchet-allow react-effect-hooks -- the tab resolves its chat attachment to the library item (fresh file links).
  useEffect(() => {
    const controller = new AbortController();
    void fetchMediaLibraryItemForAttachment(attachmentId, threadId, controller.signal).then(
      (found) => {
        if (!controller.signal.aborted) setLookup(found ? { key, status: "ready", item: found } : { key, status: "missing" });
      },
      () => {
        if (!controller.signal.aborted) setLookup({ key, status: "error" });
      },
    );
    return () => controller.abort();
  }, [attachmentId, threadId, key, retryNonce]);

  if (!current) {
    return (
      <div className="ms-panel" data-right-panel="media" role="status" aria-label={t("mediaGen.library.loading")}>
        <div className="ms-panel-skeleton" data-goat-skeleton-delay="">
          <div className="ms-panel-skeleton-media" aria-hidden="true">
            <MediaRevealFrame phase="loading" className="ms-reveal-fill" style={{ aspectRatio: "4 / 3" }} />
          </div>
          <div className="ms-panel-skeleton-line" />
          <div className="ms-panel-skeleton-line" data-short="" />
        </div>
      </div>
    );
  }
  if (!item) {
    return (
      <div className="ms-panel" data-right-panel="media">
        <div className="ms-panel-state" role={current.status === "error" ? "alert" : undefined}>
          {current.status === "error" ? <AlertSmallIcon className="size-4" /> : null}
          <p className="m-0">{current.status === "error" ? t("mediaGen.library.loadFailed") : t("mediaGen.panel.missing")}</p>
          {current.status === "error" ? (
            <button
              type="button"
              className="ms-pill"
              onClick={() => {
                setLookup(null);
                setRetryNonce((n) => n + 1);
              }}
            >
              {t("mediaGen.action.retry")}
            </button>
          ) : null}
        </div>
      </div>
    );
  }

  const actions = {
    onToggleSaved: (target: MediaLibraryItem) => {
      setLookup({ key, status: "ready", item: { ...target, saved: !target.saved } });
      void updateMediaLibraryItemViaApi(target.id, { saved: !target.saved }).then(
        (fresh) => setLookup({ key, status: "ready", item: fresh }),
        () => setLookup({ key, status: "ready", item: target }),
      );
    },
    onDelete: (target: MediaLibraryItem) => {
      setExpanded(false);
      void deleteMediaLibraryItemViaApi(target.id).then(() => setLookup({ key, status: "deleted" }), () => undefined);
    },
    onEdit: (target: MediaLibraryItem) => openMediaStudio({ item: target, intent: "edit" }),
    onReuse: (target: MediaLibraryItem) => openMediaStudio({ item: target, intent: "reuse" }),
    onReference: (target: MediaLibraryItem) => openMediaStudio({ item: target, intent: "reference" }),
  };

  return (
    <div className="ms-panel" data-right-panel="media" data-media-panel-item={item.id}>
      <div className="ms-panel-media">
        {item.kind === "video" ? (
          <PanelVideo key={item.id} item={item} />
        ) : (
          <PanelImage key={item.id} item={item} onExpand={() => setExpanded(true)} />
        )}
      </div>
      <MediaInspector
        item={item}
        actions={actions}
        extra={
          <>
            <button type="button" className="ms-icon-btn" data-media-action="open-studio" onClick={() => openMediaStudio({ viewItemId: item.id })}>
              <GalleryIcon className="size-3.5" />
              <span>{t("mediaGen.action.openStudio")}</span>
            </button>
            <HintButton type="button" className="ms-icon-btn" data-media-action="expand" aria-label={t("mediaGen.action.expand")} hint={t("mediaGen.action.expand")} onClick={() => setExpanded(true)}>
              <ExpandViewerIcon className="size-3.5" />
            </HintButton>
          </>
        }
      />
      <MediaLightbox
        items={[item]}
        activeId={expanded ? item.id : null}
        onNavigate={() => undefined}
        onClose={() => setExpanded(false)}
        findItem={() => undefined}
        actions={actions}
      />
    </div>
  );
}

/** The panel column is narrow: the small preview is enough; the original opens in the lightbox (Expand). */
function PanelImage({ item, onExpand }: { readonly item: MediaLibraryItem; readonly onExpand: () => void }) {
  const t = useWebT();
  const preview = useMediaItemFile(item, item.thumbUrl ? "thumb" : "full", { when: "mounted" });
  const attach = useStableCallback((node: HTMLElement | null) => preview.attach(node));
  const state = preview.state;
  if (state.kind === "ready") {
    const src = state.src;
    return <img ref={attach} src={src} alt={item.prompt} onClick={onExpand} draggable={false} onError={() => preview.onElementError(src)} />;
  }
  return (
    <div ref={attach} className="ms-panel-still" data-media-panel-file={state.kind} style={{ aspectRatio: String(item.width && item.height ? item.width / item.height : 1) }}>
      {state.kind === "failed" ? (
        <span className="ms-lb-status" role="status">
          <AlertSmallIcon className="size-3.5" />
          {t("mediaGen.tile.failed")}
          <button type="button" className="ms-lb-status-action" onClick={preview.retry}>
            <RerollIcon className="size-3.5" />
            {t("mediaGen.action.retry")}
          </button>
        </span>
      ) : state.kind === "offline" ? (
        <span className="ms-lb-status" role="status">{t("mediaGen.tile.offline")}</span>
      ) : (
        <MediaRevealFrame phase="loading" className="ms-reveal-fill" />
      )}
    </div>
  );
}

/** A chat video stays a still card until the person presses Play; only then does its file load. */
function PanelVideo({ item }: { readonly item: MediaLibraryItem }) {
  const t = useWebT();
  const [playing, setPlaying] = useState(false);
  if (playing) return <PanelVideoPlayer item={item} />;
  return (
    <button
      type="button"
      className="ms-tile-still ms-panel-still"
      data-media-action="play"
      aria-label={t("mediaGen.video.play")}
      style={{ aspectRatio: String(item.width && item.height ? item.width / item.height : 16 / 9) }}
      onClick={() => setPlaying(true)}
    >
      <span className="ms-still-play" aria-hidden="true">
        <PlayIcon className="size-5" />
      </span>
    </button>
  );
}

function PanelVideoPlayer({ item }: { readonly item: MediaLibraryItem }) {
  const t = useWebT();
  const file = useMediaItemFile(item, "full", { when: "mounted", priority: "high" });
  const attach = useStableCallback((node: HTMLElement | null) => file.attach(node));
  const state = file.state;
  if (state.kind === "ready") {
    const src = state.src;
    return <video ref={attach} src={src} controls autoPlay playsInline onError={() => file.onElementError(src)} />;
  }
  return (
    <div ref={attach} className="ms-tile-still ms-panel-still" data-media-panel-file={state.kind} style={{ aspectRatio: String(item.width && item.height ? item.width / item.height : 16 / 9) }}>
      {state.kind === "tooLarge" ? (
        <div className="ms-lb-too-large" data-media-too-large="">
          <p className="ms-lb-too-large-title">{t("mediaGen.tooLarge.title")}</p>
          <p className="ms-lb-too-large-body">{t("mediaGen.tooLarge.body", { size: formatBytes(item.sizeBytes) })}</p>
        </div>
      ) : (
        <span className="ms-lb-status" role="status">
          {state.kind === "failed" ? (
            <>
              <AlertSmallIcon className="size-3.5" />
              {t("mediaGen.video.failed")}
              <button type="button" className="ms-lb-status-action" data-media-action="retry-original" onClick={file.retry}>
                <RerollIcon className="size-3.5" />
                {t("mediaGen.action.retry")}
              </button>
            </>
          ) : state.kind === "offline" ? (
            t("mediaGen.tile.offline")
          ) : (
            t("mediaGen.video.loading", { size: formatBytes(item.sizeBytes) })
          )}
        </span>
      )}
    </div>
  );
}
