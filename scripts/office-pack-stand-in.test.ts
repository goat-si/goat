// The desktop relay against the stand-in release server over real HTTP: the path a packaged app takes, minus Electron.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { once } from "node:events";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import type { AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { serveOfficePackAsset } from "../apps/desktop/src/electron/officePackRelay.ts";
import { createOfficePackStandIn } from "./office-pack-stand-in.ts";

test("the relay reads, resumes and reports failures from a release server", async () => {
  const dir = mkdtempSync(join(tmpdir(), "goat2-office-stand-in-"));
  const body = Buffer.alloc(200_000, "goat");
  const name = `${createHash("sha256").update(body).digest("hex")}.bin`;
  const tag = `office-pack-office-${"1".repeat(16)}`;
  mkdirSync(join(dir, tag));
  writeFileSync(join(dir, tag, name), body);
  writeFileSync(join(dir, "office-packs.json"), JSON.stringify({ schema: 1, assets: { [name]: { tag } } }));
  const server = createOfficePackStandIn(dir).listen(0, "127.0.0.1");
  try {
    await once(server, "listening");
    const baseUrl = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
    const mode = (value: string) => fetch(`${baseUrl}/__mode/${value}`).then((response) => response.text());
    const get = (range?: string) =>
      serveOfficePackAsset(new Request(`goat2-dev://app/office-packs/${name}`, range ? { headers: { range } } : {}), {
        assetDirectory: dir,
        baseUrl,
        fetch: (url, init) => fetch(url, init),
      });

    const whole = await get();
    assert.equal(whole.status, 200);
    assert.deepEqual(Buffer.from(await whole.arrayBuffer()), body);
    const rest = await get("bytes=150000-");
    assert.equal(rest.status, 206);
    assert.equal(rest.headers.get("content-range"), "bytes 150000-199999/200000");
    assert.deepEqual(Buffer.from(await rest.arrayBuffer()), body.subarray(150_000));

    await mode("cut");
    await assert.rejects(async () => (await get()).arrayBuffer());
    await mode("offline");
    assert.equal((await get()).status, 502);
    await mode("missing");
    assert.equal((await get()).status, 404);
    await mode("tamper");
    assert.notDeepEqual(Buffer.from(await (await get()).arrayBuffer()), body);
  } finally {
    server.closeAllConnections();
    server.close();
    rmSync(dir, { recursive: true, force: true });
  }
});
