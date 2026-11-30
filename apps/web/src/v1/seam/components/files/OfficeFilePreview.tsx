// Seam (lane P3-F): replaces v1 apps/web/src/components/files/OfficeFilePreview.tsx @916b5cc. v1 renders Word,
// Excel and PowerPoint files with @betteroffice/* in a worker; those viewers are a later P3-F slice, so the panel
// says office preview is planned (structure/60_planned.md `files-office`) instead of showing a fake page.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { OfficePreviewKind } from "@goat/shared/filePreview";
import { Planned } from "../../../../planned/Planned.tsx";
import { PLANNED } from "../../../../planned/registry.ts";

export function OfficeFilePreview(_props: {
  readonly src: string;
  readonly name: string;
  readonly kind: OfficePreviewKind;
  readonly sizeBytes?: number;
}) {
  return (
    <div className="flex min-h-0 flex-1 flex-col items-center justify-center gap-2 px-6 text-center">
      <Planned id="files-office" />
      <p className="max-w-xs text-muted-foreground text-sm">{PLANNED["files-office"].what}</p>
    </div>
  );
}
