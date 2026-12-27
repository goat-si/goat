import { md5, sha1 } from "@noble/hashes/legacy.js";
import { sha256 } from "@noble/hashes/sha2.js";
import { bytesToHex, utf8ToBytes } from "@noble/hashes/utils.js";

/** Whether a diff anchor's digest names the file at path: SHA-256 on GitHub now, MD5 before, SHA-1 on GitLab. */
export function pullRequestDiffPathMatches(digest: string, path: string): boolean {
  const bytes = utf8ToBytes(path);
  const hash = digest.length === 32 ? md5 : digest.length === 40 ? sha1 : sha256;
  return digest === bytesToHex(hash(bytes));
}
