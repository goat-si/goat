// Seam (lane P3-F): replaces v1 packages/client-runtime/src/state/attachments.ts @916b5cc for the one helper the
// file viewers use, `formatAttachmentSize` (v1 :213-218, verbatim). Attachments themselves are Part 5 (P5-U).
// Listed in docs/PROVENANCE.md (v1 bridge table).
export function formatAttachmentSize(sizeBytes: number): string {
  if (sizeBytes === 0) return "0 bytes";
  const kilobytes = Math.max(1, Math.ceil(sizeBytes / 1024));
  // Pick the unit after rounding, so 1023.5 KB reads "1.0 MB", not "1024 KB".
  return kilobytes >= 1024 ? `${(sizeBytes / (1024 * 1024)).toFixed(1)} MB` : `${kilobytes} KB`;
}
