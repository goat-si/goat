// Only ZIP uses the read-only viewer with guards against path traversal, symlinks and decompression bombs.
import { lazy, Suspense } from "react";
import { FileSurfaceLoading } from "./fileSurfaceChrome.tsx";
import { NoFilePreview } from "./NoFilePreview.tsx";

const ArchiveFilePreview = lazy(() => import("../../files/ArchiveFilePreview.tsx"));

function isZipArchiveName(name: string): boolean {
  return name.trim().toLowerCase().endsWith(".zip");
}

export function BinaryFilePreview(props: {
  readonly src: string;
  readonly name: string;
  readonly kind: "archive" | "sqlite";
  readonly onRetry?: () => void;
}) {
  if (props.kind === "archive" && isZipArchiveName(props.name)) {
    return (
      <Suspense fallback={<FileSurfaceLoading />}>
        <ArchiveFilePreview src={props.src} name={props.name} onRetry={props.onRetry} />
      </Suspense>
    );
  }
  return <NoFilePreview name={props.name} />;
}
