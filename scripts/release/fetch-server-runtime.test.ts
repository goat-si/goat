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

async function zipFiles(work: string, name: string, files: Record<string, string>): Promise<Uint8Array> {
  const src = join(work, `zipsrc-${name}`);
  for (const [rel, text] of Object.entries(files)) {
    await mkdir(join(src, rel, ".."), { recursive: true });
    await writeFile(join(src, rel), text, { mode: 0o755 });
  }
  const out = join(work, `${name}.zip`);
  execFileSync("zip", ["-rq", out, "."], { cwd: src });
  return new Uint8Array(await readFile(out));
}

describe("fetch-server-runtime", () => {
  it("both installers require exactly the pieces the packager and verifier require", async () => {
    const scripts = join(import.meta.dirname, "..");
    const sh = await readFile(join(scripts, "install-goat2-server.sh"), "utf8");
    const linuxList = /^linux_server_pieces='([^']*)'$/mu.exec(sh)?.[1]?.split(" ") ?? [];
    assert.deepEqual(linuxList, [...requiredServerArchiveEntries("linux", "x64")]);
    assert.deepEqual(linuxList, [...requiredServerArchiveEntries("linux", "arm64")]);
    const darwinList = /^darwin_server_pieces='([^']*)'$/mu.exec(sh)?.[1]?.split(" ") ?? [];
    assert.deepEqual(darwinList, [...requiredServerArchiveEntries("darwin", "arm64")]);
    const ps1 = await readFile(join(scripts, "install-goat2-server.ps1"), "utf8");
    const psBody = /^\$windowsServerPieces = @\(([^)]*)\)$/mu.exec(ps1)?.[1] ?? "";
    const psList = [...psBody.matchAll(/'([^']*)'/gu)].map((m) => m[1]);
    const speechBody = /^\$speechServerPieces = @\(([^)]*)\)$/mu.exec(ps1)?.[1] ?? "";
    const speechList = [...speechBody.matchAll(/'([^']*)'/gu)].map((m) => m[1]);
    assert.deepEqual([...psList, ...speechList], [...requiredServerArchiveEntries("windows", "x64")]);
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

  it("lays out Node, hc, and ONNX Runtime as the Linux, Windows, and macOS server archives expect", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-fetch-layout-"));
    try {
      const node = await tarGz(work, "node", { "node-v26.12.1-linux-x64/bin/node": "#!/bin/sh\n", "node-v26.12.1-linux-x64/LICENSE": "node\n" });
      const hc = await tarGz(work, "hc", { "herdr-core": "#!/bin/sh\n", LICENSE: "apache\n", "THIRD-PARTY-NOTICES": "n\n" });
      const ort = await zipFiles(work, "ort", {
        "runtimes/linux-x64/native/libonnxruntime.so": "elf-stub",
        "runtimes/win-x64/native/onnxruntime.dll": "pe-stub",
      });
      const winNode = await zipFiles(work, "win-node", { "node-v26.12.1-win-x64/node.exe": "pe-node", "node-v26.12.1-win-x64/LICENSE": "node\n" });
      const winHc = await zipFiles(work, "win-hc", {
        "herdr-core.exe": "pe-hc",
        "conpty/conpty.dll": "pe-conpty",
        "conpty/x64/OpenConsole.exe": "pe-oc",
        LICENSE: "apache\n",
        "THIRD-PARTY-NOTICES/herdr-core.txt": "n\n",
      });
      const files: Record<string, Uint8Array> = {
        "https://example.invalid/node-v26.12.1-linux-x64.tar.gz": node,
        "https://example.invalid/hc.tar.gz": hc,
        "https://example.invalid/ort.nupkg": ort,
        "https://example.invalid/node-v26.12.1-win-x64.zip": winNode,
        "https://example.invalid/hc-win.zip": winHc,
      };
      const outLinux = join(work, "out-linux");
      await fetchServerRuntime({
        platform: "linux", arch: "x64", outDir: outLinux, cacheDir: join(work, "cache"),
        nodePin: { url: "https://example.invalid/node-v26.12.1-linux-x64.tar.gz", sha256: sha256(node) },
        hcPin: { url: "https://example.invalid/hc.tar.gz", sha256: sha256(hc) },
        ortPin: { url: "https://example.invalid/ort.nupkg", sha256: sha256(ort) },
        fetchImpl: async (url) => files[url] ?? new Uint8Array(),
      });
      for (const rel of ["node/bin/node", "node/LICENSE", "hc", "herdr-core/LICENSE", "herdr-core/THIRD-PARTY-NOTICES", "libonnxruntime.so"]) {
        assert.ok((await lstat(join(outLinux, rel))).isFile(), rel);
      }
      assert.equal((await lstat(join(outLinux, "hc"))).mode & 0o111, 0o111);

      const outWin = join(work, "out-win");
      await fetchServerRuntime({
        platform: "windows", arch: "x64", outDir: outWin, cacheDir: join(work, "cache"),
        nodePin: { url: "https://example.invalid/node-v26.12.1-win-x64.zip", sha256: sha256(winNode) },
        hcPin: { url: "https://example.invalid/hc-win.zip", sha256: sha256(winHc) },
        ortPin: { url: "https://example.invalid/ort.nupkg", sha256: sha256(ort) },
        fetchImpl: async (url) => files[url] ?? new Uint8Array(),
      });
      for (const rel of ["node/node.exe", "node/LICENSE", "hc.exe", "conpty/conpty.dll", "conpty/x64/OpenConsole.exe", "herdr-core/LICENSE", "herdr-core/THIRD-PARTY-NOTICES/herdr-core.txt", "onnxruntime.dll"]) {
        assert.ok((await lstat(join(outWin, rel))).isFile(), rel);
      }

      const outMac = join(work, "out-mac");
      await fetchServerRuntime({
        platform: "darwin", arch: "arm64", outDir: outMac, cacheDir: join(work, "cache"),
        nodePin: { url: "https://example.invalid/node-v26.12.1-linux-x64.tar.gz", sha256: sha256(node) },
        hcPin: { url: "https://example.invalid/hc.tar.gz", sha256: sha256(hc) },
        fetchImpl: async (url) => files[url] ?? new Uint8Array(),
      });
      for (const rel of ["node/bin/node", "node/LICENSE", "hc", "herdr-core/LICENSE", "herdr-core/THIRD-PARTY-NOTICES"]) {
        assert.ok((await lstat(join(outMac, rel))).isFile(), rel);
      }
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });
});
