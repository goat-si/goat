// Offline ML-DSA-65 release keypair for host update signatures (lane R4-UPDATE-MLDSA, docs/RELEASE.md section 6).
// Writes the private key (PKCS#8 PEM, mode 0600) and the public key (SPKI PEM, the file committed as
// RELEASE_MLDSA65_PUBLIC_KEY_REPO_PATH) to files that must not exist yet, after checking that the pair signs and
// verifies with the release context the way goat2-host does. Prints neither key. Needs Node with ML-DSA (24.7+).
//
//   node scripts/release/mldsa65-keygen.ts --private-key-out ~/goat2-mldsa65-private.pem \
//     --public-key-out crates/goat2-host-service/src/update/release-mldsa65-public-key.pem
import { generateKeyPairSync } from "node:crypto";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import NodeProcess from "node:process";
import { deriveMlDsa65PublicKeyPem, signMlDsa65Base64, verifyMlDsa65Base64 } from "./mldsa65.ts";

/** The repository this script lives in: a private key is never written inside it. */
const REPO_ROOT = NodePath.resolve(import.meta.dirname, "..", "..");

/** Whether `child` is `parent` or below it, by whole path segments (a folder named `..keys` is inside). */
function inside(parent: string, child: string): boolean {
  const rel = NodePath.relative(parent, child);
  return rel === "" || (rel !== ".." && !rel.startsWith(`..${NodePath.sep}`) && !NodePath.isAbsolute(rel));
}

/** `file` with its existing parent folder resolved through symlinks (`realpath`). */
function realFile(file: string): string {
  return NodePath.join(NodeFS.realpathSync(NodePath.dirname(file)), NodePath.basename(file));
}

/**
 * Generates and writes one keypair. Refuses a private key path inside `repoRoot`, an existing file at either path
 * (`wx`), and a pair that does not round-trip; on a failed public key write the private key file is removed again.
 */
export function writeMldsa65Keypair(input: {
  readonly privateKeyFile: string;
  readonly publicKeyFile: string;
  readonly repoRoot?: string;
}): { readonly publicKeyPem: string } {
  // Both through realpath, so a symlink outside pointing into the repository is caught too.
  const privateKeyFile = realFile(NodePath.resolve(input.privateKeyFile));
  const publicKeyFile = realFile(NodePath.resolve(input.publicKeyFile));
  if (inside(NodeFS.realpathSync(NodePath.resolve(input.repoRoot ?? REPO_ROOT)), privateKeyFile)) {
    throw new Error("Refusing to write the ML-DSA-65 private key inside the repository: choose a path outside it.");
  }
  if (privateKeyFile === publicKeyFile) throw new Error("The private and public key paths must differ.");
  const { privateKey, publicKey } = generateKeyPairSync("ml-dsa-65");
  const privateKeyPem = privateKey.export({ type: "pkcs8", format: "pem" }).toString();
  const publicKeyPem = `${publicKey.export({ type: "spki", format: "pem" }).toString().trim()}\n`;
  if (`${deriveMlDsa65PublicKeyPem(privateKeyPem)}\n` !== publicKeyPem) {
    throw new Error("Generated ML-DSA-65 public key does not match its private key.");
  }
  const probe = Buffer.from("goat2-mldsa65-keygen-self-check\n", "utf8");
  if (!verifyMlDsa65Base64(probe, signMlDsa65Base64(probe, privateKeyPem), publicKeyPem)) {
    throw new Error("Generated ML-DSA-65 keypair failed its sign/verify self-check.");
  }
  NodeFS.writeFileSync(privateKeyFile, privateKeyPem, { flag: "wx", mode: 0o600 });
  try {
    NodeFS.writeFileSync(publicKeyFile, publicKeyPem, { flag: "wx", mode: 0o644 });
  } catch (error) {
    NodeFS.rmSync(privateKeyFile, { force: true });
    throw error;
  }
  return { publicKeyPem };
}

function main(argv: readonly string[]): void {
  const values = new Map<string, string>();
  for (let i = 0; i < argv.length; i += 2) {
    const flag = argv[i] ?? "";
    const value = argv[i + 1];
    if (!["--private-key-out", "--public-key-out"].includes(flag) || value === undefined) {
      throw new Error(`Unknown or incomplete option: ${flag}`);
    }
    values.set(flag, value);
  }
  const privateKeyFile = values.get("--private-key-out");
  const publicKeyFile = values.get("--public-key-out");
  if (privateKeyFile === undefined || publicKeyFile === undefined) {
    throw new Error("Usage: mldsa65-keygen.ts --private-key-out <file outside the repo> --public-key-out <file>");
  }
  writeMldsa65Keypair({ privateKeyFile, publicKeyFile });
  NodeProcess.stdout.write(
    `mldsa65-keygen: wrote the private key (0600) and ${NodePath.relative(NodeProcess.cwd(), NodePath.resolve(publicKeyFile))}. Next: docs/RELEASE.md section 6, steps 2-3.\n`,
  );
}

if (import.meta.main) {
  try {
    main(NodeProcess.argv.slice(2));
  } catch (error: unknown) {
    NodeProcess.stderr.write(`mldsa65-keygen: ${error instanceof Error ? error.message : String(error)}\n`);
    NodeProcess.exit(1);
  }
}
