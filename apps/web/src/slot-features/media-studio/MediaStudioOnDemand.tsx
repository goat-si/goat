// What Media Studio draws only after a click or on hover: the model list, the Add menu, the body of More, the options
// sheet of a narrow window, a tile's actions, the mask button of an edit, and the line that says what a model switch changed. One chunk (deferredMediaStudioParts.tsx), so the
// page's first chunk does not carry them (#7115).
import { useState, type ReactNode } from "react";
import { groupMediaModelsByRoute, mediaModelKey, mediaModelRouteKind, type MediaLibraryItem, type MediaModelCapability, type MediaRouteKind, type MediaStudioOptionChange } from "@goat2/client";
import { useWebT, type WebTranslationKey, type WebTranslationVars } from "../../i18n/index.ts";
import { HintButton } from "../../media-gen/HintButton.tsx";
import { CloseSmallIcon, DownloadIcon, EditPencilIcon, MaskBrushIcon, ReferenceIcon, StarIcon, TrashIcon } from "../../media-gen/icons.tsx";
import { mediaFormatLabel, mediaQualityLabel } from "../../media-gen/studio.ts";
import { ChoiceChips, focusPopover, MediaProviderMark, radioGroupKeys, routeShortLabelKey, tabStop, usePopoverDismiss, type OptionPick } from "./MediaStudioOptions.tsx";
import { downloadMediaItemFile } from "../../media-gen/useMediaFileSrc.ts";
import type { MediaGalleryActions } from "./MediaGallery.tsx";
import type { MediaStudioController, MediaStudioSwitchNotice } from "./useMediaStudioController.ts";

type T = (key: WebTranslationKey, vars?: WebTranslationVars) => string;

function routeGroupLabelKey(routeKind: MediaRouteKind) {
  if (routeKind === "byos_cli") return "mediaGen.route.byosCli" as const;
  return "mediaGen.route.byok" as const;
}

/** The popover takes focus when it opens; a list that arrived after that takes it itself. */
function focusOpenedList(list: HTMLElement | null): void {
  const menu = list?.closest<HTMLElement>(".ms-menu");
  if (menu && !menu.contains(document.activeElement)) focusPopover(menu);
}

export function ModelOptions({
  models,
  activeKey,
  onPick,
}: {
  readonly models: ReadonlyArray<MediaModelCapability>;
  readonly activeKey: string | null;
  readonly onPick: OptionPick<MediaModelCapability>;
}) {
  const t = useWebT();
  const configured = models.filter((m) => m.configured);
  const groups = groupMediaModelsByRoute(configured);
  const ordered = groups.flatMap((g) => g.models);
  const active = ordered.find((m) => mediaModelKey(m) === activeKey) ?? null;
  return (
    <div role="radiogroup" aria-label={t("mediaGen.studio.model")} className="ms-list" data-media-model-picker="" ref={focusOpenedList} onKeyDown={radioGroupKeys(ordered, active, onPick)}>
      {groups.map((group) => (
        <div key={group.routeKind} className="ms-group" data-media-route-group={group.routeKind}>
          <div className="ms-group-label">{t(routeGroupLabelKey(group.routeKind))}</div>
          {group.models.map((m) => {
            const key = mediaModelKey(m);
            const routeKind = mediaModelRouteKind(m);
            return (
              <button
                key={key}
                type="button"
                role="radio"
                aria-checked={key === activeKey}
                tabIndex={tabStop(key === activeKey, ordered.indexOf(m), active !== null)}
                className="ms-row"
                data-media-model={m.modelId}
                data-media-provider={m.provider}
                data-media-route-kind={routeKind}
                onClick={() => onPick(m, false)}
              >
                <MediaProviderMark provider={m.provider} />
                <span className="ms-row-label">{m.displayName}</span>
                <span className="ms-row-meta">{t(routeShortLabelKey(routeKind))}</span>
              </button>
            );
          })}
        </div>
      ))}
    </div>
  );
}

/**
 * The studio's options when the frame shows no sidebar (narrow windows, or the sidebar closed): the same library
 * filters and create options in one opaque sheet over the stage, opened from the prompt bar. Escape, the backdrop or
 * Close dismiss it; focus goes back to the chip that opened it.
 */
