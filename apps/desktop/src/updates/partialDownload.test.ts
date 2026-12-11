import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readdirSync, renameSync, statSync, writeFileSync } from "node:fs";
import { mkdtemp, readdir, readFile, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, it } from "node:test";
import { createElectronUpdaterAdapter } from "./ElectronUpdaterAdapter.ts";

const tempDirs: string[] = [];
async function makeTempDir(): Promise<string> {
  const dir = await mkdtemp(join(tmpdir(), "updater-partial-"));
  tempDirs.push(dir);
  return dir;
}
afterEach(async () => { for (const dir of tempDirs.splice(0)) await rm(dir, { recursive: true, force: true }); });
function sha256Hex(content: Buffer): string { return createHash("sha256").update(content).digest("hex"); }
function chunkedResponse(chunks: readonly Uint8Array[]): Response {
  return new Response(new ReadableStream({ start(controller) { for (const chunk of chunks) controller.enqueue(chunk); controller.close(); } }));
}

describe("partial download safety", () => {
  it("never writes beyond the signed feed size", async () => {
    const dir = await makeTempDir();
    const cacheDir = join(dir, "cache");
    const payload = Buffer.from("abcdefgh");
    const manifest = { version: "1.3.0", url: "https://updates.example.com/a.zip", sha256: sha256Hex(payload), size: payload.length, fileName: "a.zip" };
    const adapter = createElectronUpdaterAdapter({ currentVersion: "1.0.0", cacheDir, feedBaseUrl: "https://updates.example.com/desktop", fetch: async (input) => String(input).endsWith(".json") ? new Response(JSON.stringify(manifest)) : chunkedResponse([Buffer.from("abcdefghEXCESS")]) });
    let largest = 0;
    adapter.on("download-progress", () => {
      const part = requirePart();
      largest = Math.max(largest, statSync(join(cacheDir, part)).size);
    });
    function requirePart(): string { return requireEntries().find((name) => name.endsWith(".part")) ?? "missing"; }
    function requireEntries(): string[] { return readdirSync(cacheDir); }
    await adapter.checkForUpdates();
    await assert.rejects(() => adapter.downloadUpdate());
    assert.ok(largest <= payload.length, `partial reached ${largest} bytes`);
  });

  it("stops writing if the partial path is replaced between chunks", async () => {
    const dir = await makeTempDir();
    const cacheDir = join(dir, "cache");
    const payload = Buffer.from("abcdefgh");
    const manifest = { version: "1.3.0", url: "https://updates.example.com/a.zip", sha256: sha256Hex(payload), size: payload.length, fileName: "a.zip" };
    const adapter = createElectronUpdaterAdapter({ currentVersion: "1.0.0", cacheDir, feedBaseUrl: "https://updates.example.com/desktop", fetch: async (input) => String(input).endsWith(".json") ? new Response(JSON.stringify(manifest)) : chunkedResponse([payload.subarray(0, 4), payload.subarray(4)]) });
    const oldPath = join(dir, "original");
    let swapped = false;
    adapter.on("download-progress", () => {
      if (swapped) return;
      const part = readdirSync(cacheDir).find((name) => name.endsWith(".part"));
      assert.ok(part);
      renameSync(join(cacheDir, part), oldPath);
      writeFileSync(join(cacheDir, part), "replacement");
      swapped = true;
    });
    await adapter.checkForUpdates();
    await assert.rejects(() => adapter.downloadUpdate());
    assert.equal(statSync(oldPath).size, 4);
  });

  it("does not follow a substituted partial symlink when resuming", async () => {
    const dir = await makeTempDir();
    const cacheDir = join(dir, "cache");
    const target = join(dir, "target");
    const payload = Buffer.from("abcdefgh");
    await writeFile(target, "untouched");
    const manifest = { version: "1.3.0", url: "https://updates.example.com/a.zip", sha256: sha256Hex(payload), size: payload.length, fileName: "a.zip" };
    let attempt = 0;
    const adapter = createElectronUpdaterAdapter({ currentVersion: "1.0.0", cacheDir, feedBaseUrl: "https://updates.example.com/desktop", fetch: async (input) => {
      if (String(input).endsWith(".json")) return new Response(JSON.stringify(manifest));
      if (++attempt === 1) {
        let sent = false;
        return new Response(new ReadableStream({ pull(controller) { if (!sent) { sent = true; controller.enqueue(payload.subarray(0, 4)); } else controller.error(new Error("offline")); } }));
      }
      const part = (await readdir(cacheDir)).find((name) => name.endsWith(".part"));
      assert.ok(part);
      await rm(join(cacheDir, part));
      await symlink(target, join(cacheDir, part));
      return new Response(payload.subarray(4), { status: 206, headers: { "content-range": "bytes 4-7/8" } });
    } });
    await adapter.checkForUpdates();
    await assert.rejects(() => adapter.downloadUpdate(), /offline/);
    await assert.rejects(() => adapter.downloadUpdate());
    assert.equal(await readFile(target, "utf8"), "untouched");
  });

  it("rejects a resumed response with a different validator", async () => {
    const dir = await makeTempDir();
    const payload = Buffer.from("abcdefgh");
    const manifest = { version: "1.3.0", url: "https://updates.example.com/a.zip", sha256: sha256Hex(payload), size: payload.length, fileName: "a.zip" };
    let attempt = 0;
    const adapter = createElectronUpdaterAdapter({ currentVersion: "1.0.0", cacheDir: join(dir, "cache"), feedBaseUrl: "https://updates.example.com/desktop", fetch: async (input) => {
      if (String(input).endsWith(".json")) return new Response(JSON.stringify(manifest));
      if (++attempt === 1) {
        let sent = false;
        return new Response(new ReadableStream({ pull(controller) { if (!sent) { sent = true; controller.enqueue(payload.subarray(0, 4)); } else controller.error(new Error("offline")); } }), { headers: { etag: '"original"' } });
      }
      return new Response(payload.subarray(4), { status: 206, headers: { "content-range": "bytes 4-7/8", etag: '"changed"' } });
    } });
    await adapter.checkForUpdates();
    await assert.rejects(() => adapter.downloadUpdate(), /offline/);
    await assert.rejects(() => adapter.downloadUpdate());
  });
});
