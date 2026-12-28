// Adapted from T3 Code (MIT). Copyright (c) 2026 T3 Tools Inc.
// Replaces the P3-F no-preview seam for Open XML documents (.docx, .xlsx, .pptx) and Hangul documents (.hwp, .hwpx) with the lazy worker-based
// 3-Office viewer under src/office/. Non-Open-XML formats (.odt, .ods, .odp, .rtf, .epub, .ipynb) keep NoFilePreview.
// Listed in docs/PROVENANCE.md.
import type { OfficePreviewKind } from "@goat2/client/file-preview";
import type { ScopedThreadRef } from "@goat2/contracts";
import { lazy, Suspense, useState } from "react";
import { FileSurfaceLoading } from "./fileSurfaceChrome.tsx";
import { NoFilePreview } from "./NoFilePreview.tsx";

const OpenXmlOfficeViewer = lazy(() => import("../../office/OpenXmlOfficeViewer.tsx"));

export function OfficeFilePreview(props: {
  readonly src: string;
  readonly name: string;
  readonly kind: OfficePreviewKind;
  readonly sizeBytes?: number;
  readonly threadRef?: ScopedThreadRef | undefined;
  /** Saves the original file. */
  readonly onSave?: (() => void) | undefined;
}) {
  const [allowedSrc, setAllowedSrc] = useState<string | null>(null);
  const allowLargeFile = allowedSrc === props.src;

  if (props.kind === "docx" || props.kind === "xlsx" || props.kind === "pptx" || props.kind === "hwp" || props.kind === "hwpx") {
    return (
      <Suspense fallback={<FileSurfaceLoading />}>
        <OpenXmlOfficeViewer
          key={`${props.src}:${props.kind}:${allowLargeFile ? "large" : "bounded"}`}
          src={props.src}
          name={props.name}
          kind={props.kind}
          sizeBytes={props.sizeBytes}
          allowLargeFile={allowLargeFile}
          threadRef={props.threadRef}
          onSave={props.onSave}
          onLoadAnyway={() => setAllowedSrc(props.src)}
        />
      </Suspense>
    );
  }

  return <NoFilePreview name={props.name} />;
}