export function OptionsSheet({ label, onClose, children }: { readonly label: string; readonly onClose: (returnFocus: boolean) => void; readonly children: ReactNode }) {
  const t = useWebT();
  const [box, setBox] = useState<HTMLDivElement | null>(null);
  usePopoverDismiss(box, onClose, ".ms-menu");
  return (
    <>
      <div className="ms-sheet-scrim" aria-hidden="true" data-media-options-scrim="" />
      <div
        className="ms-sheet"
        role="dialog"
        aria-modal="true"
        aria-label={label}
        data-media-options-sheet=""
        ref={(el) => {
          setBox(el);
          if (el && !el.contains(document.activeElement)) focusPopover(el);
        }}
      >
        <div className="ms-sheet-head">
          <span className="ms-side-title">{label}</span>
          <button type="button" className="ms-sheet-close" aria-label={t("mediaGen.lightbox.close")} onClick={() => onClose(true)} data-media-options-close="">
            <CloseSmallIcon className="size-3.5" />
          </button>
        </div>
        {children}
      </div>
    </>
  );
}

/** Where a reference comes from: a file or the library. */
export function AddMenu({ onUpload, onLibrary }: { readonly onUpload: () => void; readonly onLibrary: () => void }) {
  const t = useWebT();
  return (
    <div className="ms-list" ref={focusOpenedList}>
      <button type="button" className="ms-row" onClick={onUpload} data-media-add-upload="">
        <span className="ms-row-label">{t("mediaGen.studio.upload")}</span>
      </button>
      <button type="button" className="ms-row" onClick={onLibrary} data-media-add-library="">
        <span className="ms-row-label">{t("mediaGen.studio.fromLibrary")}</span>
      </button>
    </div>
  );
}

/** Format and Transparent background: one chip grammar (PHIL-05), the toggle is a segment that is pressed or not. */
export function FormatOptions({ studio }: { readonly studio: MediaStudioController }) {
  const t = useWebT();
  const transparentLabel = t("mediaGen.studio.transparent");
  return (
    <div className="ms-more-body">
      <span className="ms-size-label">{t("mediaGen.studio.format")}</span>
      <ChoiceChips
        name="format"
        label={t("mediaGen.studio.format")}
        options={studio.formats}
        value={studio.options.outputFormat}
        format={(f) => mediaFormatLabel(f)}
        onPick={(f) => studio.setFormat(f)}
      />
      <div data-media-transparent-row="">
        {studio.supportsTransparent ? (
          <div className="goat2-segmented">
            <button
              type="button"
              className="goat2-segment"
              aria-pressed={studio.options.transparentBackground}
              data-media-transparent=""
              onClick={() => studio.setTransparent(!studio.options.transparentBackground)}
            >
              {transparentLabel}
            </button>
          </div>
        ) : (
          <HintButton
            type="button"
            className="ms-option-fact"
            aria-disabled="true"
            aria-label={t("mediaGen.studio.unavailableLabel", { option: transparentLabel, reason: t("mediaGen.studio.notOffered") })}
            hint={t("mediaGen.studio.notOffered")}
            data-media-transparent=""
            data-media-option-unavailable=""
          >
            {transparentLabel}
          </HintButton>
        )}
      </div>
    </div>
  );
}

/** A whole sentence per option, so no language has to glue a label to a verb (N1). */
const BY_MODEL: Readonly<Record<Exclude<MediaStudioOptionChange["field"], "transparentBackground">, WebTranslationKey>> = {
  aspectRatio: "mediaGen.change.byModelRatio",
  resolution: "mediaGen.change.byModelResolution",
  quality: "mediaGen.change.byModelQuality",
  outputFormat: "mediaGen.change.byModelFormat",
  durationSeconds: "mediaGen.change.byModelLength",
};

const CHANGE_LABEL: Readonly<Record<MediaStudioOptionChange["field"], WebTranslationKey>> = {
  aspectRatio: "mediaGen.studio.shape",
  resolution: "mediaGen.studio.resolution",
  quality: "mediaGen.studio.quality",
  outputFormat: "mediaGen.studio.format",
  transparentBackground: "mediaGen.studio.transparent",
  durationSeconds: "mediaGen.studio.length",
};

function changeValue(change: MediaStudioOptionChange, value: string | number | boolean, t: T): string {
  if (change.field === "quality") return mediaQualityLabel(String(value), t);
  if (change.field === "outputFormat") return mediaFormatLabel(String(value));
  if (change.field === "durationSeconds") return t("mediaGen.studio.seconds", { seconds: String(value) });
  return String(value);
}

