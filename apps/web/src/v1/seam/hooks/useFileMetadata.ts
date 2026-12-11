// Seam for v1 apps/web/src/hooks/useFileMetadata.ts (goat 916b5ccc1b2). GOAT 2 has no file-metadata query.
// Returning no query is the v1 hook's signal to leave the file link inactive. URL handling stays in the lifted hook.
import type { EnvironmentId, ScopedThreadRef } from "@goat2/contracts";
import type { AsyncResult, Atom } from "effect/reactivity";

type FileMetadata = { readonly kind: string };

export function getFileMetadataQueryAtom(
  _environmentId: EnvironmentId,
  _path: string,
  _cwd?: string,
  _threadRef?: ScopedThreadRef | null,
): Atom.Atom<AsyncResult.AsyncResult<FileMetadata | null, unknown>> | null {
  return null;
}
