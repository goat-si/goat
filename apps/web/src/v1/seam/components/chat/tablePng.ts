// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/components/chat/tablePng.ts @916b5cc. Copying a table as an image needs v1's image pipeline (a compression worker); GOAT 2 reports it as not available, which v1 shows as a failed copy.
// Listed in docs/PROVENANCE.md (v1 bridge table).
export async function renderTablePng(_table: HTMLTableElement): Promise<Blob> {
  throw new Error("Copying a table as an image is not available in GOAT 2 yet.");
}
