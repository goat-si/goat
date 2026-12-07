// Owner-only files and folders on every platform (R-FP-5, windows-posix-mode-does-not-secure-acl).
//
// A POSIX mode secures nothing on Windows: a file there inherits its folder's entries, so another
// local account could read a sign-in file written "0600". On Windows this sets the ACL with icacls on
// this account's SID (never a user name, which may not map to a SID): inheritance removed and one
// full-control entry for this account (inherited by what a folder holds), every other account's
// explicit entry removed, then the owner set to this account. Each step only narrows the ACL (no
// reset). It reads the result back as SDDL (protected, exactly that one entry, this SID), refuses a
// symlink or junction and a path swapped meanwhile, and throws when any step fails, so a caller never
// keeps a credential it could not make private. Callers keep these files in a folder nobody else may
// change (the data dir, made so by the host), so the name cannot be swapped between steps.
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

/** SDDL aliases of well-known accounts (as `icacls /save` writes them) and their SIDs. */
const SDDL_ALIASES: Readonly<Record<string, string>> = {
  WD: "S-1-1-0",
  CO: "S-1-3-0",
  CG: "S-1-3-1",
  OW: "S-1-3-4",
  AN: "S-1-5-7",
  IU: "S-1-5-4",
  AU: "S-1-5-11",
  SY: "S-1-5-18",
  LS: "S-1-5-19",
  NS: "S-1-5-20",
  BA: "S-1-5-32-544",
  BU: "S-1-5-32-545",
  BG: "S-1-5-32-546",
  PU: "S-1-5-32-547",
  BO: "S-1-5-32-551",
  RD: "S-1-5-32-555",
  AC: "S-1-15-2-1",
};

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

/** The first icacls calls that make `target` this account's alone, in order: inheritance removed and one full-control entry for `sid` (OI|CI on a folder), then the owner set to `sid`. Other accounts' explicit entries are removed after (see {@link foreignSids}). */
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

function daclEntries(sddl: string): string[] {
  const dacl = /D:([A-Z]*)((?:\([^()]*\))*)/.exec(sddl.trim());
  return (dacl?.[2]?.match(/\(([^()]*)\)/g) ?? []).map((entry) => entry.slice(1, -1));
}

/**
 * The accounts other than `sid` that an SDDL's DACL names, as `*S-1-...` for `icacls /remove`;
 * undefined when one cannot be named that way (an unknown alias), so the caller fails closed.
 */
export function foreignSids(sddl: string, sid: string): string[] | undefined {
  const out = new Set<string>();
  for (const entry of daclEntries(sddl)) {
    const who = entry.split(";").pop() ?? "";
    const resolved = SID_PATTERN.test(who) ? who : SDDL_ALIASES[who];
    if (!resolved) return undefined;
    if (resolved !== sid) out.add(`*${resolved}`);
  }
  return [...out];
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
  const dacl = /D:([A-Z]*)/.exec(text);
  if (!dacl) return false;
  if (!(dacl[1] ?? "").includes("P")) return false;
  const entries = daclEntries(text);
  if (entries.length !== 1) return false;
  const [type, aceFlags, rights, , , who] = (entries[0] ?? "").split(";");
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
    const saveTo = join(saveDir, "acl");
    const readBack = async (): Promise<string> => {
      await rm(saveTo, { force: true });
      await run(icacls, [target, "/save", saveTo]);
      const text = (await readFile(saveTo)).toString("utf16le").replace(/^\uFEFF/, "");
      const lines = text.split(/\r?\n/).filter((line) => line.trim());
      if (lines.length !== 2) throw new OwnerOnlyAclError("The owner-only ACL did not read back.");
      return lines[1] ?? "";
    };
    let sddl = await readBack();
    const others = foreignSids(sddl, sid);
    if (others === undefined) throw new OwnerOnlyAclError("The ACL names an unknown account.");
    if (others.length > 0) {
      // Explicit entries for other accounts (a legacy grant) survive /grant:r: remove them.
      await run(icacls, [target, "/remove", ...others]);
      sddl = await readBack();
    }
    const after = await identify(target);
    if (after.isLink || after.ino !== before.ino) {
      throw new OwnerOnlyAclError("A private file changed while it was being secured.");
    }
    if (!isOwnerOnlySddl(sddl, kind, sid)) {
      throw new OwnerOnlyAclError("The owner-only ACL did not read back.");
    }
  } catch (error) {
    if (error instanceof OwnerOnlyAclError) throw error;
    throw new OwnerOnlyAclError("Could not make a private file owner-only.");
  } finally {
    if (saveDir) await rm(saveDir, { recursive: true, force: true }).catch(() => {});
  }
}
