// Seam (lane P3-F): replaces v1 apps/web/src/components/files/BinaryFilePreview.tsx @916b5cc. v1 lists archive
// entries and SQLite tables in a worker (jszip, sql.js); that viewer is a later P3-F slice, so the panel says it is
// planned (structure/60_planned.md `files-archive`).
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { Planned } from "../../../../planned/Planned.tsx";
import { PLANNED } from "../../../../planned/registry.ts";

export function BinaryFilePreview(_props: {
  readonly src: string;
  readonly name: string;
  readonly kind: "archive" | "sqlite";
  readonly onRetry?: () => void;
}) {
  return (
    <div className="flex min-h-0 flex-1 flex-col items-center justify-center gap-2 px-6 text-center">
      <Planned id="files-archive" />
      <p className="max-w-xs text-muted-foreground text-sm">{PLANNED["files-archive"].what}</p>
    </div>
  );
}
