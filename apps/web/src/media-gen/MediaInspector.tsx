// Media Studio: one item's actions and facts. The lightbox's side column and the chat's right-panel tab both render it,
// so Save, Download, Edit, Reuse, Use as reference, Copy prompt and Delete behave the same everywhere.
import { useState, type ReactNode } from "react";
import {
  mediaStudioExpectedOutput,
  type MediaLibraryItem,
  type MediaStudioMode,
} from "@goat2/client";
import { isHostedWeb } from "../hosted/hostedHttp.ts";
import { useWebLocale, useWebT } from "../i18n/index.ts";
import { formatBytes } from "../lib/formatBytes.ts";
import { useMediaCapabilities } from "./capabilitiesStore.ts";
import { formatFriendlyMediaModelLabel, formatMediaRatioLabel, formatMediaSizeLabel, mediaFormatLabel, mediaQualityLabel } from "./displayFormat.ts";
import { CheckSmallIcon, CopyPathIcon, DownloadIcon, EditPencilIcon, ReferenceIcon, RerollIcon, StarIcon, TrashIcon } from "./icons.tsx";
import { HintButton } from "./HintButton.tsx";
import { uiDateTimeFormat } from "../uiDateTime.ts";
import { formatMediaLengthLabel, formatMediaResolutionText, parseMediaPixelSize } from "./mediaLabels.ts";
import { downloadMediaItemFile, exceedsHostedMediaLimit } from "./useMediaFileSrcCache.ts";

/** Delivered shape is "clearly different" from the requested one past this relative gap. */
const SHAPE_DIFF_THRESHOLD = 0.08;
/** Delivered long edge is "clearly different" from the expected one past this relative gap. */
const RESOLUTION_DIFF_THRESHOLD = 0.1;
/** A delivered shape takes a standard ratio's name when it is within this relative gap of it. */
const STANDARD_RATIO_TOLERANCE = 0.03;
const STANDARD_RATIOS: ReadonlyArray<readonly [string, number]> = [
  ["1:1", 1], ["4:5", 4 / 5], ["5:4", 5 / 4], ["3:4", 3 / 4], ["4:3", 4 / 3],
  ["2:3", 2 / 3], ["3:2", 3 / 2], ["9:16", 9 / 16], ["16:9", 16 / 9], ["21:9", 21 / 9],
];

function parseRatio(ratio: string | null | undefined): number | null {
  const match = /^\s*(\d+(?:\.\d+)?)\s*:\s*(\d+(?:\.\d+)?)\s*$/.exec(ratio ?? "");
  if (!match) return null;
  const w = Number(match[1]);
  const h = Number(match[2]);
  return w > 0 && h > 0 ? w / h : null;
}

function greatestCommonDivisor(a: number, b: number): number {
  return b === 0 ? a : greatestCommonDivisor(b, a % b);
}

function deliveredRatioLabel(width: number, height: number): string {
  const ratio = width / height;
  let best: readonly [string, number] | null = null;
  for (const entry of STANDARD_RATIOS) {
    const gap = Math.abs(ratio / entry[1] - 1);
    if (gap <= STANDARD_RATIO_TOLERANCE && (best === null || gap < best[1])) best = [entry[0], gap];
  }
  if (best) return best[0];
  const divisor = greatestCommonDivisor(width, height);
  return `${width / divisor}:${height / divisor}`;
}

function sameText(a: string | null | undefined, b: string | null | undefined): boolean {
  return typeof a === "string" && typeof b === "string" && a.trim().toLowerCase() === b.trim().toLowerCase();
}

function samePixelSize(value: string, width: number, height: number): boolean {
  const match = /^\s*(\d+)\s*[x×]\s*(\d+)\s*$/i.exec(value);
  return match !== null && Number(match[1]) === width && Number(match[2]) === height;
}

function itemStudioMode(item: MediaLibraryItem): MediaStudioMode {
  if (item.kind === "video") return "video";
  return item.operation === "edit_image" ? "edit" : "image";
}

function normalizeFormat(format: string): string {
  const lower = format.trim().toLowerCase();
  return lower === "jpg" ? "jpeg" : lower;
}

