// Checks shared by the in-place update steps: who may write, what a staged tree may contain, how a step fails.
import { constants } from "node:fs";
import { dirname, isAbsolute, join, resolve, sep } from "node:path";
import { rawFs } from "./rawFs.ts";
import { UpdateDiagnostic } from "./UpdateDiagnostic.ts";

// Real files only: the Electron ASAR hook would turn app.asar into a folder (rawFs.ts).
const { access, lstat, readdir, readlink, realpath } = rawFs;

export function fail(detail: string): never {
  throw new UpdateDiagnostic("updateDiagnostic77", { v1: detail });
}

function isInside(child: string, root: string): boolean {
  const prefix = root.endsWith(sep) ? root : root + sep;
  return child.startsWith(prefix);
}

export async function assertUpdateWritable(path: string, probe: typeof access = access): Promise<void> {
  try {
    await probe(path, constants.W_OK);
  } catch (error) {
    if ((error as NodeJS.ErrnoException)?.code === "EROFS") throw new UpdateDiagnostic("updateInstallReadOnlyVolume");
    throw new UpdateDiagnostic("updateInstallNeedsAdmin");
  }
}

/** Every symlink in the staged tree must stay inside it (relative, resolving under the root). */
export async function assertTreeContained(root: string): Promise<void> {
  const pending = [root];
  while (pending.length > 0) {
    const dir = pending.pop() as string;
    for (const entry of await readdir(dir, { withFileTypes: true })) {
      const full = join(dir, entry.name);
      if (entry.isSymbolicLink()) {
        const target = await readlink(full);
        if (isAbsolute(target) || !isInside(resolve(dirname(full), target), root)) {
          fail("the update contains a link that points outside the app");
        }
      } else if (entry.isDirectory()) {
        pending.push(full);
      }
    }
  }
}

export async function findSingleTopLevel(root: string, accept: (name: string) => boolean, what: string): Promise<string> {
  const matches = (await readdir(root)).filter(accept);
  if (matches.length !== 1) fail("expected exactly one " + what + " in the update, found " + matches.length);
  const found = join(root, matches[0] as string);
  const info = await lstat(found);
  if (info.isSymbolicLink() || !info.isDirectory()) fail("the " + what + " in the update is not a plain folder");
  const real = await realpath(found);
  if (!isInside(real, await realpath(root))) fail("the " + what + " in the update escapes its folder");
  return found;
}
