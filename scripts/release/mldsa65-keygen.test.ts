import assert from "node:assert/strict";
import { mkdir, mkdtemp, readFile, rm, stat, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import { writeMldsa65Keypair } from "./mldsa65-keygen.ts";
import { deriveMlDsa65PublicKeyPem, normalizeMlDsa65PublicKeyPem, signMlDsa65Base64, verifyMlDsa65Base64 } from "./mldsa65.ts";

async function withDir(run: (dir: string) => Promise<void>): Promise<void> {
  const dir = await mkdtemp(join(tmpdir(), "goat2-mldsa65-keygen-"));
  try {
    await run(dir);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
}

describe("mldsa65-keygen", () => {
  it("writes a 0600 private key and a matching public key that sign and verify with the release context", async () => {
    await withDir(async (dir) => {
      const privateKeyFile = join(dir, "private.pem");
      const publicKeyFile = join(dir, "public.pem");
      await mkdir(join(dir, "repo"));
      const { publicKeyPem } = writeMldsa65Keypair({ privateKeyFile, publicKeyFile, repoRoot: join(dir, "repo") });
      const privatePem = await readFile(privateKeyFile, "utf8");
      const publicPem = await readFile(publicKeyFile, "utf8");
      assert.equal(publicPem, publicKeyPem);
      assert.match(publicPem, /^-----BEGIN PUBLIC KEY-----\n[\s\S]+\n-----END PUBLIC KEY-----\n$/);
      assert.equal(normalizeMlDsa65PublicKeyPem(publicPem), deriveMlDsa65PublicKeyPem(privatePem));
      assert.equal((await stat(privateKeyFile)).mode & 0o777, 0o600);
      const sums = Buffer.from("00  goat2-host-linux-x64.tar.gz\n");
      assert.ok(verifyMlDsa65Base64(sums, signMlDsa65Base64(sums, privatePem), publicPem));
    });
  });

  it("refuses to overwrite a key or to put the private key inside the repository", async () => {
    await withDir(async (dir) => {
      await mkdir(join(dir, "repo", "..keys"), { recursive: true });
      const existing = join(dir, "existing.pem");
      await writeFile(existing, "keep me");
      assert.throws(() => writeMldsa65Keypair({ privateKeyFile: existing, publicKeyFile: join(dir, "p.pem"), repoRoot: join(dir, "repo") }));
      assert.equal(await readFile(existing, "utf8"), "keep me");
      // Public path taken: the private key written first is removed again.
      const fresh = join(dir, "fresh-private.pem");
      assert.throws(() => writeMldsa65Keypair({ privateKeyFile: fresh, publicKeyFile: existing, repoRoot: join(dir, "repo") }));
      await assert.rejects(stat(fresh));
      assert.throws(
        () => writeMldsa65Keypair({ privateKeyFile: join(dir, "repo", "k.pem"), publicKeyFile: join(dir, "x.pem"), repoRoot: join(dir, "repo") }),
        /inside the repository/,
      );
      // A folder whose name starts with ".." is still inside, and so is a symlink from outside into the repository.
      assert.throws(
        () => writeMldsa65Keypair({ privateKeyFile: join(dir, "repo", "..keys", "k.pem"), publicKeyFile: join(dir, "y.pem"), repoRoot: join(dir, "repo") }),
        /inside the repository/,
      );
      await symlink(join(dir, "repo", "..keys"), join(dir, "outside-link"));
      assert.throws(
        () => writeMldsa65Keypair({ privateKeyFile: join(dir, "outside-link", "k.pem"), publicKeyFile: join(dir, "z.pem"), repoRoot: join(dir, "repo") }),
        /inside the repository/,
      );
      await assert.rejects(stat(join(dir, "repo", "..keys", "k.pem")));
    });
  });
});