/** "image/svg+xml" reads "svg", "image/jpeg" reads "jpeg". */
function mimeSubtype(mimeType: string): string {
  const subtype = mimeType.split(";")[0]?.split("/")[1] ?? "";
  return normalizeFormat(subtype.split("+")[0] ?? "");
}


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
  const [copiedLocation, setCopiedLocation] = useState(false);
  const [downloading, setDownloading] = useState(false);
  const [downloadFailed, setDownloadFailed] = useState(false);
  const [expanded, setExpanded] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const pixels = item.width && item.height && item.width > 0 && item.height > 0 ? formatMediaSizeLabel(item.width, item.height, false, t) : "";
  const duration = formatMediaLengthLabel(item.durationMs, t);
  const created = uiDateTimeFormat({ dateStyle: "medium", timeStyle: "short" }, locale).format(item.createdAtMs);
  const longPrompt = item.prompt.length > 280 || item.prompt.split("\n").length > 6;
  const tooLargeForWeb = isHostedWeb() && exceedsHostedMediaLimit(item);

  const capModel = caps.data?.models.find((m) => m.provider === item.provider && m.modelId === item.model) ?? null;
  const width = item.width ?? 0;
  const height = item.height ?? 0;
  const hasPixels = pixels !== "" && width > 0 && height > 0;
  // Older items (and older hosts) recorded no request facts: without a recorded resolution there is nothing reliable to
  // compare against, so no "requested" note shows at all.
  const resolution = item.resolution?.trim() || null;
  const requestRecorded = resolution !== null;

  // Shape: the requested ratio against the delivered pixels.
  const requestedRatio = parseRatio(item.aspectRatio);
  const shapeDiffers =
    requestRecorded && hasPixels && requestedRatio !== null && Math.abs(width / height / requestedRatio - 1) > SHAPE_DIFF_THRESHOLD;
  const ratioText = shapeDiffers
    ? t("mediaGen.meta.requested", { delivered: deliveredRatioLabel(width, height), requested: (item.aspectRatio ?? "").trim() })
    : formatMediaRatioLabel(item.aspectRatio, t);

  // Resolution: what the recorded request produces on this model (the Studio's own size line), compared only when the
  // model documents an exact size for that very tier or pixel size. Approximate sizes and "the model decides" stay quiet.
  const expected = resolution
    ? mediaStudioExpectedOutput(
        {
          aspectRatio: item.aspectRatio ?? null,
          resolution,
          quality: item.quality ?? null,
          outputFormat: item.outputFormat ?? null,
          transparentBackground: item.transparentBackground === true,
          durationSeconds: null,
          mode: itemStudioMode(item),
        },
        capModel,
      )
    : null;
  const expectedWidth = expected?.width ?? 0;
  const expectedHeight = expected?.height ?? 0;
  // The helper falls back to the model's default tier when the recorded one is gone; that size says nothing about this item.
  const expectedForRecorded =
    resolution !== null && (sameText(expected?.tier, resolution) || samePixelSize(resolution, expectedWidth, expectedHeight));
  const expectedEdge = Math.max(expectedWidth, expectedHeight);
  const resolutionDiffers =
    expected !== null &&
    expectedForRecorded &&
    !expected.approximate &&
    expectedWidth > 0 &&
    expectedHeight > 0 &&
    hasPixels &&
    Math.abs(Math.max(width, height) / expectedEdge - 1) > RESOLUTION_DIFF_THRESHOLD;
  // A recorded pixel size ("1536x1024", OpenAI) says what the Pixels row already says: it folds into that row, which
  // names the request only when the result clearly differs. Tiers ("2K") keep their own Resolution row.
  const resolutionAsPixels = resolution !== null && hasPixels && parseMediaPixelSize(resolution) !== null;
  const pixelsDiffer = resolutionAsPixels && resolutionDiffers;
  const pixelsText =
    pixelsDiffer && resolution ? t("mediaGen.meta.requested", { delivered: pixels, requested: formatMediaResolutionText(resolution, t) }) : pixels;
  const resolutionText = resolutionAsPixels || resolution === null
    ? null
    : resolutionDiffers
      ? t("mediaGen.meta.requested", { delivered: pixels, requested: resolution })
      : formatMediaResolutionText(resolution, t);

  const recordedQuality = item.quality?.trim() ?? "";
  const quality = recordedQuality ? mediaQualityLabel(recordedQuality, t) : null;

  // Format: the recorded request, else the delivered file's type.
  const deliveredFormat = mimeSubtype(item.mimeType);
  const recordedFormat = item.outputFormat?.trim() ?? "";
  const requestedFormat = recordedFormat ? normalizeFormat(recordedFormat) : null;
  const formatDiffers = requestRecorded && requestedFormat !== null && deliveredFormat !== "" && requestedFormat !== deliveredFormat;
  const formatText = formatDiffers
    ? t("mediaGen.meta.requested", { delivered: mediaFormatLabel(deliveredFormat), requested: mediaFormatLabel(requestedFormat ?? "") })
    : mediaFormatLabel(requestedFormat ?? deliveredFormat);

  const fileSize = item.sizeBytes > 0 ? formatBytes(item.sizeBytes) : null;

  async function handleDownload() {
    setDownloading(true);
    setDownloadFailed(false);
    try {
      await downloadMediaItemFile(item);
    } catch {
      setDownloadFailed(true);
    }
    setDownloading(false);
  }

  async function handleCopyLocation() {
    try {
      await navigator.clipboard.writeText(item.inputPath);
      setCopiedLocation(true);
      window.setTimeout(() => setCopiedLocation(false), 1600);
    } catch {
      setCopiedLocation(false);
    }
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
        {tooLargeForWeb ? (
          <button
            type="button"
            className="ms-icon-btn"
            data-primary=""
            data-media-action="copy-location"
            onClick={() => void handleCopyLocation()}
          >
            {copiedLocation ? <CheckSmallIcon className="size-3.5" /> : <CopyPathIcon className="size-3.5" />}
            <span>{t("mediaGen.action.copyLocation")}</span>
          </button>
        ) : (
          <button type="button" className="ms-icon-btn" data-primary="" data-media-action="download" disabled={downloading} onClick={() => void handleDownload()}>
            <DownloadIcon className="size-3.5" />
            <span>{downloadFailed ? t("mediaGen.action.retry") : t("mediaGen.action.download")}</span>
          </button>
        )}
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
          <button type="button" className="ms-ins-copy" data-media-action="copy" data-copied={copied ? "" : undefined} onClick={() => void handleCopy()}>
            {copied ? <CheckSmallIcon className="size-3.5" /> : <CopyPathIcon className="size-3.5" />}
            <span>{t("mediaGen.action.copyPrompt")}</span>
          </button>
        </div>
      ) : null}

      <div className="ms-ins-divider" />

      <dl className="ms-ins-meta">
        <dt>{t("mediaGen.meta.model")}</dt>
        <dd data-media-meta="model">{formatFriendlyMediaModelLabel(item.provider, item.model, caps.data)}</dd>
        {item.aspectRatio ? (
          <>
            <dt>{t("mediaGen.meta.ratio")}</dt>
            <dd data-media-meta="ratio" data-media-requested={shapeDiffers ? "" : undefined}>{ratioText}</dd>
          </>
        ) : null}
        {pixels ? (
          <>
            <dt>{t("mediaGen.meta.pixels")}</dt>
            <dd data-media-meta="pixels" data-media-requested={pixelsDiffer ? "" : undefined}>{pixelsText}</dd>
          </>
        ) : null}
        {resolutionText ? (
          <>
            <dt>{t("mediaGen.meta.resolution")}</dt>
            <dd data-media-meta="resolution" data-media-requested={resolutionDiffers ? "" : undefined}>{resolutionText}</dd>
          </>
        ) : null}
        {quality ? (
          <>
            <dt>{t("mediaGen.meta.quality")}</dt>
            <dd data-media-meta="quality">{quality}</dd>
          </>
        ) : null}
        {formatText ? (
          <>
            <dt>{t("mediaGen.meta.format")}</dt>
            <dd data-media-meta="format" data-media-requested={formatDiffers ? "" : undefined}>{formatText}</dd>
          </>
        ) : null}
        {item.transparentBackground === true ? (
          <>
            <dt>{t("mediaGen.meta.background")}</dt>
            <dd data-media-meta="background">{t("mediaGen.meta.transparent")}</dd>
          </>
        ) : null}
        {fileSize ? (
          <>
            <dt>{t("mediaGen.meta.fileSize")}</dt>
            <dd data-media-meta="file-size">{fileSize}</dd>
          </>
        ) : null}
        {duration ? (
          <>
            <dt>{t("mediaGen.meta.length")}</dt>
            <dd data-media-meta="length">{duration}</dd>
          </>
        ) : null}
        <dt>{t("mediaGen.meta.created")}</dt>
        <dd data-media-meta="created">{created}</dd>
      </dl>
    </div>
  );
}
