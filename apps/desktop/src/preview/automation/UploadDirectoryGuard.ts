// Checks a directory before it is handed to an <input type="file" webkitdirectory>. Chromium enumerates the directory
// itself, hidden files included, so everything under it is checked first and one bad entry refuses the whole upload.
// The secret names mirror the host's single-file guard (crates/goat2-host-screen/src/screen/upload_guard.rs).
import * as fs from "node:fs/promises";
import { homedir } from "node:os";
import * as path from "node:path";

export interface UploadDirectoryLimits {
  readonly maxFiles: number;
  /** Files and folders together, so a tree of empty folders is bounded too. */
  readonly maxEntries: number;
  readonly maxDepth: number;
  readonly maxTotalBytes: number;
}

export const UPLOAD_DIRECTORY_LIMITS: UploadDirectoryLimits = {
  maxFiles: 1_000,
  maxEntries: 4_000,
  maxDepth: 16,
  maxTotalBytes: 100 * 1024 * 1024,
};

const SECRET_DIRS: ReadonlySet<string> = new Set([
  ".ssh", ".gnupg", ".aws", ".kube", ".docker", ".azure", ".password-store", ".1password", "keychains", "keyrings", "wallet",
  ".git", "git~1", ".vault-token",
]);
const SECRET_CONFIG_DIRS: ReadonlySet<string> = new Set(["gh", "gcloud", "git", "op", "stripe", "hub", "netlify", "vercel", "sops", "age"]);
const SECRET_FILES: ReadonlySet<string> = new Set([
  ".netrc", "_netrc", ".git-credentials", ".npmrc", ".pypirc", "host.json", "secrets.json", "credentials.json", ".credentials.json", "credentials",
]);
const SECRET_PREFIXES = ["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519", "id_xmss"] as const;
const SECRET_EXTENSIONS: ReadonlySet<string> = new Set([
  ".pem", ".key", ".p12", ".pfx", ".jks", ".keystore", ".kdbx", ".ppk", ".keychain", ".keychain-db", ".agekey",
]);
const ENV_ALLOWED: ReadonlySet<string> = new Set([".env.example", ".env.sample", ".env.template"]);

/** Windows ignores trailing dots and spaces and an alternate stream name, so they are dropped before comparing. */
const normalizeSegment = (raw: string): string => (raw.split(":")[0] ?? "").replace(/[. ]+$/, "").toLowerCase();

/** Whether any part of the path names a credential store, a key file or a dotenv file. */
export function isSecretUploadPath(target: string): boolean {
  const parts = target.split(/[\\/]+/).map(normalizeSegment).filter((part) => part.length > 0);
  return parts.some((part, index) => {
    if (SECRET_DIRS.has(part) || SECRET_FILES.has(part) || SECRET_PREFIXES.some((prefix) => part.startsWith(prefix))) return true;
    if (part === ".config" && SECRET_CONFIG_DIRS.has(parts[index + 1] ?? "")) return true;
    if ((part === ".env" || part.startsWith(".env.")) && !ENV_ALLOWED.has(part)) return true;
    return SECRET_EXTENSIONS.has(path.extname(part));
  });
}

const contains = (parent: string, child: string): boolean => {
  const relative = path.relative(parent, child);
  return relative === "" || (relative !== ".." && !relative.startsWith(`..${path.sep}`) && !path.isAbsolute(relative));
};

export type UploadDirectoryCheck = { readonly ok: true; readonly directory: string } | { readonly ok: false; readonly message: string };

/** Walks the directory without following links; answers its canonical path, or why it must not be uploaded. */
export async function checkUploadDirectory(
  requested: string,
  options: { readonly limits?: UploadDirectoryLimits; readonly home?: string; readonly expired?: () => boolean } = {},
): Promise<UploadDirectoryCheck> {
  const limits = options.limits ?? UPLOAD_DIRECTORY_LIMITS;
  const refuse = (message: string): UploadDirectoryCheck => ({ ok: false, message });
  try {
    const own = await fs.lstat(requested);
    if (own.isSymbolicLink()) return refuse("upload directory must not be a symbolic link.");
    if (!own.isDirectory()) return refuse("upload path must refer to a directory.");
    const directory = await fs.realpath(requested);
    if (isSecretUploadPath(requested) || isSecretUploadPath(directory)) return refuse("upload directory is a credential location.");
    const home = await fs.realpath(options.home ?? homedir()).catch(() => options.home ?? homedir());
    if (contains(directory, home)) return refuse("upload directory is too broad.");
    let files = 0;
    let entries = 0;
    let bytes = 0;
    const pending: Array<{ readonly at: string; readonly depth: number }> = [{ at: directory, depth: 0 }];
    for (let next = pending.pop(); next !== undefined; next = pending.pop()) {
      for await (const entry of await fs.opendir(next.at)) {
        if (options.expired?.() === true) return refuse("the deadline passed while the upload directory was checked.");
        entries += 1;
        if (entries > limits.maxEntries) return refuse(`upload directory holds more than ${limits.maxEntries} entries.`);
        const at = path.join(next.at, entry.name);
        const stat = await fs.lstat(at);
        if (stat.isSymbolicLink()) return refuse("upload directory contains a symbolic link.");
        if (isSecretUploadPath(entry.name) || isSecretUploadPath(path.relative(directory, at))) return refuse("upload directory contains a credential file or folder.");
        if (stat.isDirectory()) {
          if (next.depth + 1 > limits.maxDepth) return refuse(`upload directory is nested deeper than ${limits.maxDepth} folders.`);
          pending.push({ at, depth: next.depth + 1 });
          continue;
        }
        if (!stat.isFile()) return refuse("upload directory contains something other than files and folders.");
        files += 1;
        bytes += stat.size;
        if (files > limits.maxFiles) return refuse(`upload directory holds more than ${limits.maxFiles} files.`);
        if (bytes > limits.maxTotalBytes) return refuse(`upload directory is larger than ${limits.maxTotalBytes} bytes.`);
        await fs.access(at, fs.constants.R_OK);
      }
    }
    return files === 0 ? refuse("upload directory holds no files.") : { ok: true, directory };
  } catch {
    return refuse("upload directory does not exist or is not readable.");
  }
}
