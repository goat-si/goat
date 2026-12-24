// Media Studio: one item's actions and facts. The lightbox's side column and the chat's right-panel tab both render it,
// so Save, Download, Edit, Reuse, Use as reference, Copy prompt and Delete behave the same everywhere.
import { useState, type ReactNode } from "react";
import { formatMediaDimensions, formatMediaDuration, type MediaLibraryItem } from "@goat2/client";
import { useWebLocale, useWebT } from "../i18n/index.ts";
import { downloadMediaItem } from "./api.ts";
import { useMediaCapabilities } from "./capabilitiesStore.ts";
import { formatFriendlyMediaModelLabel, formatMediaRatioLabel } from "./displayFormat.ts";
import { CheckSmallIcon, CopyPathIcon, DownloadIcon, EditPencilIcon, ReferenceIcon, RerollIcon, StarIcon, TrashIcon } from "./icons.tsx";
import { HintButton } from "./HintButton.tsx";
import { uiDateTimeFormat } from "../uiDateTime.ts";

export interface MediaInspectorActions {
  readonly onToggleSaved: (item: MediaLibraryItem) => void;
  readonly onDelete: (item: MediaLibraryItem) => void;
  readonly onEdit: (item: MediaLibraryItem) => void;
  readonly onReuse: (item: MediaLibraryItem) => void;
  readonly onReference: (item: MediaLibraryItem) => void;
}

export function MediaInspector({
  item,
  actions,
  extra,
}: {
  readonly item: MediaLibraryItem;
  readonly actions: MediaInspectorActions;
  /** Surface-specific buttons placed first (Open in Studio, Expand). */
  readonly extra?: ReactNode;
}) {
  const t = useWebT();
  const locale = useWebLocale();
  const caps = useMediaCapabilities();
  const [copied, setCopied] = useState(false);
  const [downloading, setDownloading] = useState(false);
  const [downloadFailed, setDownloadFailed] = useState(false);
  const [expanded, setExpanded] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const size = formatMediaDimensions(item.width, item.height);
  const duration = formatMediaDuration(item.durationMs);
  const created = uiDateTimeFormat({ dateStyle: "medium", timeStyle: "short" }, locale).format(item.createdAtMs);
  const longPrompt = item.prompt.length > 280 || item.prompt.split("\n").length > 6;

  async function handleDownload() {
    setDownloading(true);
    setDownloadFailed(false);
    try {
      await downloadMediaItem(item);
    } catch {
      setDownloadFailed(true);
    }
    setDownloading(false);
  }

  async function handleCopy() {
    try {
      await navigator.clipboard.writeText(item.prompt);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1600);
    } catch {
      setCopied(false);
    }
  }

  return (
    <div className="ms-inspector" data-media-inspector={item.id}>
      <div className="ms-ins-actions">
        <div className="ms-ins-primary">
        {extra}
        <button type="button" className="ms-icon-btn" data-primary="" data-media-action="download" disabled={downloading} onClick={() => void handleDownload()}>
          <DownloadIcon className="size-3.5" />
          <span>{downloadFailed ? t("mediaGen.action.retry") : t("mediaGen.action.download")}</span>
        </button>
        </div>
        <div className="ms-ins-tools">
        <HintButton
          type="button"
          className="ms-icon-btn"
          data-media-action="save"
          aria-pressed={item.saved}
          aria-label={item.saved ? t("mediaGen.action.unsave") : t("mediaGen.action.save")}
          hint={item.saved ? t("mediaGen.action.unsave") : t("mediaGen.action.save")}
          onClick={() => actions.onToggleSaved(item)}
        >
          <StarIcon className="size-3.5" filled={item.saved} />
        </HintButton>
        {item.kind === "image" ? (
          <HintButton type="button" className="ms-icon-btn" data-media-action="edit" aria-label={t("mediaGen.action.edit")} hint={t("mediaGen.action.edit")} onClick={() => actions.onEdit(item)}>
            <EditPencilIcon className="size-3.5" />
          </HintButton>
        ) : null}
        <HintButton type="button" className="ms-icon-btn" data-media-action="reuse" aria-label={t("mediaGen.action.reuse")} hint={t("mediaGen.action.reuse")} onClick={() => actions.onReuse(item)}>
          <RerollIcon className="size-3.5" />
        </HintButton>
        {item.kind === "image" ? (
          <HintButton type="button" className="ms-icon-btn" data-media-action="reference" aria-label={t("mediaGen.action.reference")} hint={t("mediaGen.action.reference")} onClick={() => actions.onReference(item)}>
            <ReferenceIcon className="size-3.5" />
          </HintButton>
        ) : null}
        <HintButton type="button" className="ms-icon-btn" data-media-action="copy" aria-label={t("mediaGen.action.copyPrompt")} hint={t("mediaGen.action.copyPrompt")} onClick={() => void handleCopy()}>
          {copied ? <CheckSmallIcon className="size-3.5" /> : <CopyPathIcon className="size-3.5" />}
        </HintButton>
        {confirmDelete ? (
          <button type="button" className="ms-icon-btn" data-danger="" data-goat-view-enter="" data-media-action="delete-confirm" onClick={() => actions.onDelete(item)} onBlur={() => setConfirmDelete(false)}>
            <TrashIcon className="size-3.5" />
            <span>{t("mediaGen.action.deleteConfirm")}</span>
          </button>
        ) : (
          <HintButton type="button" className="ms-icon-btn" data-danger="" data-media-action="delete" aria-label={t("mediaGen.action.delete")} hint={t("mediaGen.action.delete")} onClick={() => setConfirmDelete(true)}>
            <TrashIcon className="size-3.5" />
          </HintButton>
        )}
        </div>
      </div>

      {item.prompt ? (
        <div className="ms-stack">
          <p className="ms-ins-prompt" data-expanded={expanded ? "" : undefined} data-media-prompt="">
            {item.prompt}
          </p>
          {longPrompt ? (
            <button type="button" className="ms-ins-more" onClick={() => setExpanded((v) => !v)}>
              {expanded ? t("mediaGen.prompt.less") : t("mediaGen.prompt.more")}
            </button>
          ) : null}
        </div>
      ) : null}

      <div className="ms-ins-divider" />

      <dl className="ms-ins-meta">
        <dt>{t("mediaGen.meta.model")}</dt>
        <dd>{formatFriendlyMediaModelLabel(item.provider, item.model, caps.data)}</dd>
        {item.aspectRatio ? (
          <>
            <dt>{t("mediaGen.meta.ratio")}</dt>
            <dd>{formatMediaRatioLabel(item.aspectRatio, t)}</dd>
          </>
        ) : null}
        {size ? (
          <>
            <dt>{t("mediaGen.meta.size")}</dt>
            <dd>{size}</dd>
          </>
        ) : null}
        {duration ? (
          <>
            <dt>{t("mediaGen.meta.length")}</dt>
            <dd>{duration}</dd>
          </>
        ) : null}
        <dt>{t("mediaGen.meta.created")}</dt>
        <dd>{created}</dd>
      </dl>
    </div>
  );
}
