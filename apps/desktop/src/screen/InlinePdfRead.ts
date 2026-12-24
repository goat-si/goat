// Inline PDF support for tab.read() and tab.fetch(): PDF detection (content type, URL, magic bytes), text extraction
// through PdfText.ts before any masking (so text hidden in compressed or CID-encoded streams is masked and admitted
// like any other page text), and the structured fallback an agent reads when a PDF gives no text.
import { extractPdfText, pdfTextNote, type PdfTextStatus } from "./PdfText.ts";

export function isPdfContentType(contentType: string | undefined): boolean {
  return typeof contentType === "string" && /^application\/(?:x-)?pdf(?:\s*;|$)/i.test(contentType.trim());
}

/** A path that ends in .pdf, or a document id behind a /pdf/ segment (/pdf/2401.01234v2). */
const PDF_PATH = /(?:\.pdf|\/pdf\/[^/]+\/?)$/i;

export function isLikelyPdfUrl(url: string | undefined): boolean {
  if (!url) return false;
  try {
    return PDF_PATH.test(new URL(url).pathname);
  } catch {
    return PDF_PATH.test(url.split(/[?#]/, 1)[0] ?? "");
  }
}

/** A body that starts like a PDF file (a few bytes of junk or a BOM may come first). */
export function looksLikePdfBody(body: string): boolean {
  return body.slice(0, 1024).includes("%PDF-");
}

/** What tab.fetch() and tab.read() say about a PDF next to its text. */
export interface PdfFetchInfo {
  readonly status: PdfTextStatus;
  readonly pages: number;
  readonly note?: string;
}

/**
 * Turns a fetched body into what an agent reads. A PDF (by content type or by its bytes) becomes its extracted text,
 * never the raw file, with its status, page count and a note when no (or only part of the) text came out. Runs
 * before DeliverySession masking and admission, so the extracted text is masked like any other page text.
 */
export function preparePdfFetchText(
  contentType: string,
  rawText: string,
  byteLength?: number,
  bodyTruncated?: boolean,
): { readonly text: string; readonly pdf?: PdfFetchInfo; readonly byteLength?: number; readonly truncated?: boolean } {
  if (!isPdfContentType(contentType) && !looksLikePdfBody(rawText)) {
    return { text: rawText, ...(byteLength !== undefined ? { byteLength } : {}) };
  }
  const result = extractPdfText(Buffer.from(rawText, "latin1"), { inputTruncated: bodyTruncated === true });
  const note = pdfTextNote(result);
  return {
    text: result.status === "text" ? result.text : "",
    pdf: { status: result.status, pages: result.pages, ...(note !== null ? { note } : {}) },
    byteLength: byteLength ?? Buffer.byteLength(rawText, "latin1"),
    ...(result.truncated ? { truncated: true } : {}),
  };
}

/** Structured PDF metadata, the reason no text came out, and what to do instead. */
export function formatInlinePdfFallback(input: {
  readonly url: string;
  readonly title: string;
  readonly format: "markdown" | "text";
  readonly byteSize?: number;
  readonly truncated?: boolean;
  readonly note?: string;
}): string {
  const titleLine = input.title.trim() || "Inline PDF Document";
  const sizeLine =
    typeof input.byteSize === "number" && Number.isFinite(input.byteSize) && input.byteSize > 0
      ? input.byteSize + " bytes" + (input.truncated ? " (truncated preview)" : "")
      : "unknown size";
  const fetchHint = input.url ? "tab.fetch(" + JSON.stringify(input.url) + ")" : "tab.fetch(url)";
  const reason = input.note ?? "Chromium renders inline PDFs inside an embedded viewer whose text layer is not exposed in DOM/AX.";
  if (input.format === "text") {
    return [
      "Inline PDF document: " + titleLine,
      "Content-Type: application/pdf",
      "Size: " + sizeLine,
      ...(input.url ? ["URL: " + input.url] : []),
      reason + " " + fetchHint + " reads the same PDF response; tab.screenshot() shows its pages.",
    ].join("\n");
  }
  return [
    "# " + titleLine,
    "",
    "- **Content-Type**: \u0060application/pdf\u0060",
    "- **Size**: " + sizeLine,
    ...(input.url ? ["- **URL**: " + input.url] : []),
    "",
    reason + " \u0060" + fetchHint + "\u0060 reads the same PDF response; \u0060tab.screenshot()\u0060 shows its pages.",
  ].join("\n");
}

