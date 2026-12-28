import "~/i18n/groups/office";
import { webT } from "~/timeline/webI18n";
import { isPreviewError, type PreviewFailure, type PreviewFailureCode } from "./previewFailure";

const PREVIEW_FAILURE_KEYS = {
  "document-unavailable": "office.error.documentUnavailable",
  "document-too-large": "office.error.documentTooLarge",
  "read-failed": "office.error.readFailed",
  "parse-failed": "office.error.parseFailed",
  "password-required": "office.error.passwordRequired",
  "password-incorrect": "office.error.passwordIncorrect",
  "encryption-unsupported": "office.error.encryptionUnsupported",
  "zip-unreadable": "office.error.zipUnreadable",
  "zip-directory-damaged": "office.error.zipDirectoryDamaged",
  "zip64-unsupported": "office.error.zip64Unsupported",
  "zip64-damaged": "office.error.zip64Damaged",
  "archive-too-many-entries": "office.error.archiveTooManyEntries",
  "archive-path-too-long": "office.error.archivePathTooLong",
  "archive-expanded-too-large": "office.error.archiveExpandedTooLarge",
  "office-xml-declarations": "office.error.xmlDeclarations",
  "office-xml-nesting": "office.error.xmlNesting",
  "office-too-large-expanded": "office.error.tooLargeExpanded",
  "office-invalid": "office.error.invalid",
  "office-too-many-entries": "office.error.tooManyEntries",
  "office-not-open-xml": "office.error.notOpenXml",
  "office-timeout": "office.error.timeout",
  "office-engine-stopped": "office.error.engineStopped",
  "office-engine-unreadable": "office.error.engineUnreadable",
  "hangul-damaged": "office.notice.damaged",
  "hangul-invalid": "office.error.hangulInvalid",
  "hangul-protected": "office.error.hangulProtected",
  "word-xml-nesting": "office.error.wordXmlNesting",
  "word-section-markup": "office.error.wordSectionMarkup",
  "word-limited-section-markup": "office.error.wordLimitedSectionMarkup",
  "word-no-body": "office.error.wordNoBody",
  "word-limited-aliased-part": "office.error.wordLimitedAliasedPart",
  "word-limited-relationship": "office.error.wordLimitedRelationship",
  "word-limited-xml-nesting": "office.error.wordLimitedXmlNesting",
  "word-limited-archive-paths": "office.error.wordLimitedArchivePaths",
  "word-limited-auxiliary-markup": "office.error.wordLimitedAuxiliaryMarkup",
  "word-limited-expanded-markup": "office.error.wordLimitedExpandedMarkup",
  "word-fonts-unprepared": "office.error.wordFontsUnprepared",
  "word-no-pages": "office.error.wordNoPages",
  "word-too-many-pages": "office.error.wordTooManyPages",
  "workbook-cell-coordinates": "office.error.workbookCellCoordinates",
  "workbook-dimensions": "office.error.workbookDimensions",
  "workbook-xml-nesting": "office.error.workbookXmlNesting",
  "workbook-structure": "office.error.workbookStructure",
  "workbook-row-coordinates": "office.error.workbookRowCoordinates",
  "workbook-too-many-rows": "office.error.workbookTooManyRows",
  "workbook-inconsistent-rows": "office.error.workbookInconsistentRows",
  "workbook-too-many-cells": "office.error.workbookTooManyCells",
  "workbook-cell-metadata": "office.error.workbookCellMetadata",
  "workbook-no-data": "office.error.workbookNoData",
  "workbook-duplicate-styles": "office.error.workbookDuplicateStyles",
  "workbook-sheet-count": "office.error.workbookSheetCount",
  "workbook-missing-sheet": "office.error.workbookMissingSheet",
  "workbook-no-visible-sheets": "office.error.workbookNoVisibleSheets",
  "presentation-no-worker-fonts": "office.error.presentationNoWorkerFonts",
  "presentation-slide-count": "office.error.presentationSlideCount",
  "presentation-no-canvas": "office.error.presentationNoCanvas",
  "office-image-too-large": "office.error.imageTooLarge",
  "office-viewer-load-failed": "office.error.viewerLoadFailed",
  "office-viewer-unreadable": "office.error.viewerUnreadable",
  "office-pack-damaged": "office.pack.error.damaged",
} as const satisfies Record<PreviewFailureCode, Parameters<typeof webT>[0]>;

export function previewFailureText(failure: PreviewFailure): string {
  return failure.code ? webT(PREVIEW_FAILURE_KEYS[failure.code]) : failure.message;
}

export function previewErrorText(cause: unknown, fallback: string): string {
  if (isPreviewError(cause)) return webT(PREVIEW_FAILURE_KEYS[cause.code]);
  if (cause instanceof Error && cause.message.trim().length > 0) return cause.message;
  return fallback;
}
