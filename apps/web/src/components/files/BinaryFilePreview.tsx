// Seam (lane P3-F / Part 3 files-archive): renders safe read-only ZIP archive inspection via
// lazy-loaded ArchiveFilePreview (with zip-slip, symlink, and zip-bomb guards). Non-ZIP archives
// (.tar, .gz, .7z, etc.) and SQLite databases keep the localized NoFilePreview state until
// dedicated viewers are added.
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
