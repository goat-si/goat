import * as Schema from "effect/Schema";

export type PreviewFailureCode =
  | "document-unavailable"
  | "document-too-large"
  | "read-failed"
  | "parse-failed"
  | "password-required"
  | "password-incorrect"
  | "encryption-unsupported"
  | "zip-unreadable"
  | "zip-directory-damaged"
  | "zip64-unsupported"
  | "zip64-damaged"
  | "archive-too-many-entries"
  | "archive-path-too-long"
  | "archive-expanded-too-large"
  | "office-xml-declarations"
  | "office-xml-nesting"
  | "office-too-large-expanded"
  | "office-invalid"
  | "office-too-many-entries"
  | "office-not-open-xml"
  | "office-timeout"
  | "office-engine-stopped"
  | "office-engine-unreadable"
  | "hangul-damaged"
  | "hangul-invalid"
  | "hangul-protected"
  | "word-xml-nesting"
  | "word-section-markup"
  | "word-limited-section-markup"
  | "word-no-body"
  | "word-limited-aliased-part"
  | "word-limited-relationship"
  | "word-limited-xml-nesting"
  | "word-limited-archive-paths"
  | "word-limited-auxiliary-markup"
  | "word-limited-expanded-markup"
  | "word-fonts-unprepared"
  | "word-no-pages"
  | "word-too-many-pages"
  | "workbook-cell-coordinates"
  | "workbook-dimensions"
  | "workbook-xml-nesting"
  | "workbook-structure"
  | "workbook-row-coordinates"
  | "workbook-too-many-rows"
  | "workbook-inconsistent-rows"
  | "workbook-too-many-cells"
  | "workbook-cell-metadata"
  | "workbook-no-data"
  | "workbook-duplicate-styles"
  | "workbook-sheet-count"
  | "workbook-missing-sheet"
  | "workbook-no-visible-sheets"
  | "presentation-no-worker-fonts"
  | "presentation-slide-count"
  | "presentation-no-canvas"
  | "office-image-too-large"
  | "office-pack-damaged"
  | "office-viewer-load-failed"
  | "office-viewer-unreadable";

/** A preview failure that crosses a worker boundary: a code the window translates, or library text. */
export type PreviewFailure = {
  readonly message: string;
  readonly code?: PreviewFailureCode;
  readonly sizeBytes?: number | undefined;
};

/** Thrown where catalogs are not loaded (workers); the window renders via `previewFailureText`. */
export class PreviewError extends Schema.TaggedError<PreviewError>()("PreviewError", {
  code: Schema.declare((value: unknown): value is PreviewFailureCode => typeof value === "string"),
  sizeBytes: Schema.optional(Schema.Number),
}) {}

export const isPreviewError = Schema.is(PreviewError);

export function previewDownloadFailure(cause: unknown): PreviewError | null {
  return isPreviewError(cause) && cause.code === "document-too-large" ? cause : null;
}

export function previewFailure(cause: unknown, fallback: PreviewFailureCode): PreviewFailure {
  if (isPreviewError(cause))
    return { code: cause.code, message: cause.code, sizeBytes: cause.sizeBytes };
  if (cause instanceof Error) return { message: cause.message };
  return { code: fallback, message: fallback };
}
