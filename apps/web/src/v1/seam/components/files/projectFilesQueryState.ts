// Seam (lane P3-F): replaces v1 apps/web/src/components/files/projectFilesQueryState.ts @916b5cc. v1 keeps file
// contents, optimistic edits and saves here. The tree reaches it only through useFileTreeActions ("Copy contents").
// GOAT 2 reads files with the file viewer (P3-F next slice, `workspace_read_file`); until then the read fails with this
// message, which "Copy contents" shows as its error toast.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { EnvironmentId } from "@goat/contracts";
import * as Cause from "effect/Cause";
import { Atom, AsyncResult } from "effect/reactivity";

const notYet = Atom.make(
  AsyncResult.failure<never, Error>(Cause.fail(new Error("Reading files arrives with the file viewer."))),
);

export function getProjectFileQueryAtom(_environmentId: EnvironmentId, _workspaceRoot: string, _relativePath: string) {
  return notYet;
}
