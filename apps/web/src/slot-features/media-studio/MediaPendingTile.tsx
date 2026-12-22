// Media Studio gallery: a generation in flight (a skeleton in its requested shape, elapsed time, model and options,
// Cancel) or one that failed (its cause in one plain sentence, the provider's own redacted words behind Details, Retry
// and Dismiss). Cards appear only after Generate, so this module loads apart from the gallery: MediaGallery preloads
// it when the prompt is focused or a job is listed, and shows a same-shape placeholder until it is here.
import { useEffect, useState } from "react";
import { classifyMediaGenerationError, mediaAspect, type MediaPendingJob } from "@goat2/client";
import { toastManager } from "../../components/ui/toast";
import { useWebT } from "../../i18n/index.ts";
import { useMediaCapabilities } from "../../media-gen/capabilitiesStore.ts";
import { AlertSmallIcon, CloseSmallIcon, RerollIcon } from "../../media-gen/icons.tsx";
import { HintButton, MediaRevealFrame } from "../../media-gen/HintButton.tsx";
import {
  formatMediaModelDisplayName,
  mediaErrorKindMessage,
  mediaQualityLabel,
  sanitizeMediaErrorMessage,
} from "../../media-gen/studio.ts";
import { formatMediaResolutionText, formatMediaSecondsLabel } from "../../media-gen/useMediaFileSrc.ts";
import { visibleInterval } from "../../lib/visibleInterval.ts";
import type { MediaGalleryActions } from "./MediaGallery.tsx";

// The provider's own words behind a failed card's Details are redacted before they show. The redaction rules load on the
// first open, so they stay out of the studio's first chunk (manifest chunkGzipMax); nothing shows unredacted meanwhile.
type Redact = (text: string) => string;
let redactor: Redact | null = null;
let redactorLoad: Promise<Redact> | null = null;
function loadRedactor(): Promise<Redact> {
  redactorLoad ??= import("@goat2/secret-redaction").then(
    (m) => (redactor = m.redactDiagnosticText),
    (error: unknown) => {
      redactorLoad = null;
      throw error;
    },
  );
  return redactorLoad;
}

function shortDetail(text: string): string {
  return text.length > 400 ? text.slice(0, 397) + "…" : text;
}

function FailedDetail({ error }: { readonly error: string }) {
  const t = useWebT();
  const [open, setOpen] = useState(false);
  const [redact, setRedact] = useState<Redact | null>(() => redactor);
  return (
    <details
      className="ms-failed-details"
      data-media-failed-detail=""
      onToggle={(event) => {
        const node = event.currentTarget;
        setOpen(node.open);
        if (!node.open || redact !== null) return;
        void loadRedactor().then(
          (fn) => setRedact(() => fn),
          () => {
            node.open = false;
            setOpen(false);
            toastManager.add({ type: "error", title: t("app.chunkLoadFailed") });
          },
        );
      }}
    >
      <summary>{t("mediaGen.pending.details")}</summary>
      <span>{open && redact !== null ? shortDetail(redact(error)) : ""}</span>
    </details>
  );
}

function useElapsedSeconds(startedAtMs: number, running: boolean): number {
  const [now, setNow] = useState(() => Date.now());
  // ratchet-allow react-effect-hooks -- a running generation's elapsed-time label ticks once a second.
  useEffect(() => {
    if (!running) return;
    // Ticks only while the page shows, and catches up at once when it shows again.
    return visibleInterval(() => setNow(Date.now()), 1000);
  }, [running]);
  return Math.max(0, Math.floor((now - startedAtMs) / 1000));
}