/** One quiet line naming what a model switch changed: "For Grok Imagine: Resolution 4K → 2k · Shape 21:9 → 16:9". */
function describeSwitchNotice(notice: MediaStudioSwitchNotice, t: T): string {
  const parts = notice.changes.map((change) => {
    if (change.field === "transparentBackground") return t("mediaGen.change.transparentOff");
    if (change.to === null) return t(BY_MODEL[change.field]);
    const option = t(CHANGE_LABEL[change.field]);
    return t("mediaGen.change.value", { option, from: changeValue(change, change.from, t), to: changeValue(change, change.to, t) });
  });
  return t("mediaGen.change.line", { model: notice.modelName, changes: parts.join(" · ") });
}

export function SwitchNotice({ notice }: { readonly notice: MediaStudioSwitchNotice }) {
  const t = useWebT();
  return <div className="ms-hint" role="status" data-media-switch-notice="" data-goat-view-enter="">{describeSwitchNotice(notice, t)}</div>;
}

/** What a gallery tile offers on hover or focus: save and download on top, reference, edit and delete at the bottom. */
export function TileActions({ item, actions, hostedTooLarge }: { readonly item: MediaLibraryItem; readonly actions: MediaGalleryActions; readonly hostedTooLarge: boolean }) {
  const t = useWebT();
  // The question opens on its safe answer, so Enter twice deletes nothing; "back" returns the focus to Delete.
  const [asking, setAsking] = useState<"no" | "yes" | "back">("no");
  const saveLabel = item.saved ? t("mediaGen.action.unsave") : t("mediaGen.action.save");
  return (
    <div className="ms-tile-veil">
      <div className="ms-tile-actions" data-corner="top" onClick={(e) => e.stopPropagation()}>
        <HintButton
          type="button"
          className="ms-chip-btn"
          aria-pressed={item.saved}
          aria-label={saveLabel}
          hint={saveLabel}
          data-media-action="save"
          onClick={() => actions.onToggleSaved(item)}
        >
          <StarIcon className="size-3.5" filled={item.saved} />
        </HintButton>
        {hostedTooLarge ? null : (
          <HintButton
            type="button"
            className="ms-chip-btn"
            aria-label={t("mediaGen.action.download")}
            hint={t("mediaGen.action.download")}
            data-media-action="download"
            onClick={() => void downloadMediaItemFile(item).catch(() => undefined)}
          >
            <DownloadIcon className="size-3.5" />
          </HintButton>
        )}
      </div>
      <div className="ms-tile-actions" data-corner="bottom" onClick={(e) => e.stopPropagation()}>
        {item.kind === "video" ? null : (
          <>
            <HintButton type="button" className="ms-chip-btn" aria-label={t("mediaGen.action.reference")} hint={t("mediaGen.action.reference")} data-media-action="reference" onClick={() => actions.onReference(item)}>
              <ReferenceIcon className="size-3.5" />
            </HintButton>
            <HintButton type="button" className="ms-chip-btn" aria-label={t("mediaGen.action.edit")} hint={t("mediaGen.action.edit")} data-media-action="edit" onClick={() => actions.onEdit(item)}>
              <EditPencilIcon className="size-3.5" />
            </HintButton>
          </>
        )}
        {asking === "yes" ? (
          <span style={{ display: "contents" }} onBlur={(e) => { if (!e.currentTarget.contains(e.relatedTarget)) setAsking((now) => (now === "yes" ? "no" : now)); }}>
            <button type="button" className="ms-chip-btn" data-media-action="delete-confirm" onClick={() => actions.onDelete(item)}>
              <TrashIcon className="size-3.5" />
              <span className="ms-chip-label">{t("mediaGen.action.deleteConfirm")}</span>
            </button>
            <button type="button" className="ms-chip-btn" data-media-action="delete-cancel" onClick={() => setAsking("back")} autoFocus>
              <span className="ms-chip-label">{t("mediaGen.pending.cancel")}</span>
            </button>
          </span>
        ) : (
          <HintButton type="button" className="ms-chip-btn" aria-label={t("mediaGen.action.delete")} hint={t("mediaGen.action.delete")} data-media-action="delete" autoFocus={asking === "back"} onClick={() => setAsking("yes")}>
            <TrashIcon className="size-3.5" />
          </HintButton>
        )}
      </div>
    </div>
  );
}

/** Opens the mask painter for the image being edited. */
export function MaskButton({ pressed, onClick }: { readonly pressed: boolean; readonly onClick: () => void }) {
  const t = useWebT();
  return (
    <HintButton type="button" className="ms-ref-add" aria-pressed={pressed} aria-label={t("mediaGen.studio.mask")} hint={t("mediaGen.studio.mask")} onClick={onClick} data-media-mask="">
      <MaskBrushIcon className="size-4" />
    </HintButton>
  );
}
