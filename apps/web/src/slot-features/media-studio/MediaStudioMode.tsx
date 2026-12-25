// Media Studio: the rail's Media destination (mode "media"). One page holds the whole studio: the sidebar keeps the
// library filters and the create options, the well is the gallery edge to edge with the prompt bar floating over it,
// and any item opens full size in the lightbox. Generations run without a chat thread and land in the host's library.
// It renders in the workspace's thread.stage slot (slot-features/media-studio/manifest.ts), which hands it the frame.
import { lazy, Suspense, useEffect, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { MEDIA_LIBRARY_FILTERS, type MediaLibraryFilter, type MediaLibraryItem } from "@goat2/client";
import * as P from "../../paper/parts.tsx";
import { useWebT } from "../../i18n/index.ts";
import type { ThreadStageSlotProps } from "../../feature-sdk/slots.ts";
import { SETTINGS_SECRETS_PATH } from "../../settings/SettingsMode.tsx";
import { resolveMediaFileUrl } from "../../media-gen/api.ts";
import { ensureMediaCapabilitiesLoaded } from "../../media-gen/capabilitiesStore.ts";
import { AlertSmallIcon, GalleryIcon, KeyIcon, MediaImageIcon, MediaVideoIcon, StarIcon, CloseSmallIcon } from "../../media-gen/icons.tsx";
import { MediaGallery, MediaGalleryEmpty, MediaGallerySkeleton, preloadMediaPendingTile } from "./MediaGallery.tsx";
import { toastManager } from "../../components/ui/toast";
import { MediaPromptBar } from "./MediaPromptBar.tsx";
import {
  ChoiceChips,
  COUNT_OPTIONS,
  ModelPicker,
  ModePicker,
  MoreOptions,
  QualityOptions,
  ReferenceSlots,
  SizeOptions,
} from "./MediaStudioOptions.tsx";
import { MEDIA_STUDIO_PARTS, OptionsSheet } from "./deferredMediaStudioParts.ts";
import { mediaStudioStore, takePendingMediaView, useMediaStudioState } from "../../media-gen/studio.ts";
import { useMediaStudioController } from "./useMediaStudioController.ts";
import { uploadMediaInputViaApi } from "../../media-gen/api.ts";
import { preloadWhenIdle } from "../../deferredSurface.ts";
import { visibleInterval } from "../../lib/visibleInterval.ts";
import "../../media-gen/media-studio.css";
import { MediaButton } from "../../media-gen/HintButton.tsx";
import { EmptyState } from "../../components/ui/empty.tsx";

const loadPainter = () => import("./MediaMaskPainter.tsx").then((m) => m.MediaMaskPainter);
// Opened on demand from the Providers button, so it stays out of the studio's first chunk (manifest chunkGzipMax).
const MediaProvidersPanel = lazy(() => import("./MediaProvidersPanel.tsx").then((m) => ({ default: m.MediaProvidersPanel })));

// The lightbox and its details panel are not needed when the page opens: they load on the first tile hover or focus (or
// an open), so the first open does not wait, and stay out of the studio's first chunk (manifest chunkGzipMax).
type LightboxComponent = typeof import("../../media-gen/MediaLightbox.tsx").MediaLightbox;
let loadedLightbox: LightboxComponent | null = null;
let lightboxLoad: Promise<LightboxComponent> | null = null;
const lightboxListeners = new Set<() => void>();
function loadLightbox(): Promise<LightboxComponent> {
  lightboxLoad ??= import("../../media-gen/MediaLightbox.tsx").then(
    (m) => {
      loadedLightbox = m.MediaLightbox;
      for (const listener of [...lightboxListeners]) listener();
      return m.MediaLightbox;
    },
    (error: unknown) => {
      // A failed chunk load can be tried again on the next open.
      lightboxLoad = null;
      throw error;
    },
  );
  return lightboxLoad;
}
function subscribeLightbox(listener: () => void): () => void {
  lightboxListeners.add(listener);
  return () => {
    lightboxListeners.delete(listener);
  };
}
const preloadLightbox = () => {
  if (loadedLightbox === null) void loadLightbox().catch(() => undefined);
};
/** A pointer or focus on the stage (a tile, the prompt): fetch the lightbox and the running-job cards before they are needed. */
const preloadStage = () => {
  preloadLightbox();
  preloadMediaPendingTile();
};

const FILTER_LABEL = {
  all: "mediaGen.filter.all",
  images: "mediaGen.filter.images",
  videos: "mediaGen.filter.videos",
  saved: "mediaGen.filter.saved",
} as const;

function FilterIcon({ filter }: { readonly filter: MediaLibraryFilter }) {
  if (filter === "images") return <MediaImageIcon className="size-3.5" />;
  if (filter === "videos") return <MediaVideoIcon className="size-3.5" />;
  if (filter === "saved") return <StarIcon className="size-3.5" />;
  return <GalleryIcon className="size-3.5" />;
}

export function MediaStudioMode(props: ThreadStageSlotProps) {
  const t = useWebT();
  const store = mediaStudioStore();
  const state = useMediaStudioState();
  const studio = useMediaStudioController();
  const { draft, model } = studio;
  const [viewId, setViewId] = useState<string | null>(() => {
    const pending = takePendingMediaView();
    if (pending !== null) preloadLightbox();
    return pending;
  });
  const Lightbox = useSyncExternalStore(subscribeLightbox, () => loadedLightbox, () => null);
  const [picking, setPicking] = useState(false);
  const [mask, setMask] = useState<{ src: string; Painter: Awaited<ReturnType<typeof loadPainter>> } | null>(null);
  const [providersOpen, setProvidersOpen] = useState(false);
  const [uploadFailed, setUploadFailed] = useState(false);
  const [sheetOpen, setSheetOpen] = useState(false);
  const optionsChip = useRef<HTMLButtonElement | null>(null);
  const fileInput = useRef<HTMLInputElement | null>(null);

  // ratchet-allow react-effect-hooks -- the page loads its library and model list when it opens and mints fresh file links on focus.
  useEffect(() => {
    ensureMediaCapabilitiesLoaded();
    preloadWhenIdle(MEDIA_STUDIO_PARTS);
    if (store.getState().status === "idle") store.setFilter("all");
    else store.refreshIfStale();
    const onFocus = () => store.refreshIfStale();
    window.addEventListener("focus", onFocus);
    // File links last an hour; a gallery left open renews them before they lapse, while it is visible (PR-059: a hidden
    // window renews them when it shows again).
    const stopRenewing = visibleInterval(onFocus, 60_000);
    return () => {
      window.removeEventListener("focus", onFocus);
      stopRenewing();
    };
  }, [store]);

  const findItem = (id: string) => state.items.find((item) => item.id === id);
  const itemActions = {
    onToggleSaved: (item: MediaLibraryItem) => void store.setSaved(item.id, !item.saved),
    onDelete: (item: MediaLibraryItem) => {
      if (viewId === item.id) {
        const index = state.items.findIndex((i) => i.id === item.id);
        const next = state.items[index + 1] ?? state.items[index - 1];
        setViewId(next ? next.id : null);
      }
      void store.remove(item.id);
    },
    onEdit: (item: MediaLibraryItem) => {
      studio.fromItem(item, "edit");
      setViewId(null);
    },
    onReuse: (item: MediaLibraryItem) => {
      studio.fromItem(item, "reuse");
      setViewId(null);
    },
    onReference: (item: MediaLibraryItem) => {
      studio.fromItem(item, "reference");
      setPicking(false);
      setViewId(null);
    },
  };

  async function onFile(file: File | undefined) {
    if (!file) return;
    setUploadFailed(!(await studio.addReferenceFile(file)));
  }

  const isVideo = draft.mode === "video";
  const durations = model?.durationsSeconds ?? [];
  const maskSource = draft.mode === "edit" && model?.supportsMask ? draft.references[0] : undefined;
  const maskSrc = maskSource?.previewUrl
    ? maskSource.previewUrl.startsWith("/api/")
      ? resolveMediaFileUrl(maskSource.previewUrl)
      : maskSource.previewUrl
    : null;
  const openMask = maskSrc ? () => {
    void loadPainter().then(
      (Painter) => setMask({ src: maskSrc, Painter }),
      () => toastManager.add({ type: "error", title: t("app.chunkLoadFailed") }),
    );
  } : undefined;
  const noHost = studio.caps.error === "no_host";
  const readyProviderCount = studio.providers.filter((p) => p.ready).length;
  const openItem = (item: MediaLibraryItem) => {
    setViewId(item.id);
    if (loadedLightbox !== null) return;
    void loadLightbox().catch(() => {
      setViewId((current) => (current === item.id ? null : current));
      toastManager.add({ type: "error", title: t("app.chunkLoadFailed") });
    });
  };
  const openProviders = () => {
    if (studio.providers.length > 0) {
      setProvidersOpen(true);
    } else {
      props.openSettings(SETTINGS_SECRETS_PATH);
    }
  };

  const sideNav = (
      <nav className="ms-side" aria-label={t("mediaGen.nav")} data-media-sidebar="">
        {/* The top bar shows the page's name; the page keeps a heading for screen readers. */}
        <h1 className="ms-sr-only">{t("mediaGen.nav")}</h1>
        <div className="ms-side-section">
          {MEDIA_LIBRARY_FILTERS.map((filter) => (
            <button
              key={filter}
              type="button"
              className="ms-row"
              aria-current={state.filter === filter ? "page" : undefined}
              data-media-filter={filter}
              onClick={() => {
                store.setFilter(filter);
                setSheetOpen(false);
              }}
            >
              <FilterIcon filter={filter} />
              <span className="ms-row-label">{t(FILTER_LABEL[filter])}</span>
              {state.filter === filter && state.status === "ready" ? <span className="ms-row-meta">{state.total}</span> : null}
            </button>
          ))}
        </div>
        <div className="ms-side-section">
          <span className="ms-side-label">{t("mediaGen.studio.create")}</span>
          <ModePicker mode={draft.mode} onChange={(m) => studio.setMode(m)} />
        </div>
        <div className="ms-side-section" data-media-side-section="model">
          <span className="ms-side-label">{t("mediaGen.studio.model")}</span>
          {studio.models.length > 0 ? (
            <ModelPicker models={studio.models} model={model} needsSelection={studio.needsModelSelection} onPick={(m) => studio.selectModel(m)} />
          ) : studio.caps.status === "ready" ? (
            <div className="ms-side-empty" data-media-no-models="">
              <span className="ms-hint">{t("mediaGen.providers.noneActive")}</span>
              <MediaButton className="self-start" onClick={openProviders} data-media-connect-key-side="">
                {t("mediaGen.providers.manage")}
              </MediaButton>
            </div>
          ) : null}
        </div>
        {/* Size (shape + resolution + result) and Quality stay in place for every model; one without choices dims in place. */}
        <div className="ms-side-section" data-media-side-section="size">
          <span className="ms-side-label">{t("mediaGen.studio.size")}</span>
          <SizeOptions studio={studio} />
        </div>
        <div className="ms-side-section" data-media-side-section="quality">
          <span className="ms-side-label">{t("mediaGen.studio.quality")}</span>
          <QualityOptions studio={studio} />
        </div>
        <div className="ms-side-section" data-media-side-section={isVideo ? "length" : "count"}>
          <span className="ms-side-label">{isVideo ? t("mediaGen.studio.length") : t("mediaGen.studio.count")}</span>
          {isVideo ? (
            <ChoiceChips label={t("mediaGen.studio.length")} options={durations} value={studio.options.durationSeconds} format={(s) => t("mediaGen.studio.seconds", { seconds: s })} onPick={(s) => studio.patch({ durationSeconds: s })} />
          ) : (
            <ChoiceChips label={t("mediaGen.studio.count")} options={COUNT_OPTIONS} value={draft.count} format={(n) => "×" + n} onPick={(n) => studio.patch({ count: n })} />
          )}
        </div>
        <div className="ms-side-section">
          <span className="ms-side-label">{draft.mode === "edit" ? t("mediaGen.studio.source") : t("mediaGen.studio.reference")}</span>
          <div className="ms-side-refs">
            <ReferenceSlots
              references={draft.references}
              max={draft.mode === "edit" ? 1 : Math.max(1, model?.maxReferenceImages ?? 1)}
              onRemove={studio.removeReference}
              onAdd={() => fileInput.current?.click()}
              onMask={openMask}
              hasMask={draft.maskPath !== null}
            />
          </div>
          {uploadFailed ? <span className="ms-hint" role="alert">{t("mediaGen.studio.uploadFailed")}</span> : null}
        </div>
        <MoreOptions studio={studio} />
      </nav>
  );
  // The frame passes no wrapSidebar when its responsive sidebar is closed (narrow windows, or closed by the person):
  // then the studio draws no sidebar of its own, and the prompt bar opens the same options in a sheet.
  const sidebar = props.wrapSidebar ? props.wrapSidebar(<P.Sidebar>{sideNav}</P.Sidebar>) : null;
  const sidebarHidden = sidebar === null || sidebar === undefined;
  const closeSheet = (returnFocus: boolean) => {
    setSheetOpen(false);
    if (returnFocus) optionsChip.current?.focus();
  };

  const renderStateNotice = (icon: ReactNode, title: string, sub: string, actionLabel: string, onAction: () => void, alert = false) => (
    <div className="ms-empty" role={alert ? "alert" : undefined} data-goat-view-enter="">
      <EmptyState icon={icon} title={title} description={sub}>
        <MediaButton onClick={onAction}>{actionLabel}</MediaButton>
      </EmptyState>
    </div>
  );

  const empty = state.status === "ready" && state.items.length === 0 && state.pending.length === 0;
  let canvas: ReactNode;
  if (noHost) {
    canvas = renderStateNotice(
      <GalleryIcon className="size-6" />,
      t("mediaGen.studio.noHost"),
      t("mediaGen.studio.noHostHint"),
      t("mediaGen.studio.openSettings"),
      () => props.openSettings("/settings/machines"),
    );
  } else if (state.status === "error" && state.items.length === 0) {
    canvas = renderStateNotice(
      <AlertSmallIcon className="size-5" />,
      t("mediaGen.library.loadFailed"),
      t("mediaGen.library.loadFailedHint"),
      t("mediaGen.action.retry"),
      () => void store.refresh(),
      true,
    );
  } else if (empty) {
    canvas = (
      <MediaGalleryEmpty
        filtered={state.filter !== "all"}
        onStarter={(prompt) => studio.patch({ prompt })}
        onShowAll={() => store.setFilter("all")}
      />
    );
  } else if ((state.status === "loading" || state.status === "idle") && state.items.length === 0 && state.pending.length === 0) {
    canvas = <MediaGallerySkeleton />;
  } else {
    canvas = (
      <MediaGallery
        items={state.items}
        pending={state.pending}
        picking={picking}
        newestId={state.lastCreatedId}
        onReachEnd={() => void store.loadMore()}
        actions={{
          ...itemActions,
          onOpen: openItem,
          onCancel: (id) => store.cancel(id),
          onRetry: (id) => void store.retry(id),
          onDismiss: (id) => store.dismiss(id),
        }}
      />
    );
  }

  const main = (
    <div className="ms-well" data-media-studio="" data-media-filter-active={state.filter}>
      <div className="ms-body">
        <div className="ms-stage" onPointerOver={preloadStage} onFocus={preloadStage}>
          <div className="ms-canvas">
            <div className="ms-canvas-bar">
              <div>
                {picking ? (
                  <span className="ms-notice" data-media-picking="">{t("mediaGen.studio.pickReference")}</span>
                ) : null}
              </div>
              <div className="ms-canvas-actions">
                {picking ? (
                  <MediaButton onClick={() => setPicking(false)}>
                    <CloseSmallIcon className="size-3" />
                    {t("mediaGen.mask.cancel")}
                  </MediaButton>
                ) : null}
                {!noHost && studio.providers.length > 0 ? (
                  <MediaButton
                    aria-expanded={providersOpen}
                    onClick={() => setProvidersOpen((cur) => !cur)}
                    data-media-providers-toggle=""
                  >
                    <KeyIcon className="size-3" />
                    {t("mediaGen.providers.title")}
                    <span className="ms-row-meta">{readyProviderCount}</span>
                  </MediaButton>
                ) : null}
              </div>
            </div>
            {canvas}
          </div>
          {noHost ? null : (
            <MediaPromptBar
              studio={studio}
              onConnectKey={openProviders}
              onPickFromLibrary={() => setPicking(true)}
              onAddFile={() => fileInput.current?.click()}
              onMask={openMask}
              optionsOpen={sheetOpen}
              onOpenOptions={sidebarHidden ? () => setSheetOpen((cur) => !cur) : undefined}
              registerOptionsChip={(el) => {
                optionsChip.current = el;
              }}
            />
          )}
          {!noHost && sidebarHidden && sheetOpen ? (
            <OptionsSheet label={t("mediaGen.studio.options")} onClose={closeSheet}>
              {sideNav}
            </OptionsSheet>
          ) : null}
        </div>
        {!noHost && providersOpen && studio.providers.length > 0 ? (
          <Suspense fallback={null}>
            <MediaProvidersPanel studio={studio} onClose={() => setProvidersOpen(false)} />
          </Suspense>
        ) : null}
      </div>
      <input
        ref={fileInput}
        type="file"
        accept="image/png,image/jpeg,image/webp,image/gif"
        hidden
        onChange={(e) => {
          void onFile(e.target.files?.[0]);
          e.target.value = "";
        }}
      />
      {Lightbox ? (
        <Lightbox
          items={state.items}
          activeId={viewId}
          onNavigate={setViewId}
          onClose={() => setViewId(null)}
          findItem={findItem}
          actions={itemActions}
        />
      ) : null}
      {mask && mask.src === maskSrc ? (
        <mask.Painter
          src={maskSrc}
          onCancel={() => setMask(null)}
          onDone={(blob) => {
            setMask(null);
            void uploadMediaInputViaApi(new File([blob], "mask.png", { type: "image/png" })).then(
              (uploaded) => studio.patch({ maskPath: uploaded.path }),
              () => setUploadFailed(true),
            );
          }}
        />
      ) : null}
    </div>
  );

  return <P.Frame top={props.top} rail={props.rail} sidebar={sidebar} main={main} />;
}
