// Media Studio: a chat's generated image or video in the thread's right panel. The item comes from the host's media
// library (looked up by the chat attachment), shown first, with the same actions as the Studio and its lightbox.
import { useEffect, useState } from "react";
import type { MediaLibraryItem } from "@goat2/client";
import { useWebT } from "../i18n/index.ts";
import { deleteMediaLibraryItemViaApi, fetchMediaLibraryItemForAttachment, updateMediaLibraryItemViaApi } from "./api.ts";
import { ExpandViewerIcon, GalleryIcon } from "./icons.tsx";
import { HintButton } from "./HintButton.tsx";
import { MediaInspector } from "./MediaInspector.tsx";
import { MediaLightbox } from "./MediaLightbox.tsx";
import { openMediaStudio } from "./studio.ts";
import { useMediaFileSrc } from "./useMediaFileSrc.ts";
import "./media-studio.css";

type Lookup =
  | { readonly key: string; readonly status: "ready"; readonly item: MediaLibraryItem }
  | { readonly key: string; readonly status: "missing" | "error" | "deleted" };

export function MediaPanelSurface({ threadId, attachmentId }: { readonly threadId: string; readonly attachmentId: string }) {
  const t = useWebT();
  const key = `${threadId}\u0000${attachmentId}`;
  const [lookup, setLookup] = useState<Lookup | null>(null);
  const [expanded, setExpanded] = useState(false);
  const current = lookup && lookup.key === key ? lookup : null;
  const item = current?.status === "ready" ? current.item : null;
  const src = useMediaFileSrc(item?.url);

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
  }, [attachmentId, threadId, key]);

  if (!current) return <div className="ms-panel" data-right-panel="media" role="status" aria-label={t("mediaGen.library.loading")} />;
  if (!item) {
    return (
      <div className="ms-panel" data-right-panel="media">
        <p className="ms-panel-state">{current.status === "error" ? t("mediaGen.library.loadFailed") : t("mediaGen.panel.missing")}</p>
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
        {src === null ? null : item.kind === "video" ? (
          <video src={src} controls playsInline preload="metadata" />
        ) : (
          <img src={src} alt={item.prompt} onClick={() => setExpanded(true)} draggable={false} />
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
      {expanded ? (
        <MediaLightbox items={[item]} activeId={item.id} onNavigate={() => undefined} onClose={() => setExpanded(false)} findItem={() => undefined} actions={actions} />
      ) : null}
    </div>
  );
}
