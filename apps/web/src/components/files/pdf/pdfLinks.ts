/*
Adapted from Synara (MIT): apps/web/src/lib/pdf/pdfLinks.ts
MIT License

Copyright (c) 2026 T3 Tools Inc.
Copyright (c) 2026 Emanuele Di Pietro

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
*/

import type { PDFDocumentProxy, PDFPageProxy, PageViewport } from "./pdfEngine";

export interface PdfLink {
  id: string;
  /** [left, top, width, height] in CSS px at the viewport's scale. */
  left: number;
  top: number;
  width: number;
  height: number;
  url?: string;
  /** 1-based page to scroll to for internal links, when resolvable. */
  targetPageNumber?: number;
}

interface RawLinkAnnotation {
  subtype?: string;
  rect?: number[];
  url?: string;
  dest?: unknown;
}

// Cache in-flight promises per document so repeated named destinations share one worker round trip.
// resolveDestinationToPage never rejects, so unresolved names can safely stay cached.
const namedDestPageCache = new WeakMap<
  PDFDocumentProxy,
  Map<string, Promise<number | undefined>>
>();

async function resolveDestinationToPage(
  doc: PDFDocumentProxy,
  dest: unknown,
): Promise<number | undefined> {
  try {
    const explicitDest = typeof dest === "string" ? await doc.getDestination(dest) : dest;
    if (!Array.isArray(explicitDest) || explicitDest.length === 0) {
      return undefined;
    }
    const ref = explicitDest[0];
    if (typeof ref === "number" && Number.isInteger(ref)) {
      const pageNumber = ref + 1;
      return pageNumber >= 1 && pageNumber <= doc.numPages ? pageNumber : undefined;
    }
    if (ref == null || typeof ref !== "object") {
      return undefined;
    }
    const pageIndex = await doc.getPageIndex(
      ref as Parameters<PDFDocumentProxy["getPageIndex"]>[0],
    );
    return pageIndex + 1;
  } catch {
    return undefined;
  }
}

async function resolveInternalPageNumber(
  doc: PDFDocumentProxy,
  dest: unknown,
): Promise<number | undefined> {
  if (typeof dest !== "string") {
    return resolveDestinationToPage(doc, dest);
  }
  let cache = namedDestPageCache.get(doc);
  if (!cache) {
    cache = new Map();
    namedDestPageCache.set(doc, cache);
  }
  const pending = cache.get(dest);
  if (pending) {
    return pending;
  }
  const resolution = resolveDestinationToPage(doc, dest);
  cache.set(dest, resolution);
  return resolution;
}

interface LinkCandidate {
  rect: [number, number, number, number];
  url: string | undefined;
  dest: unknown;
}

const SAFE_EXTERNAL_URL_PROTOCOLS = new Set(["http:", "https:", "mailto:"]);

function sanitizeAnnotationUrl(url: string | undefined): string | undefined {
  const trimmed = url?.trim();
  if (!trimmed) {
    return undefined;
  }
  try {
    const parsed = new URL(trimmed);
    return SAFE_EXTERNAL_URL_PROTOCOLS.has(parsed.protocol) ? parsed.href : undefined;
  } catch {
    return undefined;
  }
}

/** Convert rectangles to viewport coordinates and resolve links in parallel to avoid serial worker calls. */
export async function extractPageLinks(options: {
  doc: PDFDocumentProxy;
  page: PDFPageProxy;
  viewport: PageViewport;
}): Promise<PdfLink[]> {
  const annotations = (await options.page.getAnnotations({
    intent: "display",
  })) as RawLinkAnnotation[];

  const candidates: LinkCandidate[] = [];
  for (const annotation of annotations) {
    if (annotation.subtype !== "Link") {
      continue;
    }
    const [x1, y1, x2, y2] = annotation.rect ?? [];
    if (x1 === undefined || y1 === undefined || x2 === undefined || y2 === undefined) {
      continue;
    }
    candidates.push({
      rect: [x1, y1, x2, y2],
      // pdf.js exposes rejected protocols separately as unsafeUrl; ignore that
      // field and keep only sanitized schemes that are safe to hand to the OS.
      url: sanitizeAnnotationUrl(annotation.url),
      dest: annotation.dest,
    });
  }

  const targetPageNumbers = await Promise.all(
    candidates.map((candidate) =>
      !candidate.url && candidate.dest != null
        ? resolveInternalPageNumber(options.doc, candidate.dest)
        : Promise.resolve<number | undefined>(undefined),
    ),
  );

  // Preserve annotation order and number only usable links to keep IDs stable.
  const links: PdfLink[] = [];
  let index = 0;
  for (const [position, candidate] of candidates.entries()) {
    const targetPageNumber = targetPageNumbers[position];
    if (!candidate.url && targetPageNumber == null) {
      continue;
    }
    const [x1, y1] = options.viewport.convertToViewportPoint(candidate.rect[0], candidate.rect[1]);
    const [x2, y2] = options.viewport.convertToViewportPoint(candidate.rect[2], candidate.rect[3]);
    links.push({
      id: `${options.page.pageNumber}:${index}`,
      left: Math.min(x1, x2),
      top: Math.min(y1, y2),
      width: Math.abs(x2 - x1),
      height: Math.abs(y2 - y1),
      ...(candidate.url ? { url: candidate.url } : {}),
      ...(targetPageNumber != null ? { targetPageNumber } : {}),
    });
    index += 1;
  }
  return links;
}
