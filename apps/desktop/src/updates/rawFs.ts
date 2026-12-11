// The plain operating-system file API for code that walks, hashes, copies or deletes whole app folders.
//
// Inside Electron, node:fs and node:fs/promises are patched for ASAR archives: lstat("…/app.asar") reports a folder
// and readdir lists the archive's inner files, and cp of a folder holding app.asar fails ("Invalid package"). A
// packaged GOAT holds Contents/Resources/app.asar (macOS) and resources/app.asar (Linux), so a staged update hashed
// through the patched API never matched the manifest goat2-host, Perl or Python compute with real syscalls, and every
// in-place update stopped before the swap. Electron's built-in original-fs module is the unpatched copy (its
// promises API is complete in Electron 45: cp, rm, open, chmod, statfs, ...). It is loaded per module, so nothing
// flips the process-wide process.noAsar. Plain Node has no ASAR hook and no original-fs; node:fs/promises is the raw
// API there.
import { createRequire } from "node:module";
import * as nodeFsPromises from "node:fs/promises";

export type RawFsPromises = typeof nodeFsPromises;

/** Picks the unpatched promises API: original-fs inside Electron, node:fs/promises in plain Node. */
export function loadRawFsPromises(
  electronVersion: string | undefined = process.versions.electron,
  load: (id: string) => unknown = createRequire(import.meta.url),
): RawFsPromises {
  if (typeof electronVersion !== "string" || electronVersion.length === 0) return nodeFsPromises;
  const promises = (load("original-fs") as { readonly promises?: RawFsPromises } | undefined)?.promises;
  // Never fall back to the patched node:fs here: that would hash app.asar as a folder again.
  if (promises === undefined || typeof promises.lstat !== "function") {
    throw new Error("Electron's original-fs module has no promises API; the updater cannot read app folders safely");
  }
  return promises;
}

export const rawFs: RawFsPromises = loadRawFsPromises();
