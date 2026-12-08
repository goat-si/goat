import { webT, useWebT } from "../../../../i18n/index";
// S2-15: Browser element picker & page annotation composer chips and legacy send serialization.
// Mirrors threadReviewComments.tsx: annotations live per thread in composerDraftStore, render as
// removable chips above the active composer (with sanitized cropped screenshot thumbnails), and
// serialize into <preview_annotation> blocks when sent to the thread.
import { scopeThreadRef } from "@goat/client-runtime/environment";
import { ThreadId, type PreviewAnnotationPayload, type ScopedThreadRef } from "@goat/contracts";

import {
  previewAnnotationContextLabel,
  previewAnnotationContextRecord,
} from "../../../lib/composerContextRecords";
import { upgradeLegacyContextMessage } from "../../../../../../../packages/v1/shared/src/composerContextLegacy";
import { serializeLegacyContextMessage } from "../../../../../../../packages/v1/shared/src/composerContextLegacySend";
import { useComposerDraftStore } from "../../composerDraftStore";
import { GOAT2_ENVIRONMENT_ID } from "../environment";

const NO_ANNOTATIONS: ReadonlyArray<PreviewAnnotationPayload> = [];
const SAFE_SCREENSHOT_DATA_URL_RE = /^data:image\/(?:png|jpeg);base64,[A-Za-z0-9+/=]+$/u;
const EXCERPT_MAX_CHARS = 48;

/** Returns a safe raster image data URL (PNG or JPEG base64 only), else null. */
export function sanitizeAnnotationThumbnailUrl(dataUrl: string | null | undefined): string | null {
  if (typeof dataUrl !== "string") return null;
  const trimmed = dataUrl.trim();
  return SAFE_SCREENSHOT_DATA_URL_RE.test(trimmed) ? trimmed : null;
}

/** The composer draft target under which a thread's preview annotations are stored. */
export function threadAnnotationTarget(threadId: string): ScopedThreadRef {
  return scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId));
}

/** The thread's pending preview annotations in capture order (stable array until changed). */
export function useThreadPreviewAnnotations(
  threadId: string | null,
): ReadonlyArray<PreviewAnnotationPayload> {
  return useComposerDraftStore((store) =>
    threadId === null
      ? NO_ANNOTATIONS
      : (store.getComposerDraft(threadAnnotationTarget(threadId))?.previewAnnotations ??
        NO_ANNOTATIONS),
  );
}

/** Saves (or updates by id) a captured preview annotation on the thread's composer draft. */
export function addThreadPreviewAnnotation(
  threadId: string,
  annotation: PreviewAnnotationPayload,
): void {
  useComposerDraftStore
    .getState()
    .addPreviewAnnotation(threadAnnotationTarget(threadId), annotation);
}

/** Removes annotations that were sent with a message (annotations captured meanwhile stay). */
export function removeThreadPreviewAnnotations(
  threadId: string,
  annotationIds: ReadonlyArray<string>,
): void {
  const store = useComposerDraftStore.getState();
  const target = threadAnnotationTarget(threadId);
  for (const id of annotationIds) store.removePreviewAnnotation(target, id);
}

function clampLabel(value: string, max: number): string {
  if (value.length <= max) return value;
  return `${value.slice(0, Math.max(0, max - 1)).trimEnd()}…`;
}

/** Primary chip label: element selector/tag when no comment, or previewAnnotationContextLabel. */
export function previewAnnotationChipLabel(annotation: PreviewAnnotationPayload): string {
  const firstElement = annotation.elements[0]?.element;
  if (annotation.comment.trim().length > 0) {
    return previewAnnotationContextLabel(annotation);
  }
  if (firstElement) {
    const selector = firstElement.selector?.trim();
    if (selector) return clampLabel(selector, EXCERPT_MAX_CHARS);
    const tag = firstElement.tagName.trim();
    if (tag) return `<${tag}>`;
  }
  return previewAnnotationContextLabel(annotation);
}

