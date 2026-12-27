import { createHash } from "node:crypto";
import { gzipSync } from "node:zlib";
import { describe, expect, it } from "vitest";
import {
  ensureOfficePack,
  verifiedPackBytes,
  type OfficePackDeps,
  type OfficePackFileSpec,
  type OfficePackStorage,
} from "./officePackStore.ts";

const hash = (bytes: Uint8Array) => createHash("sha256").update(bytes).digest("hex");

function packFile(name: string, seed: number, size = 40_000, encoding: "gzip" | "identity" = "gzip") {
  const raw = new Uint8Array(size).map((_, index) => (index * seed + (index >> 7)) & 0xff);
  const packed = encoding === "gzip" ? new Uint8Array(gzipSync(raw)) : raw;
  const sha256 = hash(raw);
  const spec: OfficePackFileSpec = {
    name,
    asset: `${sha256}.${encoding === "gzip" ? "gz" : "bin"}`,
    sha256,
    bytes: raw.length,
    downloadBytes: packed.length,
    encoding,
  };
  return { raw, packed, spec };
}

function memoryStorage(capacity = Infinity) {
  const files = new Map<string, Uint8Array<ArrayBuffer>>();
  const used = () => [...files.values()].reduce((sum, bytes) => sum + bytes.length, 0);
  const storage: OfficePackStorage = {
    names: async () => [...files.keys()],
    read: async (name) => {
      const bytes = files.get(name);
      return bytes ? new Blob([bytes]) : undefined;
    },
    write: async (name, offset, bytes) => {
      const before = files.get(name)?.slice(0, offset) ?? new Uint8Array(0);
      if (used() - (files.get(name)?.length ?? 0) + before.length + bytes.length > capacity) {
        throw new DOMException("full", "QuotaExceededError");
      }
      const next = new Uint8Array(before.length + bytes.length);
      next.set(before);
      next.set(bytes, before.length);
      files.set(name, next);
    },
    remove: async (name) => void files.delete(name),
  };
  return { files, storage };
}

/** A release server. `cutAfter` ends the next answer early, as a dropped connection does. */
function server(files: readonly ReturnType<typeof packFile>[], options: { readonly ranges?: boolean } = {}) {
  const bodies = new Map(files.map((file) => [file.spec.asset, file.packed]));
  const requests: { readonly asset: string; readonly range: string | undefined }[] = [];
  const state: { cutAfter: number | undefined } = { cutAfter: undefined };
  const fetch: OfficePackDeps["fetch"] = async (asset, { headers }) => {
    requests.push({ asset, range: headers.range });
    const body = bodies.get(asset);
    if (!body) return new Response(null, { status: 404 });
    const offset = options.ranges === false ? 0 : Number(/^bytes=(\d+)-$/.exec(headers.range ?? "")?.[1] ?? 0);
    const rest = body.slice(offset);
    const cut = state.cutAfter;
    state.cutAfter = undefined;
    const stream = new ReadableStream<Uint8Array>({
      start(controller) {
        controller.enqueue(cut === undefined ? rest : rest.slice(0, cut));
        if (cut === undefined) controller.close();
      },
      pull(controller) {
        if (cut !== undefined) controller.error(new TypeError("network error"));
      },
    });
    return offset > 0
      ? new Response(stream, { status: 206, headers: { "content-range": `bytes ${offset}-${body.length - 1}/${body.length}` } })
      : new Response(stream, { status: 200, headers: { "content-length": String(body.length) } });
  };
  return { bodies, requests, state, fetch };
}

const wasm = packFile("engine.wasm", 7);
const font = packFile("font.otf.zst", 13, 9_000, "identity");
const specs = [wasm.spec, font.spec];
const keep = new Set(specs.map((spec) => spec.sha256));
const live = () => new AbortController().signal;
const quiet = () => undefined;

async function contents(files: Readonly<Record<string, Blob>>, name: string) {
  return new Uint8Array(await files[name]!.arrayBuffer());
}

