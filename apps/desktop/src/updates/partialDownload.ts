import { constants } from "node:fs";
import { lstat, open } from "node:fs/promises";

export class PartialChangedError extends Error {
  constructor() { super("Update partial file changed during download"); }
}

type Identity = { readonly dev: number; readonly ino: number };
type Handle = Awaited<ReturnType<typeof open>>;

export async function partialIdentity(path: string): Promise<Identity> {
  const info = await lstat(path);
  if (!info.isFile() || info.isSymbolicLink()) throw new PartialChangedError();
  return { dev: info.dev, ino: info.ino };
}

export async function assertPartialIdentity(path: string, handle: Handle, identity: Identity, size: number): Promise<void> {
  const [pathInfo, fileInfo] = await Promise.all([lstat(path), handle.stat()]).catch(() => { throw new PartialChangedError(); });
  if (!pathInfo.isFile() || pathInfo.isSymbolicLink() || !fileInfo.isFile() ||
      pathInfo.dev !== identity.dev || pathInfo.ino !== identity.ino ||
      fileInfo.dev !== identity.dev || fileInfo.ino !== identity.ino || fileInfo.size !== size) {
    throw new PartialChangedError();
  }
}

export async function openPartial(path: string, offset: number, expected: Identity | null): Promise<{ handle: Handle; identity: Identity }> {
  const handle = await open(path, constants.O_RDWR | constants.O_CREAT | constants.O_NOFOLLOW, 0o600);
  try {
    const identity = expected ?? await partialIdentity(path);
    const size = offset > 0 ? offset : (await handle.stat()).size;
    await assertPartialIdentity(path, handle, identity, size);
    if (offset === 0) await handle.truncate(0);
    return { handle, identity };
  } catch (error) {
    await handle.close();
    throw error;
  }
}

export function matchesResumeValidator(response: Response, ifRange: string | null): boolean {
  if (ifRange === null) return true;
  const header = ifRange.startsWith('"') || ifRange.startsWith("W/") ? "etag" : "last-modified";
  const value = response.headers.get(header);
  return value === null || value === ifRange;
}
