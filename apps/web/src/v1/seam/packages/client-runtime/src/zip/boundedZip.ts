// Seam (lane P3-F): replaces v1 packages/client-runtime/src/zip/boundedZip.ts @916b5cc for the archive limits the
// lifted binaryPreviewProtocol re-exports (v1 :26-29). The zip reader itself (jszip) comes with the archive viewer.
// Listed in docs/PROVENANCE.md (v1 bridge table).
export const ARCHIVE_MAX_BYTES = 50 * 1024 * 1024;
export const ARCHIVE_ENTRY_MAX_BYTES = 10 * 1024 * 1024;
export const ARCHIVE_MAX_ENTRIES = 2048;
export const ARCHIVE_MAX_RATIO = 200;
