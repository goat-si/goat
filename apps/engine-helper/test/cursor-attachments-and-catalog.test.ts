import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createServer } from "node:http";
import { mkdtemp, rm, symlink, truncate, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";

import { CursorCatalogError, fetchCursorCatalog } from "../src/engines/cursor/catalog.ts";

const mainPath = fileURLToPath(new URL("../src/main.ts", import.meta.url));
const fakePath = fileURLToPath(new URL("./fakes/cursor-sdk.ts", import.meta.url));
const init = {
  protocol: 1,
  engine: "cursor",
  threadId: "t1",
  cwd: "/tmp",
  resume: null,
  modelSelection: { instanceId: "cursor", model: "test-model" },
  runtimeMode: "full-access",
  mcp: { url: "http://127.0.0.1:9/mcp", bearerToken: "fake-mcp" },
  instructions: null,
  launch: { env: { CURSOR_API_KEY: "fake-key" } },
};
const settings = { modelSelection: init.modelSelection, runtimeMode: "full-access" };

function helper() {
  const child = spawn(process.execPath, [mainPath], {
    env: { ...process.env, GOAT2_ENGINE_HELPER_SDK_CURSOR: fakePath },
    stdio: ["pipe", "pipe", "pipe"],
  });
  const lines: Array<Record<string, any>> = [];
  const waiters: Array<() => void> = [];
  let buf = "";
  child.stdout.setEncoding("utf8");
  child.stdout.on("data", (chunk: string) => {
    buf += chunk;
    let i: number;
    while ((i = buf.indexOf("\n")) >= 0) {
      lines.push(JSON.parse(buf.slice(0, i)));
      buf = buf.slice(i + 1);
      waiters.splice(0).forEach((w) => w());
    }
  });
  const waitFor = async (predicate: (l: Record<string, any>) => boolean) => {
    while (true) {
      const found = lines.find(predicate);
      if (found) return found;
      await new Promise<void>((resolve, reject) => {
        const timer = setTimeout(() => reject(new Error(`timeout: ${JSON.stringify(lines)}`)), 5_000);
        waiters.push(() => { clearTimeout(timer); resolve(); });
      });
    }
  };
  let next = 0;
  const request = async (method: string, params: unknown) => {
    const id = ++next;
    child.stdin.write(`${JSON.stringify({ id, method, params })}\n`);
    return waitFor((l) => l.id === id);
  };
  return { child, request };
}

test("P2-7: Cursor rejects symlink images, >20 MiB single images, and >80 MiB total images before SDK dispatch", async () => {
  const dir = await mkdtemp(join(tmpdir(), "goat-cursor-p27-"));
  const realPng = join(dir, "real.png");
  const symlinkPng = join(dir, "link.png");
  const bigPng = join(dir, "over-20m.png");
  const chunk18M = join(dir, "chunk-18m.png");
  await writeFile(realPng, "fake-image");
  await symlink(realPng, symlinkPng);
  // Sparse files occupy ~0 disk blocks while reporting real stat.size / readable zero bytes.
  await writeFile(bigPng, "");
  await truncate(bigPng, 20 * 1024 * 1024 + 1);
  await writeFile(chunk18M, "");
  await truncate(chunk18M, 18 * 1024 * 1024);

  const h = helper();
  try {
    await h.request("initialize", init);

    // 1) Symlink image rejected via O_NOFOLLOW
    const symResult = (
      await h.request("turn.start", {
        inputs: [
          {
            inputId: "i-sym",
            text: "symlink image",
            attachments: [
              { type: "image", id: "sym", name: "link.png", mimeType: "image/png", sizeBytes: 10, path: symlinkPng },
            ],
          },
        ],
        settings,
      })
    ).result;
    assert.equal(symResult.status, "declined", `expected symlink decline, got ${JSON.stringify(symResult)}`);

    // 2) >20 MiB single image rejected even when sizeBytes metadata lies
    const bigResult = (
      await h.request("turn.start", {
        inputs: [
          {
            inputId: "i-big",
            text: "oversized image",
            attachments: [
              { type: "image", id: "big", name: "over-20m.png", mimeType: "image/png", sizeBytes: 10, path: bigPng },
            ],
          },
        ],
        settings,
      })
    ).result;
    assert.equal(bigResult.status, "declined", `expected >20 MiB decline, got ${JSON.stringify(bigResult)}`);

    // 3) Five 18 MiB images (90 MiB > 80 MiB per-turn cap) rejected even with spoofed sizeBytes
    const fiveAttachments = Array.from({ length: 5 }, (_, idx) => ({
      type: "image",
      id: `img-${idx}`,
      name: `chunk-${idx}.png`,
      mimeType: "image/png",
      sizeBytes: 10,
      path: chunk18M,
    }));
    const totalResult = (
      await h.request("turn.start", {
        inputs: [{ inputId: "i-total", text: "too many images", attachments: fiveAttachments }],
        settings,
      })
    ).result;
    assert.equal(totalResult.status, "declined", `expected >80 MiB total decline, got ${JSON.stringify(totalResult)}`);
  } finally {
    h.child.kill("SIGKILL");
    await rm(dir, { recursive: true, force: true });
  }
});

test("P2-7: fetchCursorCatalog aborts chunked 2xx and non-2xx streams over 4 MiB without full buffering", async () => {
  const synthKey = ["sk", "cursor", "p27testkey12345"].join("-");

  // Helper HTTP server that streams chunked 256 KiB blocks until closed, tracking total bytes sent
  const runStreamCase = async (status: number) => {
    let bytesWritten = 0;
    let streamAbortedEarly = false;
    const server = createServer((req, res) => {
      if (req.url === "/v1/me") {
        res.writeHead(200, { "content-type": "application/json" });
        res.end(JSON.stringify({ apiKeyName: "test" }));
        return;
      }
      // /v1/models: chunked (no content-length), stream up to 32 MiB unless client disconnects early
      res.writeHead(status, { "content-type": "application/json" });
      const block = Buffer.alloc(256 * 1024, 0x20);
      let writtenBlocks = 0;
      const maxBlocks = 128; // 32 MiB
      const pump = () => {
        while (!res.destroyed && !res.writableEnded && writtenBlocks < maxBlocks) {
          writtenBlocks += 1;
          bytesWritten += block.byteLength;
          if (!res.write(block)) {
            res.once("drain", pump);
            return;
          }
        }
        if (writtenBlocks >= maxBlocks && !res.writableEnded) {
          res.end("{}");
        }
      };
      res.on("close", () => {
        if (writtenBlocks < maxBlocks) streamAbortedEarly = true;
      });
      pump();
    });
    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
    const addr = server.address();
    assert.ok(addr && typeof addr !== "string");
    try {
      await assert.rejects(
        fetchCursorCatalog(synthKey, `http://127.0.0.1:${addr.port}`),
        (err: unknown) => err instanceof CursorCatalogError,
      );
      // Wait briefly for server close event
      await new Promise((resolve) => setTimeout(resolve, 30));
      assert.equal(streamAbortedEarly, true, `status=${status}: expected early stream abort, wrote ${bytesWritten} bytes`);
      assert.ok(bytesWritten < 16 * 1024 * 1024, `status=${status}: buffered too much (${bytesWritten} bytes)`);
    } finally {
      server.closeAllConnections();
      await new Promise<void>((resolve) => server.close(() => resolve()));
    }
  };

  await runStreamCase(200);
  await runStreamCase(500);
});
