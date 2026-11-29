// Seam (P3-R): replaces v1 apps/web/src/components/files/pdf/usePdfViewState.ts @916b5ccc1b2 for the lifted
// BrowserDocumentFrame (html-render rows), which only needs the type. The PDF viewer is P3-F's (Files tab).
export interface PdfViewState {
  anchor: { page: number; fraction: number };
  zoom: unknown;
  left: number;
}

export interface PdfReadingPosition {
  view: PdfViewState;
  onViewChange: (view: PdfViewState) => void;
}
