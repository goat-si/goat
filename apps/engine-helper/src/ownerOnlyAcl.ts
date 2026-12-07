// Owner-only files and folders on every platform (R-FP-5, windows-posix-mode-does-not-secure-acl).
//
// A POSIX mode secures nothing on Windows: a file there inherits its folder's entries, so another
// local account could read a sign-in file written "0600". On Windows this sets the ACL instead,
// with icacls on this account's SID (never a user name, which may not map to a SID), reads it back,
// and throws when any step fails, so a caller never writes a credential it could not make private.
// Elsewhere it sets the mode (best effort, as before: some filesystems have no POSIX modes).

import { execFile } from "node:child_process";
import { chmod } from "node:fs/promises";
import { join } from "node:path";

export type OwnerOnlyKind = "dir" | "file";

/** Runs a program without a shell and resolves its stdout; rejects on a non-zero exit. */
export type AclCommandRunner = (file: string, args: ReadonlyArray<string>) => Promise<string>;

export interface OwnerOnlyOptions {
  readonly platform?: NodeJS.Platform;
  readonly run?: AclCommandRunner;
  /** %SystemRoot%; the tools are run from its System32 by absolute path (no PATH lookup). */
  readonly systemRoot?: string;
}

export class OwnerOnlyAclError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "OwnerOnlyAclError";
  }
}

const SID_PATTERN = /^S-1-\d+(-\d+)+$/;

const defaultRun: AclCommandRunner = (file, args) =>
  new Promise((resolve, reject) => {
    execFile(
      file,
      [...args],
      { encoding: "utf8", windowsHide: true, timeout: 30_000, maxBuffer: 1024 * 1024 },
      (error, stdout) => (error ? reject(error) : resolve(stdout)),
    );
  });

function system32(options: OwnerOnlyOptions): string {
  const root = options.systemRoot ?? process.env.SystemRoot ?? "C:\\Windows";
  return join(root, "System32");
}

let cachedSid: string | undefined;

/** This process's account SID (S-1-5-21-...), from `whoami /user`. */
export async function currentUserSid(options: OwnerOnlyOptions = {}): Promise<string> {
  const cache = options.run === undefined;
  if (cache && cachedSid) return cachedSid;
  const run = options.run ?? defaultRun;
  const out = await run(join(system32(options), "whoami.exe"), ["/user", "/fo", "csv", "/nh"]);
  const sid = out.trim().split(",").pop()?.trim().replace(/^"|"$/g, "") ?? "";
  if (!SID_PATTERN.test(sid)) {
    throw new OwnerOnlyAclError("Could not read this account's SID.");
  }
  if (cache) cachedSid = sid;
  return sid;
}

/** The icacls calls that make `target` this account's alone: explicit entries reset, then inheritance removed and one full-control entry for `sid` (inherited by children on a folder). */
export function ownerOnlyIcaclsArgs(
  target: string,
  kind: OwnerOnlyKind,
  sid: string,
): ReadonlyArray<ReadonlyArray<string>> {
  const grant = kind === "dir" ? `*${sid}:(OI)(CI)F` : `*${sid}:F`;
  return [
    [target, "/reset"],
    [target, "/inheritance:r", "/grant:r", grant],
  ];
}

/**
 * True when icacls' listing of one path shows exactly one entry, full control (inherited by
 * children on a folder). Only the access flags are read, which icacls never translates.
 */
export function isOwnerOnlyListing(listing: string, kind: OwnerOnlyKind): boolean {
  const lines = listing.replace(/\r\n/g, "\n").split("\n");
  const entries: string[] = [];
  for (const line of lines) {
    if (!line.trim()) break;
    entries.push(line.trim());
  }
  if (entries.length !== 1) return false;
  const expected = kind === "dir" ? ":(OI)(CI)(F)" : ":(F)";
  return (entries[0] ?? "").endsWith(expected);
}

/** Make `target` (an existing file or folder) this account's alone. Throws on Windows when it could not. */
export async function restrictToOwner(
  target: string,
  kind: OwnerOnlyKind,
  options: OwnerOnlyOptions = {},
): Promise<void> {
  const platform = options.platform ?? process.platform;
  if (platform !== "win32") {
    try {
      await chmod(target, kind === "dir" ? 0o700 : 0o600);
    } catch {
      // Best-effort on filesystems without POSIX modes (unchanged from before R-FP-5).
    }
    return;
  }
  const run = options.run ?? defaultRun;
  const icacls = join(system32(options), "icacls.exe");
  try {
    const sid = await currentUserSid(options);
    for (const args of ownerOnlyIcaclsArgs(target, kind, sid)) {
      await run(icacls, args);
    }
    const listing = await run(icacls, [target]);
    if (!isOwnerOnlyListing(listing, kind)) {
      throw new OwnerOnlyAclError("The owner-only ACL did not read back.");
    }
  } catch (error) {
    if (error instanceof OwnerOnlyAclError) throw error;
    throw new OwnerOnlyAclError("Could not make a private file owner-only.");
  }
}
