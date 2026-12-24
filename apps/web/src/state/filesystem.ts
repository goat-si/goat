// Seam (lane F, wp7 / message markdown, G20 palette browse): replaces v1 apps/web/src/state/filesystem.ts @916b5ccc1b2.
// Bridges filesystemEnvironment.browse onto GOAT 2's host browse_directory RPC via the installed PaletteHostPort.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { EnvironmentId, FilesystemBrowseInput, FilesystemBrowseResult } from "@goat2/contracts";
import * as Cause from "effect/Cause";
import { Atom, AsyncResult } from "effect/reactivity";
import { useSyncExternalStore } from "react";

import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { browseErrorMessage } from "../palette/browse";
import { addProjectMachineFor } from "../palette/addProjectTarget";
import { currentPalettePort, palettePortGeneration, subscribePalettePort } from "../palette/palettePort";
import { useWebT, webT } from "../i18n/index.ts";

const unavailable = new Error("GOAT 2 cannot read workspace files from the UI yet.");

// eslint-disable-next-line @typescript-eslint/no-explicit-any -- polymorphic failing Atom family stub matched by generic v1 callers
const failing = Atom.family((_target: any) => Atom.make(AsyncResult.failure<any, Error>(Cause.fail(unavailable))));

interface BrowseTarget {
  readonly environmentId: EnvironmentId;
  readonly input: FilesystemBrowseInput;
}

// Tracks a global browse capability refusal (e.g. demo host / host without browse returning
// { code: "unavailable", reason: "not_available", message } or { code: "not_available", message })
// so v1's CommandPalette renders its role="alert" banner via useFilesystemReadAccess.
// Never cleared in browseFamily's finalizer (which would oscillate when canReadFiles flips false);
// cleared on browse success and whenever PaletteHostPort changes / reconnects.
let browseAccessRefusal: string | null = null;
const refusalListeners = new Set<() => void>();
function setBrowseAccessRefusal(next: string | null): void {
  if (browseAccessRefusal === next) return;
  browseAccessRefusal = next;
  for (const listener of refusalListeners) listener();
}
function subscribeBrowseAccessRefusal(listener: () => void): () => void {
  refusalListeners.add(listener);
  const offPort = subscribePalettePort(() => {
    setBrowseAccessRefusal(null);
    listener();
  });
  return () => {
    refusalListeners.delete(listener);
    offPort();
  };
}

function isBrowseCapabilityUnavailable(error: { readonly code?: string; readonly reason?: string }): boolean {
  return (
    error.reason === "not_available" ||
    error.code === "unavailable" ||
    error.code === "not_available"
  );
}

const browseFamily = Atom.family((key: string) =>
  Atom.make((get): AsyncResult.AsyncResult<FilesystemBrowseResult, Error> => {
    const target = JSON.parse(key) as BrowseTarget & { readonly gen: number };
    let live = true;
    get.addFinalizer(() => {
      live = false;
    });
    const port = currentPalettePort();
    // Lane RP: the New chat's other machine browses its own folders.
    const machine = addProjectMachineFor(target.environmentId);
    if ((target.environmentId !== GOAT2_ENVIRONMENT_ID && machine === null) || port === null) {
      return AsyncResult.failure(Cause.fail(new Error(webT("appError.environmentDisconnected"))));
    }
    void (machine === null
      ? port.browse(target.input.partialPath, target.input.cwd)
      : port.browse(target.input.partialPath, target.input.cwd, machine))
      .then((response) => {
        if (!live) return;
        if ("error" in response) {
          const message = browseErrorMessage(response.error);
          if (isBrowseCapabilityUnavailable(response.error) && message !== null) {
            setBrowseAccessRefusal(message);
          }
          get.setSelf(AsyncResult.failure(Cause.fail(new Error(message ?? response.error.message))));
          return;
        }
        setBrowseAccessRefusal(null);
        get.setSelf(
          AsyncResult.success({
            parentPath: response.parentPath,
            entries: response.entries.map((entry) => ({
              name: entry.name,
              fullPath: entry.fullPath,
            })),
          }),
        );
      })
      .catch((error: unknown) => {
        if (!live) return;
        get.setSelf(
          AsyncResult.failure(
            Cause.fail(error instanceof Error ? error : new Error(webT("appError.browseFailed"))),
          ),
        );
      });
    return AsyncResult.initial(true);
  }).pipe(Atom.withLabel("environment-data:filesystem:browse")),
);

export const filesystemEnvironment = {
  getMetadata: failing,
  browse: (target: BrowseTarget) =>
    browseFamily(JSON.stringify({ ...target, gen: palettePortGeneration() })),
} as const;

/** P3-F + G20 (lifted file viewer, projectFilesQueryState, CommandPalette add-project browse): GOAT 2's owner session
 * reads its workspace files unless the host explicitly refused folder browsing (e.g. demo host not_available). */
export function useFilesystemReadAccess(environmentId: EnvironmentId | null): {
  readonly canReadFiles: boolean;
  readonly isPending: boolean;
  readonly error: string | null;
} {
  const t = useWebT();
  const refusal = useSyncExternalStore(
    subscribeBrowseAccessRefusal,
    () => browseAccessRefusal,
    () => null,
  );
  if (environmentId !== GOAT2_ENVIRONMENT_ID && addProjectMachineFor(environmentId) === null) {
    return { canReadFiles: false, isPending: false, error: t("appError.environmentDisconnected") };
  }
  if (refusal !== null) {
    return { canReadFiles: false, isPending: false, error: refusal };
  }
  return { canReadFiles: true, isPending: false, error: null };
}
