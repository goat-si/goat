// Owner-only files and folders on every platform (R-FP-5, windows-posix-mode-does-not-secure-acl).
//
// A POSIX mode secures nothing on Windows: a file there inherits its folder's entries, so another
// local account could read a sign-in file written "0600". On Windows this sets the ACL with icacls on
// this account's SID (never a user name, which may not map to a SID): inheritance removed and one
// full-control entry for this account (inherited by what a folder holds), then the owner set to this
// account. It never widens the ACL on the way (no reset), reads the result back as SDDL (protected,
// exactly that one entry, this SID), refuses a symlink or junction and a path swapped meanwhile, and
// throws when any step fails, so a caller never keeps a credential it could not make private.
// Elsewhere it sets the mode (best effort, as before: some filesystems have no POSIX modes).

import { execFile } from "node:child_process";
import { chmod, lstat, mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

export type OwnerOnlyKind = "dir" | "file";

/** Runs a program without a shell and resolves its stdout; rejects on a non-zero exit. */
export type AclCommandRunner = (file: string, args: ReadonlyArray<string>) => Promise<string>;

/** The identity of a path itself (never what a link points at). */
export interface PathIdentity {
  readonly isLink: boolean;
  readonly ino: bigint;
}

export interface OwnerOnlyOptions {
  readonly platform?: NodeJS.Platform;
  readonly run?: AclCommandRunner;
  /** %SystemRoot%; the tools are run from its System32 by absolute path (no PATH lookup). */
  readonly systemRoot?: string;
  readonly identify?: (target: string) => Promise<PathIdentity>;
  /** Where the read back is saved (a private temp folder is made inside and removed). */
  readonly tempRoot?: string;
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

const defaultIdentify = async (target: string): Promise<PathIdentity> => {
  const stats = await lstat(target, { bigint: true });
  return { isLink: stats.isSymbolicLink(), ino: stats.ino };
};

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

/** The icacls calls that make `target` this account's alone, in order: inheritance removed and one full-control entry for `sid` (OI|CI on a folder), then the owner set to `sid`. */
export function ownerOnlyIcaclsArgs(
  target: string,
  kind: OwnerOnlyKind,
  sid: string,
): ReadonlyArray<ReadonlyArray<string>> {
  const grant = kind === "dir" ? `*${sid}:(OI)(CI)F` : `*${sid}:F`;
  return [
    [target, "/inheritance:r", "/grant:r", grant],
    [target, "/setowner", `*${sid}`],
  ];
}

/**
 * True when an SDDL text (as `icacls /save` writes it) is exactly owner-only for `sid`: the DACL
 * protected, one entry allowing `sid` full control (OI|CI on a folder, no flags on a file), and the
 * owner, when the text carries one, `sid`.
 */
export function isOwnerOnlySddl(sddl: string, kind: OwnerOnlyKind, sid: string): boolean {
  const text = sddl.trim();
  const owner = /O:([^:()]+?)(?=[GDS]:|$)/.exec(text);
  if (owner && owner[1] !== sid) return false;
  const dacl = /D:([A-Z]*)((?:\([^()]*\))*)/.exec(text);
  if (!dacl) return false;
  const [, flags = "", aces = ""] = dacl;
  if (!flags.includes("P")) return false;
  const entries = aces.match(/\(([^()]*)\)/g) ?? [];
  if (entries.length !== 1) return false;
  const [type, aceFlags, rights, , , who] = (entries[0] ?? "").slice(1, -1).split(";");
  const fullControl = rights === "FA" || rights?.toLowerCase() === "0x1f01ff";
  const expectedFlags = kind === "dir" ? "OICI" : "";
  return type === "A" && aceFlags === expectedFlags && fullControl && who === sid;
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
  const identify = options.identify ?? defaultIdentify;
  const icacls = join(system32(options), "icacls.exe");
  let saveDir: string | undefined;
  try {
    const sid = await currentUserSid(options);
    const before = await identify(target);
    if (before.isLink) throw new OwnerOnlyAclError("Refused a link where a private file belongs.");
    for (const args of ownerOnlyIcaclsArgs(target, kind, sid)) {
      await run(icacls, args);
    }
    saveDir = await mkdtemp(join(options.tempRoot ?? tmpdir(), "goat-acl-"));
    const saved = join(saveDir, "acl");
    await run(icacls, [target, "/save", saved]);
    const sddl = (await readFile(saved)).toString("utf16le").replace(/^\uFEFF/, "");
    const lines = sddl.split(/\r?\n/).filter((line) => line.trim());
    const after = await identify(target);
    if (after.isLink || after.ino !== before.ino) {
      throw new OwnerOnlyAclError("A private file changed while it was being secured.");
    }
    if (lines.length !== 2 || !isOwnerOnlySddl(lines[1] ?? "", kind, sid)) {
      throw new OwnerOnlyAclError("The owner-only ACL did not read back.");
    }
  } catch (error) {
    if (error instanceof OwnerOnlyAclError) throw error;
    throw new OwnerOnlyAclError("Could not make a private file owner-only.");
  } finally {
    if (saveDir) await rm(saveDir, { recursive: true, force: true }).catch(() => {});
  }
}
