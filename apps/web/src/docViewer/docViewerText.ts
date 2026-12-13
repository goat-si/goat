// Loading for the Files panel document viewer, which fetches a document instead of letting a frame load it. A host
// asset already says charset=utf-8; a blob: document (a draft attachment, the hosted web's Pen path) says nothing, so
// it is decoded as a frame would sniff it: byte order mark, then the declared charset, then a <meta charset> in the
// first 1024 bytes, then UTF-8.
import { DOC_VIEWER_MAX_DOCUMENT_BYTES } from "@goat2/client";

export type DocumentText =
  | { readonly status: "ready"; readonly html: string }
  | { readonly status: "failed"; readonly reason: "too-large" | "unavailable" };

const PRESCAN_BYTES = 1024;

function byteOrderMark(bytes: Uint8Array): string | undefined {
  if (bytes[0] === 0xef && bytes[1] === 0xbb && bytes[2] === 0xbf) return "utf-8";
  if (bytes[0] === 0xfe && bytes[1] === 0xff) return "utf-16be";
  if (bytes[0] === 0xff && bytes[1] === 0xfe) return "utf-16le";
  return undefined;
}

function declaredCharset(contentType: string | null): string | undefined {
  return /charset\s*=\s*"?([\w.:-]+)/i.exec(contentType ?? "")?.[1];
}

function metaCharset(bytes: Uint8Array): string | undefined {
  const head = new TextDecoder("windows-1252").decode(bytes.subarray(0, PRESCAN_BYTES));
  const label = /<meta[^>]*?charset\s*=\s*["']?\s*([\w.:-]+)/i.exec(head)?.[1];
  // A meta that names UTF-16 means UTF-8 (HTML prescan rule): the bytes could not have been read to find it otherwise.
  return label !== undefined && /^utf-16/i.test(label) ? "utf-8" : label;
}

export function decodeHtmlDocument(bytes: Uint8Array, contentType: string | null): string {
  const label = byteOrderMark(bytes) ?? declaredCharset(contentType) ?? metaCharset(bytes) ?? "utf-8";
  try {
    return new TextDecoder(label).decode(bytes);
  } catch {
    return new TextDecoder("utf-8").decode(bytes);
  }
}

/** The document's text, or why it cannot be shown. Never rejects (the viewer suspends on it with use()). */
export async function loadDocumentText(url: string): Promise<DocumentText> {
  try {
    const response = await fetch(url, { credentials: "omit", referrerPolicy: "no-referrer" });
    if (!response.ok) return { status: "failed", reason: "unavailable" };
    const declared = Number(response.headers.get("content-length") ?? "0");
    if (declared > DOC_VIEWER_MAX_DOCUMENT_BYTES) return { status: "failed", reason: "too-large" };
    const bytes = new Uint8Array(await response.arrayBuffer());
    if (bytes.byteLength > DOC_VIEWER_MAX_DOCUMENT_BYTES) return { status: "failed", reason: "too-large" };
    return { status: "ready", html: decodeHtmlDocument(bytes, response.headers.get("content-type")) };
  } catch {
    return { status: "failed", reason: "unavailable" };
  }
}
