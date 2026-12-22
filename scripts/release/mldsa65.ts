// ML-DSA-65 (FIPS 204) second signature over SHA256SUMS (lane R4-PQ-1). Hosts verify it with the key compiled into
// goat2-host (crates/goat2-host-service/src/update/pq.rs EMBEDDED_RELEASE_MLDSA65_PUBLIC_KEY_PEM, read from
// RELEASE_MLDSA65_PUBLIC_KEY_REPO_PATH): a release signs with ML-DSA-65 exactly when that file is committed.
import { createPrivateKey, createPublicKey, sign, verify } from "node:crypto";
import { readFile, rm, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { normalizePem, type ReleaseChannel } from "./release-types.ts";

export const DEFAULT_MLDSA65_SIGNING_KEY_ENV = "GOAT2_RELEASE_MLDSA65_PRIVATE_KEY";
export const SHA256SUMS_MLDSA65_SIG_FILE = "SHA256SUMS.mldsa65.sig";
export const RELEASE_MLDSA65_CONTEXT = "goat2-release-sha256sums-v1";
export const RELEASE_MLDSA65_PUBLIC_KEY_REPO_PATH = "crates/goat2-host-service/src/update/release-mldsa65-public-key.pem";
export const MLDSA65_SIGNATURE_BYTES = 3309;
export const MAX_MLDSA65_SIG_FILE_BYTES = 8 * 1024;

function mlDsa65Key<T extends { readonly asymmetricKeyType?: string }>(key: T, what: string): T {
  if (key.asymmetricKeyType !== "ml-dsa-65") {
    throw new Error(`Expected ML-DSA-65 ${what} key, got ${String(key.asymmetricKeyType)}`);
  }
  return key;
}

const context = (text: string = RELEASE_MLDSA65_CONTEXT): Buffer => Buffer.from(text, "utf8");

/** Canonical one-line base64 of the ML-DSA-65 signature (FIPS 204 pure, by default the SHA256SUMS context) over `data`. */
export function signMlDsa65Base64(data: Uint8Array, rawPrivateKeyPem: string, contextText?: string): string {
  const key = mlDsa65Key(createPrivateKey(normalizePem(rawPrivateKeyPem)), "private");
  return sign(null, data, { key, context: context(contextText) }).toString("base64");
}

export function deriveMlDsa65PublicKeyPem(rawPrivateKeyPem: string): string {
  const key = mlDsa65Key(createPrivateKey(normalizePem(rawPrivateKeyPem)), "private");
  return createPublicKey(key).export({ type: "spki", format: "pem" }).toString().trim();
}

export function normalizeMlDsa65PublicKeyPem(publicKeyRaw: string): string {
  const key = mlDsa65Key(createPublicKey(normalizePem(publicKeyRaw)), "public");
  return key.export({ type: "spki", format: "pem" }).toString().trim();
}

/** Verifies a signature file's text the way goat2-host does: canonical base64 of exactly 3309 bytes, release context. */
export function verifyMlDsa65Base64(data: Uint8Array, signatureText: string, publicKeyPem: string): boolean {
  const key = mlDsa65Key(createPublicKey(normalizePem(publicKeyPem)), "public");
  const text = signatureText.endsWith("\r\n") ? signatureText.slice(0, -2) : signatureText.endsWith("\n") ? signatureText.slice(0, -1) : signatureText;
  const sig = Buffer.from(text, "base64");
  if (sig.length !== MLDSA65_SIGNATURE_BYTES || sig.toString("base64") !== text) return false;
  return verify(null, data, { key, context: context() }, sig);
}

export interface Mldsa65Signing {
  readonly publicKeyPem: string;
  readonly privateKeyPem: string;
}

/**
 * Whether this release signs SHA256SUMS with ML-DSA-65, settled before anything is written. `publicKeyFile` is the
 * committed key (RELEASE_MLDSA65_PUBLIC_KEY_REPO_PATH) when the release commit has one. Refuses: a committed key without
 * the secret (production) or with another key's secret, a secret without a committed key, and a production stable
 * release without the key. A dry run without the secret signs nothing.
 */
export async function resolveMldsa65Signing(input: {
  readonly publicKeyFile?: string | undefined;
  readonly signingKeyEnv?: string | undefined;
  readonly env: Readonly<Record<string, string | undefined>>;
  readonly channel: ReleaseChannel;
  readonly production: boolean;
}): Promise<Mldsa65Signing | undefined> {
  const envName = input.signingKeyEnv ?? DEFAULT_MLDSA65_SIGNING_KEY_ENV;
  const privateKeyPem = input.env[envName]?.trim() ?? "";
  if (input.publicKeyFile === undefined) {
    if (privateKeyPem.length > 0) {
      throw new Error(
        `${envName} is set but this commit has no ML-DSA-65 release public key (${RELEASE_MLDSA65_PUBLIC_KEY_REPO_PATH}): its binaries would not trust the signature. Commit the public key first.`,
      );
    }
    if (input.channel === "stable" && input.production) {
      throw new Error(`Stable releases need the ML-DSA-65 release key: commit ${RELEASE_MLDSA65_PUBLIC_KEY_REPO_PATH} and set ${envName}.`);
    }
    return undefined;
  }
  let rawPub: string;
  try {
    rawPub = await readFile(resolve(input.publicKeyFile), "utf8");
  } catch {
    throw new Error(`Unable to read --mldsa65-public-key-file: ${input.publicKeyFile}`);
  }
  const publicKeyPem = normalizeMlDsa65PublicKeyPem(rawPub);
  if (privateKeyPem.length === 0) {
    if (input.production) {
      throw new Error(
        `Missing ML-DSA-65 signing private key in environment variable ${envName}: this commit's binaries trust ${input.publicKeyFile}, so a release without an ML-DSA-65 SHA256SUMS signature would never install.`,
      );
    }
    return undefined;
  }
  if (deriveMlDsa65PublicKeyPem(privateKeyPem) !== publicKeyPem) {
    throw new Error(`ML-DSA-65 signing private key does not match ${input.publicKeyFile}.`);
  }
  return { publicKeyPem, privateKeyPem };
}

/**
 * Writes `<dir>/SHA256SUMS.mldsa65.sig` over the exact SHA256SUMS text and checks the file as goat2-host will, or
 * removes a stale one when this release does not sign. Returns the path when written.
 */
export async function writeMldsa65SumsSignature(dir: string, sha256SumsText: string, signing: Mldsa65Signing | undefined): Promise<string | undefined> {
  const path = join(dir, SHA256SUMS_MLDSA65_SIG_FILE);
  if (signing === undefined) {
    await rm(path, { force: true });
    return undefined;
  }
  const sums = Buffer.from(sha256SumsText, "utf8");
  await writeFile(path, `${signMlDsa65Base64(sums, signing.privateKeyPem)}\n`, "utf8");
  if (!verifyMlDsa65Base64(sums, await readFile(path, "utf8"), signing.publicKeyPem)) {
    throw new Error(`ML-DSA-65 signature self-verification failed for ${SHA256SUMS_MLDSA65_SIG_FILE}.`);
  }
  return path;
}

/**
 * Publish-time ML-DSA-65 continuity (R4-PQ-1), run from the workflow's own commit (never the candidate's scripts):
 * once the protected branch carries the key, every release must be signed with it, and the newest published release
 * of the channel must verify under the same key, so neither an older commit nor a changed key can strand hosts that
 * pinned it. Rotation needs a dedicated transition (R4-PQ-2) and is refused here.
 */
export function checkMldsa65PublishContinuity(input: {
  readonly trustedPublicKeyPem: string | undefined;
  readonly candidate: { readonly sums: Uint8Array; readonly signature: string | undefined };
  readonly previous: { readonly tag: string; readonly sums: Uint8Array; readonly signature: string | undefined } | undefined;
}): void {
  const { trustedPublicKeyPem: key, candidate, previous } = input;
  if (key === undefined) {
    if (previous?.signature !== undefined) {
      throw new Error(`${previous.tag} carries ${SHA256SUMS_MLDSA65_SIG_FILE} but this workflow commit has no ML-DSA-65 release key: refusing to turn ML-DSA-65 off.`);
    }
    return;
  }
  const pem = normalizeMlDsa65PublicKeyPem(key);
  if (candidate.signature === undefined) {
    throw new Error(`Missing ${SHA256SUMS_MLDSA65_SIG_FILE}: hosts built with the ML-DSA-65 release key refuse releases without it.`);
  }
  if (!verifyMlDsa65Base64(candidate.sums, candidate.signature, pem)) {
    throw new Error(`${SHA256SUMS_MLDSA65_SIG_FILE} does not verify under the protected ML-DSA-65 release key.`);
  }
  if (previous?.signature !== undefined && !verifyMlDsa65Base64(previous.sums, previous.signature, pem)) {
    throw new Error(`The ML-DSA-65 release key changed since ${previous.tag}: hosts that installed it would refuse this release (key rotation is not supported yet).`);
  }
}
