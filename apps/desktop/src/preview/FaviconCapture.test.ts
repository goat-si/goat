import { test } from "node:test";
import assert from "node:assert/strict";
import { captureFavicon } from "./FaviconCapture.ts";

const png = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+/aXkAAAAASUVORK5CYII=", "base64");
const output = `data:image/png;base64,${png.toString("base64")}`;

function fixture(persistent = true) {
  let fetches = 0;
  let nativeCalls = 0;
  let fallbackCalls = 0;
  let empty = false;
  const session = {
    isPersistent: () => persistent,
    fetch: async () => { fetches++; return new Response(png, { headers: { "content-type": "image/png" } }); },
  };
  const webContents = {
    session,
    executeJavaScriptInIsolatedWorld: async () => { fallbackCalls++; return output; },
  } as unknown as Electron.WebContents;
  const image = { isEmpty: () => empty, getSize: () => ({ width: 1, height: 1 }), resize() { return this; }, toDataURL: () => output };
  const nativeImage = { createFromBuffer: () => { nativeCalls++; return image; } } as unknown as Pick<typeof import("electron").nativeImage, "createFromBuffer">;
  const run = (candidate: string, signal = new AbortController().signal) => captureFavicon({ webContents, pageUrl: "https://page.example/", candidates: [candidate], signal, nativeImage });
  return { run, counts: () => ({ fetches, nativeCalls, fallbackCalls }), setEmpty: () => { empty = true; }, setPersistent: (value: boolean) => { persistent = value; } };
}

test("cache hits update LRU and capacity evicts the oldest", async () => {
  const f = fixture();
  const url = (n: number) => `https://icons.example/${n}`;
  for (let n = 0; n < 128; n++) assert.equal((await f.run(url(n))).kind, "captured");
  await f.run(url(0));
  await f.run(url(128));
  await f.run(url(0));
  assert.equal(f.counts().fetches, 129);
  await f.run(url(1));
  assert.equal(f.counts().fetches, 130);
  assert.equal(f.counts().nativeCalls, 130);
  assert.equal(f.counts().fallbackCalls, 0);
});

test("ephemeral sessions neither read nor populate shared entries", async () => {
  const persistent = fixture();
  const ephemeral = fixture(false);
  const url = "https://icons.example/private-test";
  await persistent.run(url);
  await ephemeral.run(url);
  await ephemeral.run(url);
  assert.equal(ephemeral.counts().fetches, 2);
  assert.equal(persistent.counts().fetches, 1);
});

test("native empty falls back; invalid and cancelled input never decodes", async () => {
  const f = fixture(false);
  f.setEmpty();
  assert.equal((await f.run("https://icons.example/empty")).kind, "captured");
  assert.equal(f.counts().fallbackCalls, 1);
  assert.equal((await f.run("data:image/svg+xml,%3Csvg%3E%3C/svg%3E")).kind, "none");
  const large = Buffer.from(png); large.writeUInt32BE(2000, 16); large.writeUInt32BE(2000, 20);
  assert.equal((await f.run(`data:image/png;base64,${large.toString("base64")}`)).kind, "none");
  const controller = new AbortController(); controller.abort();
  assert.equal((await f.run("https://icons.example/abort", controller.signal)).kind, "none");
  assert.equal(f.counts().nativeCalls, 1);
});


test("cache is bypassed when the same session becomes non-persistent", async () => {
  const f = fixture();
  const url = "https://icons.example/privacy-toggle";
  await f.run(url);
  f.setPersistent(false);
  await f.run(url);
  await f.run("https://icons.example/privacy-write");
  f.setPersistent(true);
  await f.run("https://icons.example/privacy-write");
  assert.equal(f.counts().fetches, 4);
});

test("same-origin requests with credentials are never cached", async () => {
  const f = fixture();
  await f.run("https://page.example/favicon.ico");
  await f.run("https://page.example/favicon.ico");
  assert.equal(f.counts().fetches, 2);
});

test("byte limits and non-image MIME prevent native decoding", async () => {
  const f = fixture(false);
  const oversized = Buffer.alloc(100_001).toString("base64");
  assert.equal((await f.run(`data:image/png;base64,${oversized}`)).kind, "none");
  assert.equal((await f.run(`data:text/plain;base64,${png.toString("base64")}`)).kind, "none");
  assert.equal(f.counts().nativeCalls, 0);
});

test("returns none without throwing when webContents is destroyed between favicon candidates", async () => {
  let destroyed = false;
  const session = {
    isPersistent: () => false,
    fetch: async () => {
      destroyed = true;
      return new Response(null, { status: 404 });
    },
  };
  const webContents = {
    isDestroyed: () => destroyed,
    get session() {
      if (destroyed) throw new TypeError("Object has been destroyed");
      return session;
    },
  } as unknown as Electron.WebContents;
  const result = await captureFavicon({
    webContents,
    pageUrl: "https://page.example/",
    candidates: ["https://icons.example/missing-1.png", "https://icons.example/missing-2.png"],
    signal: new AbortController().signal,
  });
  assert.deepEqual(result, { kind: "none" });
});
