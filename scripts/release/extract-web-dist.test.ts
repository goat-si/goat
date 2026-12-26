import * as NodeAssert from "node:assert/strict";
import { createHash } from "node:crypto";
import { gzipSync } from "node:zlib";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import * as NodeTest from "node:test";

import { extractVerifiedWebDist } from "./extract-web-dist.ts";

function tarEntry(name: string, type: string, content = ""): Buffer {
  const header = Buffer.alloc(512);
  header.write(name, 0, 100, "utf8");
  header.write("0000644\0", 100, 8, "ascii");
  header.write("0000000\0", 108, 8, "ascii");
  header.write("0000000\0", 116, 8, "ascii");
  header.write(`${content.length.toString(8).padStart(11, "0")}\0`, 124, 12, "ascii");
  header.write("00000000000\0", 136, 12, "ascii");
  header[156] = type.charCodeAt(0) as number;
  header.write("ustar\0", 257, 6, "ascii");
  header.write("00", 263, 2, "ascii");
  header.write("        ", 148, 8, "ascii");
  let checksum = 0;
  for (const byte of header) checksum += byte;
  header.write(`${checksum.toString(8).padStart(6, "0")}\0 `, 148, 8, "ascii");
  const body = Buffer.from(content, "utf8");
  const padding = Buffer.alloc((512 - (body.length % 512)) % 512);
  return Buffer.concat([header, body, padding]);
}

function tarGz(entries: readonly [string, string, string][]): Buffer {
  return gzipSync(Buffer.concat([...entries.map(([name, type, content]) => tarEntry(name, type, content)), Buffer.alloc(1024)]));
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

