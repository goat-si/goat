import assert from "node:assert/strict";
import { createHash, generateKeyPairSync, sign } from "node:crypto";
import { mkdtemp, readdir, readFile, rename, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { gzipSync } from "node:zlib";
import { createG2dtPatch } from "../../../../scripts/release/binary-delta.ts";
import {
  DELTA_MANIFEST_MLDSA65_CONTEXT, RELEASE_MLDSA65_PUBLIC_KEY_PEM, deltaManifestPayload, parseDeltaManifest, serializeDeltaManifest, type UnsignedDeltaManifest,
} from "./deltaManifest.ts";
import { DELTA_BASE_RECORD, deltasDisabled } from "./deltaOta.ts";
import { createElectronUpdaterAdapter, type ElectronUpdaterAdapterOptions } from "./ElectronUpdaterAdapter.ts";
import { parseDeltaFromManifest } from "./legacyDeltaG2d1.ts";
import { createCanonicalManifestPayload } from "./updateIntegrity.ts";

const sha256 = (bytes: Uint8Array): string => createHash("sha256").update(bytes).digest("hex");
const { publicKey, privateKey } = generateKeyPairSync("ed25519");
const PEM = publicKey.export({ type: "spki", format: "pem" }).toString();
const HOST = "https://updates.example";
const file = (version: string): string => `GOAT-${version}-linux-x64.tar.gz`;
const url = (version: string, name: string): string => `${HOST}/${version}/${name}`;

/** Installers that share most of their (incompressible) bytes. */
function installer(version: string): Buffer {
  const parts: Buffer[] = [Buffer.from(`installer ${version}`)];
  for (let i = 0; i < 2000; i += 1) parts.push(createHash("sha256").update(`block ${i}`).digest());
  return Buffer.concat(parts);
}

class Server {
  readonly routes = new Map<string, () => Response>();
  readonly requests: string[] = [];

  fetch: typeof globalThis.fetch = async (input) => {
    this.requests.push(String(input));
    return this.routes.get(String(input))?.() ?? new Response(null, { status: 404 });
  };

  serve(at: string, body: Uint8Array | string): void {
    this.routes.set(at, () => new Response(typeof body === "string" ? body : new Uint8Array(body)));
  }

  asked(end: string): number {
    return this.requests.filter((request) => request.endsWith(end)).length;
  }
}

function signManifest(manifest: UnsignedDeltaManifest, mldsa?: ReturnType<typeof generateKeyPairSync>["privateKey"]): string {
  const payload = deltaManifestPayload(manifest);
  return serializeDeltaManifest({
    ...manifest,
    ed25519Signature: sign(null, payload, privateKey).toString("base64"),
    ...(mldsa ? { mldsa65Signature: sign(null, payload, { key: mldsa, context: Buffer.from(DELTA_MANIFEST_MLDSA65_CONTEXT) }).toString("base64") } : {}),
  });
}

/** Publishes `version` with a patch from `from`; answers the manifest before signing and the patch. */
async function publish(server: Server, version: string, from: string): Promise<{ readonly manifest: UnsignedDeltaManifest; readonly patch: Buffer }> {
  const [base, target] = [installer(from), installer(version)];
  const { patch } = await createG2dtPatch(base, target);
  const patchName = `${file(version)}.from-goat2-v${from}.g2dt`;
  const manifest: UnsignedDeltaManifest = {
    schemaVersion: 1, toVersion: `goat2-v${version}`, channel: "stable", platform: "linux-x64", serial: 5, expiresAt: "2999-01-01T00:00:00Z",
    deltas: [{
      fromVersion: `goat2-v${from}`, toVersion: `goat2-v${version}`, baseSha256: sha256(base), targetSha256: sha256(target),
      patchSha256: sha256(patch), patchSize: patch.length, targetSize: target.length, url: url(version, patchName),
    }],
  };
  server.serve(`${HOST}/latest.json`, JSON.stringify({
    version, url: url(version, file(version)), fileName: file(version), sha256: sha256(target), size: target.length,
    signature: sign(null, target, privateKey).toString("base64"),
  }));
  server.serve(url(version, file(version)), target);
  server.serve(url(version, patchName), patch);
  server.serve(url(version, "delta-manifest-linux-x64.json"), signManifest(manifest));
  return { manifest, patch };
}

type Options = Partial<ElectronUpdaterAdapterOptions>;

function app(server: Server, cacheDir: string, currentVersion: string, options: Options = {}) {
  const log: string[] = [];
  const adapter = createElectronUpdaterAdapter({
    currentVersion, cacheDir, feedBaseUrl: HOST, platform: "linux", arch: "x64", isPackaged: true, osVersion: null, fetch: server.fetch,
    // Only the release holds the private half of the built-in ML-DSA-65 key, so tests opt in to a key of their own.
    trustedPublicKeysPem: [PEM], mldsa65PublicKeyPem: null, requireSignature: true, log: (line) => log.push(line), ...options,
  });
  const update = async (): Promise<string> => {
    await adapter.checkForUpdates();
    return (await adapter.downloadUpdate())[0] ?? "";
  };
  return { adapter, log, update };
}

/** A cache as 1.1.0 finds it at its first start: its own installer, downloaded by 1.0.0 from a release with patches. */
async function installed(fn: (server: Server, cacheDir: string) => Promise<void>): Promise<void> {
  const cacheDir = await mkdtemp(join(tmpdir(), "goat2-delta-"));
  try {
    const server = new Server();
    await publish(server, "1.1.0", "1.0.0");
    await app(server, cacheDir, "1.0.0").update();
    assert.equal(server.asked(file("1.1.0")), 1, "no base yet: the full installer");
    await app(server, cacheDir, "1.1.0").adapter.pruneCache();
    server.requests.length = 0;
    await fn(server, cacheDir);
  } finally {
    await rm(cacheDir, { recursive: true, force: true });
  }
}

test("the installer of the running version is kept, and the next update downloads only the patch", async () => {
  await installed(async (server, cacheDir) => {
    assert.deepEqual((await readdir(cacheDir)).sort(), [DELTA_BASE_RECORD, file("1.1.0")]);
    await publish(server, "1.2.0", "1.1.0");
    const running = app(server, cacheDir, "1.1.0");
    assert.deepEqual(await readFile(await running.update()), installer("1.2.0"));
    assert.equal(server.asked(file("1.2.0")), 0);
    assert.equal(server.asked(".g2dt"), 1);
    // Not installed yet: the running version keeps its base through a restart, the finished download goes.
    assert.deepEqual((await readdir(cacheDir)).sort(), [DELTA_BASE_RECORD, file("1.1.0"), file("1.2.0")]);
    await app(server, cacheDir, "1.1.0").adapter.pruneCache();
    assert.deepEqual((await readdir(cacheDir)).sort(), [DELTA_BASE_RECORD, file("1.1.0")]);
    // Downloaded again and installed: only the new version's installer stays.
    await app(server, cacheDir, "1.1.0").update();
    await app(server, cacheDir, "1.2.0").adapter.pruneCache();
    assert.deepEqual((await readdir(cacheDir)).sort(), [DELTA_BASE_RECORD, file("1.2.0")]);
  });
});

test("nothing is kept when the release publishes no patches, or deltas are off", async () => {
  for (const options of [{}, { disableDeltas: true }]) {
    const cacheDir = await mkdtemp(join(tmpdir(), "goat2-delta-"));
    try {
      const server = new Server();
      await publish(server, "1.1.0", "1.0.0");
      if (options.disableDeltas !== true) server.routes.delete(url("1.1.0", "delta-manifest-linux-x64.json"));
      await app(server, cacheDir, "1.0.0", options).update();
      assert.equal(server.asked("delta-manifest-linux-x64.json"), options.disableDeltas === true ? 0 : 1);
      await app(server, cacheDir, "1.1.0", options).adapter.pruneCache();
      assert.deepEqual(await readdir(cacheDir), []);
    } finally {
      await rm(cacheDir, { recursive: true, force: true });
    }
  }
});

type Change = (server: Server, cacheDir: string, release: Awaited<ReturnType<typeof publish>>) => Promise<void> | void;
const MANIFEST = url("1.2.0", "delta-manifest-linux-x64.json");
const PATCH = url("1.2.0", `${file("1.2.0")}.from-goat2-v1.1.0.g2dt`);
const resign = (change: (manifest: UnsignedDeltaManifest) => UnsignedDeltaManifest): Change =>
  (server, _dir, { manifest }) => server.serve(MANIFEST, signManifest(change(manifest)));
const withDelta = (delta: Partial<UnsignedDeltaManifest["deltas"][number]>) => resign((manifest) => ({ ...manifest, deltas: manifest.deltas.map((entry) => ({ ...entry, ...delta })) }));

test("a recoverable problem downloads the full installer", async () => {
  const cases: Record<string, Change> = {
    "no manifest": (server) => { server.routes.delete(MANIFEST); },
    "manifest server error": (server) => { server.routes.set(MANIFEST, () => new Response(null, { status: 503 })); },
    "no network for the manifest": (server) => { server.routes.set(MANIFEST, () => { throw new TypeError("fetch failed"); }); },
    "no patch": (server) => { server.routes.delete(PATCH); },
    "damaged patch": (server, _dir, { patch }) => server.serve(PATCH, Buffer.from(patch).fill(0, 0, 1)),
    "patch longer than declared": (server, _dir, { patch }) => server.serve(PATCH, Buffer.concat([patch, Buffer.alloc(10)])),
    "damaged base": async (_server, dir) => writeFile(join(dir, file("1.1.0")), installer("1.1.1")),
    "missing base": async (_server, dir) => rm(join(dir, file("1.1.0"))),
    "patch for another target": withDelta({ targetSha256: "a".repeat(64) }),
    "patch over the limit": withDelta({ patchSize: 300 * 1024 * 1024 }),
    "patch from another base": withDelta({ baseSha256: "b".repeat(64) }),
  };
  for (const [name, change] of Object.entries(cases)) {
    await installed(async (server, cacheDir) => {
      await change(server, cacheDir, await publish(server, "1.2.0", "1.1.0"));
      const path = await app(server, cacheDir, "1.1.0").update();
      assert.deepEqual(await readFile(path), installer("1.2.0"), name);
      assert.equal(server.asked(file("1.2.0")), 1, name);
      assert.ok(!(await readdir(cacheDir)).some((entry) => entry.startsWith(".delta.")), `${name}: no scratch file stays`);
    });
  }
});

test("a security problem stops the update and never asks for the full installer", async () => {
  const edit = (change: (manifest: Record<string, unknown>) => void): Change => (server, _dir, { manifest }) => {
    const signed = JSON.parse(signManifest(manifest)) as Record<string, unknown>;
    change(signed);
    server.serve(MANIFEST, JSON.stringify(signed));
  };
  const cases: Record<string, readonly [RegExp, Change]> = {
    "altered signature": [/Ed25519/u, edit((manifest) => { manifest["ed25519Signature"] = Buffer.alloc(64, 1).toString("base64"); })],
    "field changed after signing": [/Ed25519/u, edit((manifest) => { manifest["serial"] = 6; })],
    "unknown field": [/unknown field/u, edit((manifest) => { manifest["note"] = "x"; })],
    "not JSON": [/not JSON/u, (server) => server.serve(MANIFEST, "<html>")],
    "expired": [/expired/u, resign((manifest) => ({ ...manifest, expiresAt: "2020-01-01T00:00:00Z" }))],
    "another version": [/targets/u, resign((manifest) => ({ ...manifest, toVersion: "goat2-v1.3.0", deltas: [] }))],
    "another platform": [/platform/u, resign((manifest) => ({ ...manifest, platform: "linux-arm64" }))],
    "another channel": [/channel/u, resign((manifest) => ({ ...manifest, channel: "nightly" }))],
    "patch URL on this network": [/not allowed/u, withDelta({ url: "https://192.168.0.10/x.g2dt" })],
    "patch redirected to plain http": [/not allowed/u, (server) => {
      server.routes.set(PATCH, () => new Response(null, { status: 302, headers: { location: "http://updates.example/x.g2dt" } }));
    }],
    "linked base": [/regular file/u, async (_server, dir) => {
      await rename(join(dir, file("1.1.0")), join(dir, "elsewhere"));
      await symlink(join(dir, "elsewhere"), join(dir, file("1.1.0")));
    }],
  };
  for (const [name, [message, change]] of Object.entries(cases)) {
    if (name === "linked base" && process.platform === "win32") continue;
    await installed(async (server, cacheDir) => {
      await change(server, cacheDir, await publish(server, "1.2.0", "1.1.0"));
      await assert.rejects(app(server, cacheDir, "1.1.0").update(), (error: unknown) => {
        assert.match(String(error), message, name);
        return true;
      });
      assert.equal(server.asked(file("1.2.0")), 0, name);
      assert.ok(!(await readdir(cacheDir)).some((entry) => entry.startsWith(".delta.")), name);
    });
  }
});

test("a refused delta leaves an interrupted full download resumable", async () => {
  await installed(async (server, cacheDir) => {
    const { manifest } = await publish(server, "1.2.0", "1.1.0");
    server.routes.delete(MANIFEST);
    let sent = false;
    server.routes.set(url("1.2.0", file("1.2.0")), () => new Response(new ReadableStream({
      pull(controller) {
        if (sent) controller.error(new Error("connection lost"));
        else controller.enqueue(new Uint8Array(installer("1.2.0").subarray(0, 1000)));
        sent = true;
      },
    })));
    await assert.rejects(app(server, cacheDir, "1.1.0").update(), /connection lost/u);
    const partials = async (): Promise<string[]> => (await readdir(cacheDir)).filter((name) => name.endsWith(".part"));
    assert.equal((await partials()).length, 1);
    server.serve(MANIFEST, signManifest({ ...manifest, platform: "linux-arm64" }));
    await assert.rejects(app(server, cacheDir, "1.1.0").update(), /platform/u);
    assert.equal((await partials()).length, 1);
  });
});

test("without a base, an unusable manifest does not stop the full download", async () => {
  const cacheDir = await mkdtemp(join(tmpdir(), "goat2-delta-"));
  try {
    const server = new Server();
    await publish(server, "1.1.0", "1.0.0");
    server.serve(url("1.1.0", "delta-manifest-linux-x64.json"), "{}");
    await app(server, cacheDir, "1.0.0").update();
    assert.deepEqual(await readdir(cacheDir), [file("1.1.0")]);
  } finally {
    await rm(cacheDir, { recursive: true, force: true });
  }
});

test("with an ML-DSA-65 key a present signature must verify, and a stable app requires one", { skip: !supportsMldsa() && "this runtime has no ML-DSA-65" }, async () => {
  const mldsa = generateKeyPairSync("ml-dsa-65" as "ed25519");
  const other = generateKeyPairSync("ml-dsa-65" as "ed25519");
  const mldsa65PublicKeyPem = mldsa.publicKey.export({ type: "spki", format: "pem" }).toString();
  for (const [key, message] of [[mldsa.privateKey, null], [other.privateKey, /did not verify/u], [undefined, /no ML-DSA-65 signature/u]] as const) {
    await installed(async (server, cacheDir) => {
      const { manifest } = await publish(server, "1.2.0", "1.1.0");
      server.serve(MANIFEST, signManifest(manifest, key));
      const update = app(server, cacheDir, "1.1.0", { mldsa65PublicKeyPem }).update();
      if (message === null) await update;
      else await assert.rejects(update, message);
      assert.equal(server.asked(file("1.2.0")), 0);
    });
  }
});

test("a stable app with the built-in ML-DSA-65 key refuses a delta manifest signed with Ed25519 alone", async () => {
  await installed(async (server, cacheDir) => {
    await publish(server, "1.2.0", "1.1.0");
    // The key a packaged app uses when no caller names one (ElectronUpdaterAdapter).
    const builtIn = app(server, cacheDir, "1.1.0", { mldsa65PublicKeyPem: RELEASE_MLDSA65_PUBLIC_KEY_PEM });
    await assert.rejects(builtIn.update(), /no ML-DSA-65 signature/u);
    assert.equal(server.asked(file("1.2.0")), 0);
  });
});

function supportsMldsa(): boolean {
  try {
    generateKeyPairSync("ml-dsa-65" as "ed25519");
    return true;
  } catch {
    return false;
  }
}

test("a manifest is refused for anything its Rust reader refuses", () => {
  const delta = { fromVersion: "a", toVersion: "b", baseSha256: "0".repeat(64), targetSha256: "1".repeat(64), patchSha256: "2".repeat(64), patchSize: 104, targetSize: 1, url: "https://x.example/p" };
  const good = { schemaVersion: 1, toVersion: "b", deltas: [delta], ed25519Signature: "" };
  assert.equal(parseDeltaManifest(good).deltas.length, 1);
  const bad: unknown[] = [
    null, [], { ...good, schemaVersion: 2 }, { ...good, toVersion: ".." }, { ...good, serial: 0 }, { ...good, serial: "5" }, { ...good, channel: "beta" },
    { ...good, platform: "a/b" }, { ...good, expiresAt: "tomorrow" }, { ...good, deltas: Array(65).fill(delta) }, { ...good, deltas: [delta, delta] },
    ...[
      { fromVersion: "b" }, { toVersion: "c" }, { baseSha256: "A".repeat(64) }, { patchSize: 103 }, { targetSize: 1.5 }, { url: "http://x.example/p" },
      { url: "https://u:p@x.example/p" }, { url: "https://x.example/p?q" }, { url: "https://x.example/p#f" }, { url: "https://0.0.0.0/p" }, { url: " https://x.example/p" }, { extra: 1 },
    ].map((change) => ({ ...good, deltas: [{ ...delta, ...change }] })),
  ];
  for (const raw of bad) assert.throws(() => parseDeltaManifest(raw), { name: "DeltaSecurityError" }, JSON.stringify(raw)?.slice(0, 200));
});

/** The retired format: gzip of "G2D1", a JSON header of copy and insert ops, and the inserted bytes. */
function legacyPatch(base: Buffer, target: Buffer): Buffer {
  let prefix = 0;
  while (prefix < base.length && base[prefix] === target[prefix]) prefix += 1;
  const header = Buffer.from(JSON.stringify({ format: 1, targetSize: target.length, ops: [["c", 0, prefix], ["i", target.length - prefix]] }));
  const length = Buffer.alloc(4);
  length.writeUInt32BE(header.length);
  return gzipSync(Buffer.concat([Buffer.from("G2D1"), length, header, target.subarray(prefix)]));
}

test("the opt-out variable is read like goat2-host reads it", () => {
  for (const on of ["1", "true", " TRUE "]) assert.equal(deltasDisabled({ GOAT2_UPDATE_DISABLE_DELTA: on }), true, on);
  for (const off of [undefined, "", "0", "false", "yes"]) assert.equal(deltasDisabled({ GOAT2_UPDATE_DISABLE_DELTA: off }), false, off);
});

test("the built-in ML-DSA-65 key is the one the release commits", async () => {
  const committed = new URL("../../../../crates/goat2-host-service/src/update/release-mldsa65-public-key.pem", import.meta.url);
  const pem = await readFile(committed, "utf8").catch((error: NodeJS.ErrnoException) => {
    if (error.code === "ENOENT") return null;
    throw error;
  });
  assert.equal(RELEASE_MLDSA65_PUBLIC_KEY_PEM, pem);
});

test("a delta url follows the policy of its Rust reader", () => {
  const manifest = (at: string) => ({
    schemaVersion: 1, toVersion: "goat2-v2.0.0", ed25519Signature: Buffer.alloc(64).toString("base64"),
    deltas: [{
      baseSha256: "a".repeat(64), fromVersion: "goat2-v1.0.0", patchSha256: "b".repeat(64), patchSize: 200,
      targetSha256: "c".repeat(64), targetSize: 400, toVersion: "goat2-v2.0.0", url: at,
    }],
  });
  for (const at of ["https://github.com/delta.g2dt", "http://127.0.0.1:8080/delta.g2dt"]) {
    assert.equal(parseDeltaManifest(manifest(at)).deltas[0]?.url, at);
  }
  // The refused list of crates/goat2-host-kit/src/delta_ota/tests.rs.
  for (const at of [
    "http://example.com/delta.g2dt", "https://user:pass@github.com/delta.g2dt", "https://github.com/delta.g2dt?token=1",
    "https://github.com/delta.g2dt#frag", "http://0.0.0.0:8080/delta.g2dt", "https://0.0.0.0/delta.g2dt",
    "https://[::]/delta.g2dt", "https://[::ffff:0.0.0.0]/delta.g2dt",
  ]) assert.throws(() => parseDeltaManifest(manifest(at)), { name: "DeltaSecurityError", message: /disallowed URL/u }, at);
});

test("the retired delta format is read only from a feed whose signature was verified", async () => {
  for (const signed of [true, false]) {
    await installed(async (server, cacheDir) => {
      const [base, target] = [installer("1.1.0"), installer("1.2.0")];
      const patch = legacyPatch(base, target);
      const feed: Record<string, unknown> = {
        version: "1.2.0", url: url("1.2.0", file("1.2.0")), fileName: file("1.2.0"), sha256: sha256(target), size: target.length, channel: "latest",
        signature: sign(null, target, privateKey).toString("base64"), expiresAt: new Date(Date.now() + 86_400_000).toISOString(),
        delta: { url: url("1.2.0", "old.delta"), sha256: sha256(patch), baseSha256: sha256(base), size: patch.length },
      };
      if (signed) feed["manifestSignature"] = sign(null, createCanonicalManifestPayload(feed), privateKey).toString("base64");
      server.serve(`${HOST}/latest.json`, JSON.stringify(feed));
      server.serve(url("1.2.0", file("1.2.0")), target);
      server.serve(url("1.2.0", "old.delta"), patch);
      assert.deepEqual(await readFile(await app(server, cacheDir, "1.1.0").update()), target);
      assert.equal(server.asked("old.delta"), signed ? 1 : 0);
      assert.equal(server.asked(file("1.2.0")), signed ? 0 : 1);
    });
  }
});

test("a private legacy delta url is dropped instead of being fetched", () => {
  const parse = (at: string) => parseDeltaFromManifest(
    {}, { delta: { url: at, sha256: "a".repeat(64), baseSha256: "b".repeat(64), size: 4 } }, new URL(`${HOST}/latest.json`), { allowLoopbackHttp: false },
  );
  assert.equal(parse("http://127.0.0.1/patch"), undefined);
  assert.equal(parse(`${HOST}/patch`)?.url, `${HOST}/patch`);
});
