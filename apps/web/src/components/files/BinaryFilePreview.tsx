// Seam (lane P3-F): replaces v1 apps/web/src/components/files/BinaryFilePreview.tsx @916b5cc. v1 lists archive
// entries and SQLite tables in a worker (jszip, sql.js); GOAT 2 has not lifted that viewer, so the panel shows the
// same "no preview" state as any other format without a viewer and the subheader's Save button opens it elsewhere.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { NoFilePreview } from "./NoFilePreview.tsx";

export function BinaryFilePreview(props: {
  readonly src: string;
  readonly name: string;
  readonly kind: "archive" | "sqlite";
  readonly onRetry?: () => void;
}) {
  return <NoFilePreview name={props.name} />;
}
