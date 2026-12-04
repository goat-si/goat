import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { lstat, mkdir, mkdtemp, readdir, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import { downloadPinned, fetchServerRuntime } from "./fetch-server-runtime.ts";
import { requiredServerArchiveEntries } from "./release-types.ts";

const sha256 = (bytes: Uint8Array): string => createHash("sha256").update(bytes).digest("hex");

async function tarGz(work: string, name: string, files: Record<string, string>): Promise<Uint8Array> {
  const src = join(work, `src-${name}`);
  for (const [rel, text] of Object.entries(files)) {
    await mkdir(join(src, rel, ".."), { recursive: true });
    await writeFile(join(src, rel), text, { mode: 0o755 });
  }
  const out = join(work, `${name}.tar.gz`);
  execFileSync("tar", ["-czf", out, "-C", src, ...Object.keys(files).map((rel) => rel.split("/")[0] ?? rel).filter((v, i, a) => a.indexOf(v) === i)]);
  return new Uint8Array(await readFile(out));
}

describe("fetch-server-runtime", () => {
  it("both installers require exactly the pieces the packager and verifier require", async () => {
    const scripts = join(import.meta.dirname, "..");
    const sh = await readFile(join(scripts, "install-goat2-server.sh"), "utf8");
    const shList = /^linux_server_pieces='([^']*)'$/mu.exec(sh)?.[1]?.split(" ") ?? [];
    assert.deepEqual(shList, [...requiredServerArchiveEntries("linux", "x64")]);
    assert.deepEqual(shList, [...requiredServerArchiveEntries("linux", "arm64")]);
    const ps1 = await readFile(join(scripts, "install-goat2-server.ps1"), "utf8");
    const psBody = /^\$windowsServerPieces = @\(([^)]*)\)$/mu.exec(ps1)?.[1] ?? "";
    const psList = [...psBody.matchAll(/'([^']*)'/gu)].map((m) => m[1]);
    assert.deepEqual(psList, [...requiredServerArchiveEntries("windows", "x64")]);
    assert.deepEqual(psList, [...requiredServerArchiveEntries("windows", "arm64")]);
  });

  it("refuses a download whose SHA-256 differs from the pin and keeps nothing", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-fetch-pin-"));
    try {
      const cache = join(work, "cache");
      const bytes = new TextEncoder().encode("tampered");
      await assert.rejects(
        () => downloadPinned({ url: "https://example.invalid/node.tar.gz", sha256: "0".repeat(64) }, cache, async () => bytes),
        /SHA-256 mismatch/u,
      );
      assert.deepEqual((await readdir(cache)).filter((n) => !n.startsWith(".")), []);
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });

  it("lays out Node and hc as the server archive expects", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-fetch-layout-"));
    try {
      const node = await tarGz(work, "node", { "node-v26.12.1-linux-x64/bin/node": "#!/bin/sh\n", "node-v26.12.1-linux-x64/LICENSE": "node\n" });
      const hc = await tarGz(work, "hc", { "herdr-core": "#!/bin/sh\n", LICENSE: "apache\n", "THIRD-PARTY-NOTICES": "n\n" });
      const files: Record<string, Uint8Array> = { "https://example.invalid/node-v26.12.1-linux-x64.tar.gz": node, "https://example.invalid/hc.tar.gz": hc };
      const out = join(work, "out");
      await fetchServerRuntime({
        platform: "linux", arch: "x64", outDir: out, cacheDir: join(work, "cache"),
        nodePin: { url: "https://example.invalid/node-v26.12.1-linux-x64.tar.gz", sha256: sha256(node) },
        hcPin: { url: "https://example.invalid/hc.tar.gz", sha256: sha256(hc) },
        fetchImpl: async (url) => files[url] ?? new Uint8Array(),
      });
      for (const rel of ["node/bin/node", "node/LICENSE", "hc", "herdr-core/LICENSE", "herdr-core/THIRD-PARTY-NOTICES"]) {
        assert.ok((await lstat(join(out, rel))).isFile(), rel);
      }
      assert.equal((await lstat(join(out, "hc"))).mode & 0o111, 0o111);
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });
});
