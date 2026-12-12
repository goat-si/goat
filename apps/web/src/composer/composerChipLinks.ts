// Readable Markdown link helpers of the composer chips (composerChipNodes.tsx): plain string code without TipTap, so the
// draft store and context records (composerContextRecords.ts), which the entry closure loads with the shell seam, do not
// bring the editor into the entry (P14-5, devlog 2026-12-13-p14-5-web-entry-bundle-diet).

/** Escapes brackets/markdown metacharacters in readable Markdown link labels without emitting `goat-context://`. */
export function escapeReadableLinkLabel(label: string): string {
  return label
    .replace(/\s+/g, " ")
    .trim()
    .replace(/[\\[\]]/g, (ch) => (ch === "[" ? "&#91;" : ch === "]" ? "&#93;" : "\\\\"));
}

export function unescapeReadableLinkLabel(label: string): string {
  return label
    .replaceAll("&#91;", "[")
    .replaceAll("&#93;", "]")
    .replace(/\\([\\[\]*_~&])/g, "$1");
}

export function encodeReadableLinkUrl(url: string): string {
  return url
    .trim()
    .replaceAll(" ", "%20")
    .replaceAll("(", "%28")
    .replaceAll(")", "%29");
}

export function formatTabChipMarkdown(title: string, url: string): string {
  const cleanUrl = encodeReadableLinkUrl(url);
  const displayTitle = title.trim().length > 0 ? title.trim() : url.trim();
  const safeLabel = escapeReadableLinkLabel(displayTitle || "Tab");
  return `[${safeLabel}](${cleanUrl})`;
}
