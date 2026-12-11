// Seam (lane P3-F): replaces v1 apps/web/src/components/files/OfficeFilePreview.tsx @916b5cc. v1 renders Word,
// Excel and PowerPoint files with @betteroffice/* in a worker; GOAT 2 has not lifted those viewers, so the panel
// shows the same "no preview" state as any other format without a viewer and the subheader's Save button opens it
// elsewhere.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { OfficePreviewKind } from "@goat2/client/file-preview";
import { NoFilePreview } from "./NoFilePreview.tsx";

export function OfficeFilePreview(props: {
  readonly src: string;
  readonly name: string;
  readonly kind: OfficePreviewKind;
  readonly sizeBytes?: number;
}) {
  return <NoFilePreview name={props.name} />;
}
