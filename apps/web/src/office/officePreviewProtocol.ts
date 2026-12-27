import type { ScopedThreadRef } from "@goat2/contracts";
import type { PreviewFailure } from "./previewFailure";
import type { PreviewPassword, PreviewUnlock } from "./previewUnlock";

export type OpenXmlKind = "docx" | "xlsx" | "pptx";
export type HangulKind = "hwp" | "hwpx";
/** Every document the viewer opens. */
export type DocumentKind = OpenXmlKind | HangulKind;

export const isHangulKind = (kind: DocumentKind): kind is HangulKind => kind === "hwp" || kind === "hwpx";

export const OFFICE_PREVIEW_MAX_BYTES = 50 * 1024 * 1024;
export const OFFICE_PREVIEW_MAX_ROWS = 250_000;
export const OFFICE_PREVIEW_MAX_COLUMNS = 1024;

export interface OfficeFileSource {
  readonly src: string;
  readonly name: string;
  readonly sizeBytes?: number | undefined;
  readonly allowLargeFile: boolean;
  readonly threadRef?: ScopedThreadRef | undefined;
  readonly onLoadAnyway: () => void;
}

/** Workbook settings used by the preview worker. */
export type WorkbookView = {
  /** The default cell style's widest digit, in CSS pixels. */
  readonly digitWidth: number;
  /** The theme's heading and body fonts, which chart text names as `+mj-lt` and `+mn-lt`. */
  readonly themeFonts: { readonly major: string; readonly minor: string };
};

export type OfficeWorkerRequest =
  | PreviewUnlock
  | { readonly type: "open"; readonly kind: DocumentKind; readonly bytes: ArrayBuffer };

export type OfficeWorkerResult =
  | PreviewPassword
  | ({ readonly type: "error" } & PreviewFailure)
  | {
      readonly type: DocumentKind;
      readonly bytes: ArrayBuffer;
      readonly truncated: boolean;
      /** For a workbook; undefined for other files. */
      readonly view: WorkbookView | undefined;
    };
