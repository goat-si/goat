import { webT } from "../../../../i18n/index.ts";
// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/components/chat/copySnapshot.ts @916b5cc. No snapshot attachments in GOAT 2; v1's own unavailable error.
// Listed in docs/PROVENANCE.md (v1 bridge table).
export async function copyMessageSnapshot(_image: unknown, _source: unknown): Promise<void> {
  throw new Error(webT("chat.snapshotUnavailable"));
}
