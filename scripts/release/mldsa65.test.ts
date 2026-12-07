import assert from "node:assert/strict";
import { generateKeyPairSync } from "node:crypto";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import {
  DEFAULT_MLDSA65_SIGNING_KEY_ENV, MAX_MLDSA65_SIG_FILE_BYTES, SHA256SUMS_MLDSA65_SIG_FILE,
  checkMldsa65PublishContinuity, resolveMldsa65Signing, signMlDsa65Base64, verifyMlDsa65Base64, writeMldsa65SumsSignature,
} from "./mldsa65.ts";
import { runMldsa65PublishGuard } from "./mldsa65-publish-guard.ts";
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

describe("ML-DSA-65 publish continuity gate (R4-PQ-1)", () => {
  const A = pair("ml-dsa-65");
  const B = pair("ml-dsa-65");
  const sums = Buffer.from("b".repeat(64) + "  goat2-host-linux-x64.tar.gz\n");
  const oldSums = Buffer.from("c".repeat(64) + "  goat2-host-linux-x64.tar.gz\n");
  const signed = (data: Buffer, priv: string) => signMlDsa65Base64(data, priv) + "\n";

  it("requires the protected key on every release and refuses a changed key or turning it off", () => {
    const prevA = { tag: "goat2-v0.1.0-nightly.20261210.1", sums: oldSums, signature: signed(oldSums, A.priv) };
    const prevB = { ...prevA, signature: signed(oldSums, B.priv) };
    const ok = (trusted: string | undefined, signature: string | undefined, previous: typeof prevA | undefined) =>
      checkMldsa65PublishContinuity({ trustedPublicKeyPem: trusted, candidate: { sums, signature }, previous });
    ok(A.pub, signed(sums, A.priv), prevA);
    ok(A.pub, signed(sums, A.priv), undefined); // first signed release
    ok(A.pub, signed(sums, A.priv), { ...prevA, signature: undefined }); // activation after Ed25519-only nightlies
    ok(undefined, undefined, { ...prevA, signature: undefined }); // the transition, before the key exists
    assert.throws(() => ok(A.pub, undefined, prevA), /Missing SHA256SUMS\.mldsa65\.sig/u); // an older commit's build
    assert.throws(() => ok(A.pub, undefined, undefined), /Missing SHA256SUMS\.mldsa65\.sig/u);
    assert.throws(() => ok(A.pub, signed(sums, B.priv), prevA), /does not verify under the protected/u); // key B release
    assert.throws(() => ok(A.pub, signed(oldSums, A.priv), prevA), /does not verify/u); // another release's signature
    assert.throws(() => ok(A.pub, "not base64!", prevA), /does not verify/u);
    assert.throws(() => ok(B.pub, signed(sums, B.priv), prevA), /key changed since goat2-v0\.1\.0-nightly\.20261210\.1/u);
    assert.throws(() => ok(A.pub, signed(sums, A.priv), prevB), /key changed/u);
    assert.throws(() => ok(undefined, undefined, prevA), /refusing to turn ML-DSA-65 off/u);
  });

  it("stops a dispatch of a pre-ML-DSA commit after activation, reading the previous release from GitHub", async () => {
    await withDir(async (dir) => {
      await writeFile(join(dir, "SHA256SUMS"), sums);
      const assets = new Map<number, Uint8Array>([[70, oldSums], [71, Buffer.from(signed(oldSums, A.priv))]]);
      const client = {
        listReleases: async () => [
          { id: 7, tag_name: "goat2-v0.1.0-nightly.20261210.1", draft: false, prerelease: true, name: "GOAT 2 Nightly 0.1.0-nightly.20261210.1 (abc)" },
          { id: 8, tag_name: "goat2-v0.1.0-nightly.20261211.1", draft: true, prerelease: true, name: "draft" },
        ],
        listAssets: async (id: number) =>
          id === 7 ? [{ id: 70, name: "SHA256SUMS", size: oldSums.length }, { id: 71, name: SHA256SUMS_MLDSA65_SIG_FILE, size: 4413 }] : [],
        downloadAsset: async (id: number) => assets.get(id) ?? new Uint8Array(),
      } as unknown as publish.GitHubReleasesClient;
      const run = () => runMldsa65PublishGuard({ client, dir, channel: "nightly", tag: "goat2-v0.1.0-nightly.20261211.1", trustedPublicKeyPem: A.pub });
      await assert.rejects(run, /Missing SHA256SUMS\.mldsa65\.sig/u);
      await writeFile(join(dir, SHA256SUMS_MLDSA65_SIG_FILE), signed(sums, B.priv));
      await assert.rejects(run, /does not verify under the protected/u);
      await writeFile(join(dir, SHA256SUMS_MLDSA65_SIG_FILE), signed(sums, A.priv));
      await run();
    });
  });
});
