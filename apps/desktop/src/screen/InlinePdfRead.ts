// BT-K09: Zero-dependency inline PDF detection, bounded PDF text extraction (uncompressed & FlateDecode
// streams via Node built-in zlib), and structured fallback metadata + tab.fetch() guidance.
import { inflateRawSync, inflateSync } from "node:zlib";

const MAX_PDF_STREAMS = 128;
const MAX_INFLATED_STREAM_BYTES = 256 * 1024;
const MAX_EXTRACTED_CHARS = 128 * 1024;

export function isPdfContentType(contentType: string | undefined): boolean {
  return typeof contentType === "string" && /^application\/pdf(?:\s*;|$)/i.test(contentType.trim());
}

export function isLikelyPdfUrl(url: string | undefined): boolean {
  if (!url) return false;
  try {
    const parsed = new URL(url);
    return /\.pdf$/i.test(parsed.pathname);
  } catch {
    return /\.pdf(?:$|[?#])/i.test(url);
  }
}

function unescapePdfLiteral(raw: string): string {
  let out = "";
  for (let i = 0; i < raw.length; i += 1) {
    const ch = raw[i];
    if (ch !== "\\") {
      out += ch;
      continue;
    }
    const next = raw[i + 1];
    if (next === undefined) break;
    i += 1;
    if (next === "n") out += "\n";
    else if (next === "r") out += "\r";
    else if (next === "t") out += "\t";
    else if (next === "b") out += "\b";
    else if (next === "f") out += "\f";
    else if (next === "(" || next === ")" || next === "\\") out += next;
    else if (next === "\r" || next === "\n") {
      if (next === "\r" && raw[i + 1] === "\n") i += 1;
    } else if (next >= "0" && next <= "7") {
      let oct = next;
      for (let k = 0; k < 2 && i + 1 < raw.length; k += 1) {
        const d = raw[i + 1];
        if (d !== undefined && d >= "0" && d <= "7") {
          oct += d;
          i += 1;
        } else break;
      }
      const code = Number.parseInt(oct, 8);
      if (code >= 0x20 && code <= 0x7e) out += String.fromCharCode(code);
    } else {
      out += next;
    }
  }
  return out;
}

function decodePdfHexString(hex: string): string {
  const clean = hex.replace(/\s+/g, "");
  if (clean.length < 2 || !/^[0-9a-fA-F]+$/.test(clean)) return "";
  const padded = clean.length % 2 === 1 ? `${clean}0` : clean;
  const bytes = Buffer.from(padded, "hex");
  // UTF-16BE with BOM
  if (bytes.length >= 2 && bytes[0] === 0xfe && bytes[1] === 0xff) {
    let out = "";
    for (let i = 2; i + 1 < bytes.length; i += 2) {
      const hi = bytes[i] ?? 0;
      const lo = bytes[i + 1] ?? 0;
      out += String.fromCharCode((hi << 8) | lo);
    }
    return out;
  }
  return bytes.toString("latin1");
}

function isPdfWordChar(code: number): boolean {
  return (
    (code >= 48 && code <= 57) ||
    (code >= 65 && code <= 90) ||
    (code >= 97 && code <= 122) ||
    code === 95
  );
}

function findPdfToken(src: string, token: string, from: number): number {
  let pos = from;
  const len = token.length;
  while (pos < src.length) {
    const idx = src.indexOf(token, pos);
    if (idx === -1) return -1;
    const beforeOk = idx === 0 || !isPdfWordChar(src.charCodeAt(idx - 1));
    const afterIdx = idx + len;
    const afterOk = afterIdx >= src.length || !isPdfWordChar(src.charCodeAt(afterIdx));
    if (beforeOk && afterOk) return idx;
    pos = idx + 1;
  }
  return -1;
}

function extractTextFromContentStream(streamText: string): string[] {
  const chunks: string[] = [];
  let cursor = 0;
  while (cursor < streamText.length) {
    const btIdx = findPdfToken(streamText, "BT", cursor);
    if (btIdx === -1) break;
    const etIdx = findPdfToken(streamText, "ET", btIdx + 2);
    if (etIdx === -1) break;
    const block = streamText.slice(btIdx + 2, etIdx);
    cursor = etIdx + 2;
    const lineParts: string[] = [];
    // Walk tokens: literal (...) followed by Tj/'/", or [...] TJ arrays, or <hex> Tj
    let i = 0;
    let noMoreCloseAngle = false;
    while (i < block.length) {
      const ch = block[i];
      if (ch === "(") {
        let depth = 1;
        let j = i + 1;
        while (j < block.length && depth > 0) {
          if (block[j] === "\\") {
            j += 2;
            continue;
          }
          if (block[j] === "(") depth += 1;
          else if (block[j] === ")") depth -= 1;
          j += 1;
        }
        const literal = unescapePdfLiteral(block.slice(i + 1, Math.max(i + 1, j - 1)));
        if (literal.trim()) lineParts.push(literal);
        i = j;
        continue;
      }
      if (ch === "<" && block[i + 1] !== "<" && !noMoreCloseAngle) {
        const end = block.indexOf(">", i + 1);
        if (end !== -1) {
          const decoded = decodePdfHexString(block.slice(i + 1, end));
          if (decoded.trim()) lineParts.push(decoded);
          i = end + 1;
          continue;
        }
        noMoreCloseAngle = true;
      }
      i += 1;
    }
    const joined = lineParts.join(" ").replace(/\s+/g, " ").trim();
    if (joined) chunks.push(joined);
  }
  return chunks;
}

function isReadableExtractedText(text: string): boolean {
  const trimmed = text.trim();
  if (trimmed.length === 0) return false;
  let printable = 0;
  for (let i = 0; i < trimmed.length; i += 1) {
    const code = trimmed.charCodeAt(i);
    if ((code >= 0x20 && code <= 0x7e) || code === 0x0a || code === 0x0d || code === 0x09 || code >= 0xa0) {
      printable += 1;
    }
  }
  return printable / trimmed.length >= 0.85;
}

/**
 * Extracts readable text from a PDF payload (uncompressed or FlateDecode streams) using only Node built-in zlib.
 * Returns null if no clean readable text could be extracted (e.g. scanned/encrypted/CID-font PDF).
 */
export function extractInlinePdfText(rawPdf: string | Uint8Array): string | null {
  const buf = typeof rawPdf === "string" ? Buffer.from(rawPdf, "latin1") : Buffer.from(rawPdf);
  const latin1 = buf.toString("latin1");
  if (!latin1.includes("%PDF-")) return null;

  const collected: string[] = [];
  let totalChars = 0;
  const streamRe = /stream\r?\n/g;
  let match: RegExpExecArray | null;
  let streamCount = 0;

  while ((match = streamRe.exec(latin1)) !== null && streamCount < MAX_PDF_STREAMS && totalChars < MAX_EXTRACTED_CHARS) {
    streamCount += 1;
    const dataStart = match.index + match[0].length;
    const endIdx = latin1.indexOf("endstream", dataStart);
    if (endIdx === -1) break;
    const dictWindow = latin1.slice(Math.max(0, match.index - 512), match.index);
    const isFlate = dictWindow.includes("/Filter") && dictWindow.includes("/FlateDecode");
    const slice = buf.subarray(dataStart, endIdx);
    let decodedText: string | null = null;
    if (isFlate) {
      try {
        decodedText = inflateSync(slice, { maxOutputLength: MAX_INFLATED_STREAM_BYTES }).toString("latin1");
      } catch {
        try {
          decodedText = inflateRawSync(slice, { maxOutputLength: MAX_INFLATED_STREAM_BYTES }).toString("latin1");
        } catch {
          decodedText = null;
        }
      }
    } else {
      decodedText = slice.toString("latin1");
    }
    if (decodedText && decodedText.includes("BT")) {
      for (const piece of extractTextFromContentStream(decodedText)) {
        if (!isReadableExtractedText(piece)) continue;
        collected.push(piece);
        totalChars += piece.length + 1;
        if (totalChars >= MAX_EXTRACTED_CHARS) break;
      }
    }
    streamRe.lastIndex = endIdx + "endstream".length;
  }

  const combined = collected.join("\n").trim();
  return combined.length > 0 && isReadableExtractedText(combined) ? combined : null;
}

/**
 * Extracts PDF plaintext BEFORE DeliverySession masking/admission when fetchInTab is called with extractPdf=true,
 * ensuring compressed/hex/UTF-16BE PDF secrets are always redacted and admitted rather than inflated post-redaction.
 */
export function preparePdfFetchText(
  contentType: string,
  rawText: string,
  extractPdf?: boolean,
  byteLength?: number,
): { readonly text: string; readonly pdfExtracted?: boolean; readonly byteLength?: number } {
  if (extractPdf !== true) return { text: rawText, ...(byteLength !== undefined ? { byteLength } : {}) };
  if (!isPdfContentType(contentType) && !rawText.startsWith("%PDF-")) {
    return { text: rawText, ...(byteLength !== undefined ? { byteLength } : {}) };
  }
  const extracted = extractInlinePdfText(rawText);
  return {
    text: extracted ?? "",
    pdfExtracted: extracted !== null,
    byteLength: byteLength ?? Buffer.byteLength(rawText, "latin1"),
  };
}

/** Formats clear structured PDF metadata + byte size + tab.fetch() guidance when text cannot be extracted directly. */
export function formatInlinePdfFallback(input: {
  readonly url: string;
  readonly title: string;
  readonly format: "markdown" | "text";
  readonly byteSize?: number;
  readonly truncated?: boolean;
}): string {
  const titleLine = input.title.trim() || "Inline PDF Document";
  const sizeLine =
    typeof input.byteSize === "number" && Number.isFinite(input.byteSize) && input.byteSize > 0
      ? `${input.byteSize} bytes${input.truncated ? " (truncated preview)" : ""}`
      : "unknown size";
  const fetchHint = input.url
    ? `tab.fetch(${JSON.stringify(input.url)})`
    : "tab.fetch(url)";
  if (input.format === "text") {
    return [
      `Inline PDF document: ${titleLine}`,
      `Content-Type: application/pdf`,
      `Size: ${sizeLine}`,
      ...(input.url ? [`URL: ${input.url}`] : []),
      `Chromium renders inline PDFs inside an embedded viewer whose text layer is not exposed in DOM/AX. Use ${fetchHint} to inspect the PDF response or tab.screenshot() to view pages.`,
    ].join("\n");
  }
  return [
    `# ${titleLine}`,
    "",
    `- **Content-Type**: \`application/pdf\``,
    `- **Size**: ${sizeLine}`,
    ...(input.url ? [`- **URL**: ${input.url}`] : []),
    "",
    `Inline PDF rendered in Chromium's PDF viewer (no extractable DOM text). Use \`${fetchHint}\` to download/inspect the PDF response or \`tab.screenshot()\` to view visually.`,
  ].join("\n");
}
