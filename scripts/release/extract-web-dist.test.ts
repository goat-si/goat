import * as NodeAssert from "node:assert/strict";
import * as NodeChild from "node:child_process";
import { createHash } from "node:crypto";
import { gzipSync } from "node:zlib";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import * as NodeProcess from "node:process";
import * as NodeTest from "node:test";
import { fileURLToPath } from "node:url";

import { extractVerifiedWebDist } from "./extract-web-dist.ts";

function tarEntry(name: string, type: string, content = "", corruptChecksum = false): Buffer {
  const header = Buffer.alloc(512);
  header.write(name, 0, 100, "utf8");
  header.write("0000644\0", 100, 8, "ascii");
  header.write("0000000\0", 108, 8, "ascii");
  header.write("0000000\0", 116, 8, "ascii");
  const contentBytes = Buffer.from(content, "utf8");
  header.write(`${contentBytes.length.toString(8).padStart(11, "0")}\0`, 124, 12, "ascii");
  header.write("00000000000\0", 136, 12, "ascii");
  header[156] = type.charCodeAt(0) as number;
  header.write("ustar\0", 257, 6, "ascii");
  header.write("00", 263, 2, "ascii");
  header.write("        ", 148, 8, "ascii");
  let checksum = 0;
  for (const byte of header) checksum += byte;
  header.write(`${checksum.toString(8).padStart(6, "0")}\0 `, 148, 8, "ascii");
  if (corruptChecksum) header[0] = (header[0] as number) ^ 1;
  const padding = Buffer.alloc((512 - (contentBytes.length % 512)) % 512);
  return Buffer.concat([header, contentBytes, padding]);
}

function tarGz(entries: readonly [string, string, string][]): Buffer {
  return gzipSync(Buffer.concat([...entries.map(([name, type, content]) => tarEntry(name, type, content)), Buffer.alloc(1024)]));
}

function paxPathRecord(path: string): string {
  let length = Buffer.byteLength(` path=${path}\n`, "utf8") + 1;
  for (;;) {
    const record = `${length} path=${path}\n`;
    const next = Buffer.byteLength(record, "utf8");
    if (next === length) return record;
    length = next;
  }
}

function runExtractor(args: readonly string[]) {
  return NodeChild.spawnSync(process.execPath, [fileURLToPath(new URL("./extract-web-dist.ts", import.meta.url)), ...args], {
    encoding: "utf8",
    timeout: 30_000,
    env: { PATH: NodeProcess.env.PATH ?? "/usr/bin:/bin" },
  });
}

async function withFixture(body: (dir: string) => Promise<void>): Promise<void> {
  const dir = await mkdtemp(join(tmpdir(), "goat2-web-dist-test-"));
  try { await body(dir); } finally { await rm(dir, { recursive: true, force: true }); }
}

NodeTest.test("extractVerifiedWebDist verifies and extracts only regular dist entries", async () => {
  await withFixture(async (dir) => {
    const archive = join(dir, "web.tar.gz");
    const bytes = tarGz([["dist/", "5", ""], ["dist/index.html", "0", "<html>ok</html>"], ["dist/app.js", "0", "console.log(1)\n"]]);
    await writeFile(archive, bytes);
    const sha256 = createHash("sha256").update(bytes).digest("hex");
    const output = join(dir, "web");
    await extractVerifiedWebDist({ archive, outputDir: output, sha256 });
    NodeAssert.equal(await readFile(join(output, "dist/index.html"), "utf8"), "<html>ok</html>");
  });
});
NodeTest.test("extractVerifiedWebDist rejects tar traversal and symlink entries", async () => {
  for (const entries of [
    [["../escape.txt", "0", "bad"]] as const,
    [["dist/link", "2", "index.html"]] as const,
    [["absolute.txt", "0", "bad"]] as const,
  ]) {
    await withFixture(async (dir) => {
      const archive = join(dir, "web.tar.gz");
      const bytes = tarGz(entries);
      await writeFile(archive, bytes);
      const sha256 = createHash("sha256").update(bytes).digest("hex");
      await NodeAssert.rejects(
        () => extractVerifiedWebDist({ archive, outputDir: join(dir, "web"), sha256 }),
        /unsafe tar path|unsupported type|outside dist/,
      );
    });
  }
});