describe("ensureOfficePack", () => {
  it("downloads a pack once, then serves it with no request at all", async () => {
    const release = server([wasm, font]);
    const { storage, files } = memoryStorage();
    const progress: number[] = [];
    const total = wasm.packed.length + font.packed.length;
    const first = await ensureOfficePack(specs, keep, { storage, fetch: release.fetch }, live(), (received, of) => {
      expect(of).toBe(total);
      progress.push(received);
    });
    expect(first.saved).toBe(true);
    expect(await contents(first.files, "engine.wasm")).toEqual(wasm.raw);
    expect(await contents(first.files, "font.otf.zst")).toEqual(font.raw);
    expect(progress).toEqual([...progress].sort((a, b) => a - b));
    expect(progress.at(-1)).toBe(total);
    expect([...files.keys()].sort()).toEqual([...keep].sort());

    const offline: OfficePackDeps["fetch"] = () => Promise.reject(new TypeError("offline"));
    const second = await ensureOfficePack(specs, keep, { storage, fetch: offline }, live(), quiet);
    expect(await contents(second.files, "engine.wasm")).toEqual(wasm.raw);
    expect(release.requests).toHaveLength(2);
  });

  it("refuses a file whose content is not the pinned one, and keeps nothing of it", async () => {
    const release = server([wasm]);
    release.bodies.set(wasm.spec.asset, new Uint8Array(gzipSync(wasm.raw.map((byte) => byte ^ 1))));
    const { storage, files } = memoryStorage();
    const deps = { storage, fetch: release.fetch };
    await expect(ensureOfficePack([wasm.spec], keep, deps, live(), quiet)).rejects.toMatchObject({ code: "office-pack-damaged" });
    expect(files.size).toBe(0);

    release.bodies.set(wasm.spec.asset, wasm.packed);
    const retried = await ensureOfficePack([wasm.spec], keep, deps, live(), quiet);
    expect(await contents(retried.files, "engine.wasm")).toEqual(wasm.raw);
    expect(release.requests.map((request) => request.range)).toEqual([undefined, undefined]);
  });

  it("stops a file that unpacks beyond its pinned size", async () => {
    const release = server([wasm]);
    release.bodies.set(wasm.spec.asset, new Uint8Array(gzipSync(new Uint8Array(20 * 1024 * 1024))));
    const { storage } = memoryStorage();
    await expect(
      ensureOfficePack([wasm.spec], keep, { storage, fetch: release.fetch }, live(), quiet),
    ).rejects.toMatchObject({ code: "office-pack-damaged" });
  });

  it("continues an interrupted download where it stopped", async () => {
    const release = server([wasm]);
    release.state.cutAfter = 100;
    const { storage, files } = memoryStorage();
    const deps = { storage, fetch: release.fetch };
    await expect(ensureOfficePack([wasm.spec], keep, deps, live(), quiet)).rejects.toMatchObject({ code: "office-pack-interrupted" });
    expect(files.get(`${wasm.spec.sha256}.part`)).toHaveLength(100);

    const retried = await ensureOfficePack([wasm.spec], keep, deps, live(), quiet);
    expect(release.requests.map((request) => request.range)).toEqual([undefined, "bytes=100-"]);
    expect(await contents(retried.files, "engine.wasm")).toEqual(wasm.raw);
    expect([...files.keys()]).toEqual([wasm.spec.sha256]);
  });

  it("starts the file again when the server cannot continue it", async () => {
    const release = server([wasm], { ranges: false });
    release.state.cutAfter = 100;
    const { storage } = memoryStorage();
    const deps = { storage, fetch: release.fetch };
    await expect(ensureOfficePack([wasm.spec], keep, deps, live(), quiet)).rejects.toMatchObject({ code: "office-pack-interrupted" });
    const retried = await ensureOfficePack([wasm.spec], keep, deps, live(), quiet);
    expect(await contents(retried.files, "engine.wasm")).toEqual(wasm.raw);
  });

  it("counts a server that goes quiet as interrupted", async () => {
    const fetch: OfficePackDeps["fetch"] = async () => new Response(new ReadableStream({}), { status: 200 });
    await expect(
      ensureOfficePack([wasm.spec], keep, { storage: memoryStorage().storage, fetch, stallMs: 20 }, live(), quiet),
    ).rejects.toMatchObject({ code: "office-pack-interrupted" });
  });

  it("tells offline from a release that has no such file", async () => {
    const never: OfficePackDeps["fetch"] = () => new Promise(() => undefined);
    await expect(
      Promise.race([
        ensureOfficePack([wasm.spec], keep, { storage: memoryStorage().storage, fetch: never, stallMs: 20 }, live(), quiet),
        new Promise((resolve) => setTimeout(resolve, 2_000, "still waiting")),
      ]),
    ).rejects.toMatchObject({ code: "office-pack-offline" });
    const { storage } = memoryStorage();
    const run = (fetch: OfficePackDeps["fetch"]) => ensureOfficePack([wasm.spec], keep, { storage, fetch }, live(), quiet);
    await expect(run(() => Promise.reject(new TypeError("offline")))).rejects.toMatchObject({ code: "office-pack-offline" });
    await expect(run(async () => new Response(null, { status: 502 }))).rejects.toMatchObject({ code: "office-pack-offline" });
    await expect(run(async () => new Response(null, { status: 404 }))).rejects.toMatchObject({ code: "office-pack-unavailable" });
  });

  it("still answers verified files on a full disk, and says they were not kept", async () => {
    const release = server([wasm, font]);
    const { storage, files } = memoryStorage(12_000);
    const result = await ensureOfficePack(specs, keep, { storage, fetch: release.fetch }, live(), quiet);
    expect(result.saved).toBe(false);
    expect(await contents(result.files, "engine.wasm")).toEqual(wasm.raw);
    expect(await contents(result.files, "font.otf.zst")).toEqual(font.raw);
    expect([...files.keys()]).toEqual([font.spec.sha256]);
  });

  it("works from memory in a browser without private storage", async () => {
    const result = await ensureOfficePack(specs, keep, { storage: undefined, fetch: server([wasm, font]).fetch }, live(), quiet);
    expect(result.saved).toBe(false);
    expect(await contents(result.files, "engine.wasm")).toEqual(wasm.raw);
  });

  it("removes an older version's files only once the current pack is complete", async () => {
    const release = server([wasm]);
    const { storage, files } = memoryStorage();
    const old = "0".repeat(64);
    files.set(old, new Uint8Array(5));
    files.set(`${old}.part`, new Uint8Array(5));
    files.set(font.spec.sha256, font.raw);
    release.state.cutAfter = 10;
    const deps = { storage, fetch: release.fetch };
    await expect(ensureOfficePack([wasm.spec], keep, deps, live(), quiet)).rejects.toThrow();
    expect(files.has(old)).toBe(true);
    await ensureOfficePack([wasm.spec], keep, deps, live(), quiet);
    expect([...files.keys()].sort()).toEqual([wasm.spec.sha256, font.spec.sha256].sort());
  });

  it("stops when cancelled and keeps the part for the next try", async () => {
    const controller = new AbortController();
    const { storage, files } = memoryStorage();
    const fetch: OfficePackDeps["fetch"] = async () =>
      new Response(new ReadableStream({ start: (stream) => stream.enqueue(wasm.packed.slice(0, 50)) }), { status: 200 });
    const run = ensureOfficePack([wasm.spec], keep, { storage, fetch, stallMs: 50 }, controller.signal, (received) => {
      if (received === 50) controller.abort();
    });
    await expect(run).rejects.toMatchObject({ name: "AbortError" });
    expect(files.get(`${wasm.spec.sha256}.part`)).toHaveLength(50);
  });
});

describe("verifiedPackBytes", () => {
  it("answers the bytes only when they are the pinned ones", async () => {
    expect(await verifiedPackBytes(wasm.spec, new Blob([wasm.raw]))).toEqual(wasm.raw);
    const changed = wasm.raw.slice();
    changed[5]! ^= 1;
    expect(await verifiedPackBytes(wasm.spec, new Blob([changed]))).toBeUndefined();
    expect(await verifiedPackBytes(wasm.spec, new Blob([wasm.raw.slice(1)]))).toBeUndefined();
  });
});