function previewAnnotationElementSubtitle(annotation: PreviewAnnotationPayload): string | null {
  if (annotation.comment.trim().length === 0) return null;
  const firstElement = annotation.elements[0]?.element;
  if (!firstElement) return null;
  const raw = firstElement.selector?.trim() || (firstElement.tagName ? `<${firstElement.tagName}>` : "");
  return raw ? clampLabel(raw, 32) : null;
}

/** Appends serialized <preview_annotation> blocks after the typed message text. */
export function messageWithPreviewAnnotations(
  text: string,
  annotations: ReadonlyArray<PreviewAnnotationPayload>,
): string {
  if (annotations.length === 0) return text;
  return serializeLegacyContextMessage({
    text,
    records: annotations.map((annotation) => previewAnnotationContextRecord(annotation)),
  });
}

/** Splits a message into typed text and trailing <preview_annotation> blocks. */
export function splitPreviewAnnotations(message: string): {
  readonly text: string;
  readonly blocks: string;
  readonly count: number;
} {
  const count = upgradeLegacyContextMessage(message).records.filter(
    (record) => record.kind === "preview-annotation",
  ).length;
  const start =
    count === 0
      ? -1
      : message.startsWith("<preview_annotation>")
        ? 0
        : message.indexOf("\n\n<preview_annotation>");
  if (start < 0) return { text: message, blocks: "", count: 0 };
  return {
    text: message.slice(0, start).trimEnd(),
    blocks: message.slice(start).replace(/^\n+/u, ""),
    count,
  };
}

/** Rejoins typed text with preserved <preview_annotation> blocks after editing a queued message. */
export function joinPreviewAnnotations(text: string, blocks: string): string {
  if (blocks === "") return text;
  return text.trim() === "" ? blocks : `${text.trimEnd()}\n\n${blocks}`;
}

/** Compact queue/outbox summary for messages carrying preview annotations. */
export function previewAnnotationsSummary(message: string): string {
  const { text, count } = splitPreviewAnnotations(message);
  if (count === 0) return message;
  const label = webT(count === 1 ? "browser.annotationOne" : "browser.annotationOther", { count });
  return text === "" ? label : webT("changes.commentSummary", { text, comments: label });
}

/** Removable preview annotation chips rendered above the thread composer input. */
export function PreviewAnnotationChips({
  threadId,
  annotations,
}: {
  readonly threadId: string;
  readonly annotations: ReadonlyArray<PreviewAnnotationPayload>;
}) {
  const t = useWebT();
  if (annotations.length === 0) return null;
  return (
    <div
      data-preview-annotation-chips=""
      className="mb-2 flex flex-wrap gap-1.5"
      aria-label={t("browser.annotationsToSend")}
    >
      {annotations.map((annotation) => {
        const label = previewAnnotationChipLabel(annotation);
        const subtitle = previewAnnotationElementSubtitle(annotation);
        const thumbnail = sanitizeAnnotationThumbnailUrl(annotation.screenshot?.dataUrl);
        return (
          <span
            key={annotation.id}
            data-preview-annotation-chip={annotation.id}
            className="inline-flex max-w-72 items-center gap-1.5 rounded-md border border-border bg-muted/40 py-0.5 ps-1.5 pe-1 text-xs text-foreground"
          >
            {thumbnail ? (
              <img
                src={thumbnail}
                alt=""
                data-preview-annotation-thumb={annotation.id}
                className="size-5 shrink-0 rounded-xs border border-border/60 object-cover"
              />
            ) : null}
            <span className="flex min-w-0 items-center gap-1">
              {subtitle ? (
                <span className="shrink-0 font-mono text-xs text-muted-foreground">
                  {subtitle}
                </span>
              ) : null}
              <span className="truncate">{label}</span>
            </span>
            <button
              type="button"
              aria-label={t("browser.removeAnnotation", { label })}
              className="inline-flex size-4 shrink-0 items-center justify-center rounded text-muted-foreground hover:bg-muted hover:text-foreground"
              onClick={() =>
                useComposerDraftStore
                  .getState()
                  .removePreviewAnnotation(threadAnnotationTarget(threadId), annotation.id)
              }
            >
              ×
            </button>
          </span>
        );
      })}
    </div>
  );
}
