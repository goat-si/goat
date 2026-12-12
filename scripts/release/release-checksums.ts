import { readdir, readFile, rm, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { SHA256SUMS_MLDSA65_SIG_FILE } from "./mldsa65.ts";
import { formatSha256Sums, hashFile, parseSha256Sums, type Sha256SumEntry } from "./release-types.ts";

export const RELEASE_PUBLIC_KEY_ASSET = "release-public-key.pem";

export async function writeReleaseChecksums(dir: string, publicKeyPem?: string) {
  const publicKeyPath = join(dir, RELEASE_PUBLIC_KEY_ASSET);
  if (publicKeyPem !== undefined) {
    await writeFile(publicKeyPath, `${publicKeyPem}\n`, "utf8");
  } else {
    await rm(publicKeyPath, { force: true });
  }

  const entries: Sha256SumEntry[] = [];
  for (const entry of await readdir(dir, { withFileTypes: true })) {
    if (entry.name === "SHA256SUMS" || entry.name === "SHA256SUMS.sig" || entry.name === SHA256SUMS_MLDSA65_SIG_FILE) continue;
    if (!entry.isFile() || entry.isSymbolicLink()) throw new Error(`Release directory contains non-regular file entry: ${entry.name}`);
    entries.push({ name: entry.name, sha256: (await hashFile(join(dir, entry.name))).sha256 });
  }
  const contents = formatSha256Sums(entries);
  const path = join(dir, "SHA256SUMS");
  await writeFile(path, contents, "utf8");
  const readBack = await readFile(path, "utf8");
  if (readBack !== contents || parseSha256Sums(readBack).length !== entries.length) {
    throw new Error("SHA256SUMS read-back verification failed.");
  }
  return { sha256SumsPath: path, sha256SumsContent: readBack };
}

export function renderChecksumVerification(assets: readonly Sha256SumEntry[]): string[] {
  const lines = ["", "## Checksum Verification", ""];
  const publicKey = assets.find((asset) => asset.name === RELEASE_PUBLIC_KEY_ASSET);
  if (publicKey && assets.some((asset) => asset.name === "SHA256SUMS.sig")) {
    lines.push(
      "Download `release-public-key.pem`, `SHA256SUMS`, `SHA256SUMS.sig` and the artifact into the same directory.",
      `The public key file's SHA-256 is \`${publicKey.sha256}\`. For independent verification, compare with a release key you already trust.`,
      "Use OpenSSL 3 (on macOS, install `openssl@3` and put its `bin` directory on your PATH).",
      "",
      "```bash",
      "openssl base64 -d -in SHA256SUMS.sig -out SHA256SUMS.sig.raw &&",
      "  openssl pkeyutl -verify -pubin -inkey release-public-key.pem -rawin -in SHA256SUMS -sigfile SHA256SUMS.sig.raw",
      "```",
      "",
      "After the signature verifies, check your downloaded artifact(s):",
      "",
    );
  }
  lines.push(
    "```bash",
    "shasum -a 256 -c SHA256SUMS --ignore-missing",
    "# or on Linux:",
    "sha256sum -c SHA256SUMS --ignore-missing",
    "```",
    "",
  );
  return lines;
}