NodeTest.test("extract-web-dist CLI supports bounded long paths and preserves the old output on rejection", async () => {
  await withFixture(async (dir) => {
    const archive = join(dir, "web.tar.gz");
    const paxPath = `dist/${"assets/".repeat(18)}pax-hashed-entry.js`;
    const gnuPath = `dist/${"chunks/".repeat(18)}gnu-long-entry.js`;
    const bytes = tarGz([
      ["dist/", "5", ""],
      ["dist/index.html", "0", "<html>ok</html>"],
      ["pax", "x", paxPathRecord(paxPath)],
      ["dist/payload", "0", "pax"],
      ["long-link", "L", `${gnuPath}\0`],
      ["dist/payload2", "0", "gnu"],
    ]);
    await writeFile(archive, bytes);
    const sha256 = createHash("sha256").update(bytes).digest("hex");
    const output = join(dir, "web");
    const result = runExtractor(["--archive", archive, "--output-dir", output, "--sha256", sha256]);
    NodeAssert.equal(result.status, 0, result.stdout + result.stderr);
    NodeAssert.equal(await readFile(join(output, paxPath), "utf8"), "pax");
    NodeAssert.equal(await readFile(join(output, gnuPath), "utf8"), "gnu");

    await writeFile(join(output, "sentinel.txt"), "keep");
    const traversal = tarGz([["../escape.txt", "0", "bad"]]);
    const traversalPath = join(dir, "traversal.tar.gz");
    await writeFile(traversalPath, traversal);
    const traversalSha = createHash("sha256").update(traversal).digest("hex");
    const rejected = runExtractor(["--archive", traversalPath, "--output-dir", output, "--sha256", traversalSha]);
    NodeAssert.notEqual(rejected.status, 0);
    NodeAssert.match(rejected.stderr, /unsafe tar path/);
    NodeAssert.equal(await readFile(join(output, "sentinel.txt"), "utf8"), "keep");
  });
});

NodeTest.test("extract-web-dist CLI rejects checksum, symlink, and decompression-limit attacks", async () => {
  await withFixture(async (dir) => {
    const cases = [
      { name: "checksum", bytes: gzipSync(Buffer.concat([tarEntry("dist/index.html", "0", "ok", true), Buffer.alloc(1024)])), pattern: /checksum mismatch/ },
      { name: "symlink", bytes: tarGz([["dist/", "5", ""], ["dist/index.html", "0", "ok"], ["dist/link", "2", "index.html"]]), pattern: /unsupported type/ },
    ];
    for (const item of cases) {
      const archive = join(dir, `${item.name}.tar.gz`);
      await writeFile(archive, item.bytes);
      const sha256 = createHash("sha256").update(item.bytes).digest("hex");
      const result = runExtractor(["--archive", archive, "--output-dir", join(dir, item.name), "--sha256", sha256]);
      NodeAssert.notEqual(result.status, 0, item.name);
      NodeAssert.match(result.stderr, item.pattern, item.name);
    }

    const bomb = tarGz([["dist/", "5", ""], ["dist/index.html", "0", "x".repeat(8192)]]);
    const bombPath = join(dir, "bomb.tar.gz");
    await writeFile(bombPath, bomb);
    const bombSha = createHash("sha256").update(bomb).digest("hex");
    const capped = runExtractor([
      "--archive", bombPath,
      "--output-dir", join(dir, "bomb"),
      "--sha256", bombSha,
      "--max-decompressed-bytes", "1024",
    ]);
    NodeAssert.notEqual(capped.status, 0);
    NodeAssert.match(capped.stderr, /decompressed tar exceeds/);

    const manyEntries = tarGz([["dist/", "5", ""], ["dist/index.html", "0", "ok"], ["dist/extra.js", "0", "extra"]]);
    const manyPath = join(dir, "many.tar.gz");
    await writeFile(manyPath, manyEntries);
    const manySha = createHash("sha256").update(manyEntries).digest("hex");
    const tooMany = runExtractor([
      "--archive", manyPath,
      "--output-dir", join(dir, "many"),
      "--sha256", manySha,
      "--max-entries", "2",
    ]);
    NodeAssert.notEqual(tooMany.status, 0);
    NodeAssert.match(tooMany.stderr, /tar entry count exceeds/);
  });
});

