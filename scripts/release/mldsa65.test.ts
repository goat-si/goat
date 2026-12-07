import assert from "node:assert/strict";
import { generateKeyPairSync } from "node:crypto";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import {
  DEFAULT_MLDSA65_SIGNING_KEY_ENV, MAX_MLDSA65_SIG_FILE_BYTES, SHA256SUMS_MLDSA65_SIG_FILE,
  resolveMldsa65Signing, signMlDsa65Base64, verifyMlDsa65Base64, writeMldsa65SumsSignature,
} from "./mldsa65.ts";
import * as publish from "./publish-release.ts";

const pair = (type: "ml-dsa-65" | "ed25519") => {
  const keys = type === "ml-dsa-65" ? generateKeyPairSync("ml-dsa-65") : generateKeyPairSync("ed25519");
  return {
    priv: keys.privateKey.export({ type: "pkcs8", format: "pem" }).toString(),
    pub: keys.publicKey.export({ type: "spki", format: "pem" }).toString(),
  };
};

async function withDir(run: (dir: string) => Promise<void>): Promise<void> {
  const dir = await mkdtemp(join(tmpdir(), "goat2-mldsa65-"));
  try {
    await run(dir);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
}

describe("ML-DSA-65 SHA256SUMS signing (R4-PQ-1)", () => {
  it("signs exactly when the public key is committed and refuses every inconsistent setup", async () => {
    await withDir(async (dir) => {
      const a = pair("ml-dsa-65");
      const b = pair("ml-dsa-65");
      const committed = join(dir, "release-mldsa65-public-key.pem");
      await writeFile(committed, a.pub, "utf8");
      const ed = join(dir, "ed25519.pem");
      await writeFile(ed, pair("ed25519").pub, "utf8");
      const env = (priv?: string) => (priv === undefined ? {} : { [DEFAULT_MLDSA65_SIGNING_KEY_ENV]: priv });
      const base = { channel: "nightly" as const, production: true };

      await assert.rejects(() => resolveMldsa65Signing({ ...base, publicKeyFile: committed, env: env() }), /Missing ML-DSA-65 signing private key/u);
      await assert.rejects(() => resolveMldsa65Signing({ ...base, publicKeyFile: committed, env: env(b.priv) }), /does not match/u);
      await assert.rejects(() => resolveMldsa65Signing({ ...base, env: env(a.priv) }), /no ML-DSA-65 release public key/u);
      await assert.rejects(() => resolveMldsa65Signing({ ...base, publicKeyFile: ed, env: env(a.priv) }), /Expected ML-DSA-65 public key/u);
      await assert.rejects(() => resolveMldsa65Signing({ ...base, channel: "stable", env: env() }), /Stable releases need the ML-DSA-65 release key/u);
      // A dry run without the secret signs nothing; a nightly without the key is the transition.
      assert.equal(await resolveMldsa65Signing({ ...base, production: false, publicKeyFile: committed, env: env() }), undefined);
      assert.equal(await resolveMldsa65Signing({ ...base, env: env() }), undefined);

      const signing = await resolveMldsa65Signing({ ...base, publicKeyFile: committed, env: env(a.priv) });
      assert.ok(signing !== undefined);
      const sums = "a".repeat(64) + "  goat2-host-linux-x64.tar.gz\n";
      const path = await writeMldsa65SumsSignature(dir, sums, signing);
      assert.equal(path, join(dir, SHA256SUMS_MLDSA65_SIG_FILE));
      const text = await readFile(join(dir, SHA256SUMS_MLDSA65_SIG_FILE), "utf8");
      assert.match(text, /^[A-Za-z0-9+/]{4412}\n$/u);
      assert.equal(verifyMlDsa65Base64(Buffer.from(sums), text, a.pub), true);
      assert.equal(verifyMlDsa65Base64(Buffer.from(sums), text, b.pub), false);
      assert.equal(verifyMlDsa65Base64(Buffer.from(sums + " "), text, a.pub), false);
      // Not signing removes a stale signature from an earlier run.
      assert.equal(await writeMldsa65SumsSignature(dir, sums, undefined), undefined);
      await assert.rejects(() => readFile(join(dir, SHA256SUMS_MLDSA65_SIG_FILE)), /ENOENT/u);
    });
  });

  it("checks signature text as strictly as goat2-host", () => {
    const a = pair("ml-dsa-65");
    const data = Buffer.from("sums");
    const sig = signMlDsa65Base64(data, a.priv);
    assert.equal(verifyMlDsa65Base64(data, sig, a.pub), true);
    assert.equal(verifyMlDsa65Base64(data, sig + "\n", a.pub), true);
    for (const bad of [sig + "\n\n", " " + sig, sig.slice(0, 64) + "\n" + sig.slice(64), sig.slice(0, -4), ""]) {
      assert.equal(verifyMlDsa65Base64(data, bad, a.pub), false);
    }
  });

  it("verifies the Rust verifier's interop fixture both ways (Node/OpenSSL <-> RustCrypto ml-dsa)", async () => {
    const fx = JSON.parse(await readFile(new URL("../../crates/goat2-host-service/src/update/tests/mldsa65_interop.json", import.meta.url), "utf8")) as Record<string, string>;
    const sums = Buffer.from(fx["sha256sums"] ?? "", "utf8");
    const pub = fx["publicKeyPem"] ?? "";
    assert.equal(fx["context"], "goat2-release-sha256sums-v1");
    assert.equal(verifyMlDsa65Base64(sums, (fx["rustDeterministicSignatureBase64"] ?? "") + "\n", pub), true);
    assert.equal(verifyMlDsa65Base64(sums, (fx["nodeSignatureBase64"] ?? "") + "\n", pub), true);
    assert.equal(verifyMlDsa65Base64(Buffer.from("other"), (fx["rustDeterministicSignatureBase64"] ?? "") + "\n", pub), false);
  });

  it("keeps publish-release.ts's copies of the file name and size bound equal", () => {
    assert.equal(publish.SHA256SUMS_MLDSA65_SIG_FILE, SHA256SUMS_MLDSA65_SIG_FILE);
    assert.equal(publish.MAX_MLDSA65_SIG_FILE_BYTES, MAX_MLDSA65_SIG_FILE_BYTES);
  });
});