export function MediaPendingTile({
  job,
  actions,
  firstSeen,
  onSeen,
}: {
  readonly job: MediaPendingJob;
  readonly actions: Pick<MediaGalleryActions, "onCancel" | "onRetry" | "onDismiss">;
  /** Whether this card has not been shown before (entrance motion plays once, never on a column reflow). */
  readonly firstSeen: boolean;
  readonly onSeen: () => void;
}) {
  const t = useWebT();
  const [shouldEnter] = useState(firstSeen);
  const running = job.status === "running";
  const seconds = useElapsedSeconds(job.startedAtMs, running);
  const elapsed = formatMediaSecondsLabel(seconds, t);
  const caps = useMediaCapabilities();
  const aspect = String(mediaAspect(job.aspectRatio));
  // One quiet line of what was asked for: model, shape, resolution, quality.
  const args = job.request.args as { readonly provider?: string; readonly model?: string; readonly resolution?: string | null; readonly quality?: string | null };
  const modelName = formatMediaModelDisplayName(args.provider, args.model, caps.data);
  const quality = args.quality ? mediaQualityLabel(args.quality, t) : null;
  const resolution = args.resolution ? formatMediaResolutionText(args.resolution, t) : null;
  const optionsLine = [modelName, job.aspectRatio, resolution, quality].filter((part) => typeof part === "string" && part !== "").join(" · ");
  // A failed job says its cause in one plain sentence first; the provider's own words wait behind Details.
  const errorKind = running ? null : (job.errorKind ?? classifyMediaGenerationError(job.error));
  const failedSentence = running
    ? ""
    : errorKind
      ? mediaErrorKindMessage(errorKind, t)
      : sanitizeMediaErrorMessage(job.error, t("mediaGen.card.failed"), t);
  const rawError = running || !job.error ? "" : job.error.trim();
  const hasDetail = rawError !== "" && rawError !== failedSentence;

  return (
    <div
      ref={(node) => {
        if (node) onSeen();
      }}
      className="ms-tile-pending"
      data-media-pending={job.id}
      data-ms-enter={shouldEnter ? "" : undefined}
      data-failed={running ? undefined : ""}
      role="status"
      aria-label={running ? t("mediaGen.pending.running") : t("mediaGen.pending.failed")}
      style={{ aspectRatio: aspect }}
    >
      {running ? (
        <div className="ms-pending-bg" aria-hidden="true">
          <MediaRevealFrame phase="loading" className="ms-reveal-fill" style={{ aspectRatio: aspect }} />
        </div>
      ) : null}
      <div className="ms-tile-actions" data-corner="top">
        {running ? (
          <HintButton type="button" className="ms-chip-btn" data-media-action="cancel" aria-label={t("mediaGen.pending.cancel")} hint={t("mediaGen.pending.cancel")} onClick={() => actions.onCancel(job.id)}>
            <CloseSmallIcon className="size-3.5" />
          </HintButton>
        ) : (
          <>
            <button type="button" className="ms-chip-btn" data-media-action="retry" onClick={() => actions.onRetry(job.id)}>
              <RerollIcon className="size-3.5" />
              <span className="ms-chip-label">{t("mediaGen.action.retry")}</span>
            </button>
            <HintButton type="button" className="ms-chip-btn" data-media-action="dismiss" aria-label={t("mediaGen.pending.dismiss")} hint={t("mediaGen.pending.dismiss")} onClick={() => actions.onDismiss(job.id)}>
              <CloseSmallIcon className="size-3.5" />
            </HintButton>
          </>
        )}
      </div>
      <div className="ms-pending-meta">
        {running ? (
          <div className="ms-pending-head">
            <span className="ms-pending-status">{t("mediaGen.pending.running")}</span>
            <span className="ms-pending-time" data-media-elapsed="">{elapsed}</span>
          </div>
        ) : (
          <span className="ms-notice" style={{ color: "var(--fg-primary)" }}>
            <AlertSmallIcon className="size-3.5" />
            {t("mediaGen.pending.failed")}
          </span>
        )}
        {running ? (
          <>
            <span className="ms-pending-prompt">{job.prompt}</span>
            {optionsLine ? <span className="ms-pending-options" data-media-pending-options="">{optionsLine}</span> : null}
          </>
        ) : (
          <>
            <span className="ms-failed-text" data-media-failed-kind={errorKind ?? undefined}>{failedSentence}</span>
            {hasDetail ? <FailedDetail error={rawError} /> : null}
          </>
        )}
      </div>
    </div>
  );
}
