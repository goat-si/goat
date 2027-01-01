import assert from "node:assert/strict";
import { createHash, generateKeyPairSync, verify, type KeyObject } from "node:crypto";
import { mkdir, mkdtemp, readdir, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { inflateSync } from "node:zlib";
import {
  DELTA_MANIFEST_MLDSA65_CONTEXT, deltaManifestPayload, parseDeltaManifest, serializeDeltaManifest, verifyDeltaManifest,
} from "../../apps/desktop/src/updates/deltaManifest.ts";
import { applyG2dtPatch } from "../../apps/desktop/src/updates/g2dt.ts";
import { createG2dtPatch, DeltaTooLargeError } from "./binary-delta.ts";
import { fetchPriorReleases, parsePriorCount, type FetchPriorReleasesOptions } from "./fetch-prior-releases.ts";
import { packagePlatformRelease } from "./package-platform-release.ts";
import { seedCrossPlatformRepo } from "./release-test-fixtures.ts";
import { buildInteropFile, type InteropPart } from "./release-deltas-interop.ts";
import { deltaTargets, priorAssetName, writeReleaseDeltas } from "./release-deltas.ts";
import { DEFAULT_MLDSA65_SIGNING_KEY_ENV } from "./mldsa65.ts";
import { downloadReleaseFiles, verifyNoRebuildArtifacts } from "./promotion-verify.ts";
import { readAndVerifyLocalReleaseAssets } from "./publish-release.ts";
import {
  DEFAULT_ED25519_SIGNING_KEY_ENV, GOAT2_APPLE_TEAM_ID, GOAT2_RELEASES_REPO, cliArchiveFileName, desktopPackageFileName, formatSha256Sums, macZipFileName,
  parseSha256Sums, signEd25519Base64, type CrossArch, type ReleasePlatform,
} from "./release-types.ts";
import { publicKeyPemSha256 } from "./verify-binary-format.ts";
import { assembleReleaseArtifacts } from "./verify-release-artifacts.ts";

const sha256 = (bytes: Uint8Array): string => createHash("sha256").update(bytes).digest("hex");
const publicPem = (key: KeyObject): string => key.export({ type: "spki", format: "pem" }).toString();
const privatePem = (key: KeyObject): string => key.export({ type: "pkcs8", format: "pem" }).toString();
const random = (seed: number, length: number): Buffer => buildInteropFile([["random", seed, length]]);

const ed = generateKeyPairSync("ed25519");
const mldsa = generateKeyPairSync("ml-dsa-65");
const MLDSA = { publicKeyPem: publicPem(mldsa.publicKey), privateKeyPem: privatePem(mldsa.privateKey) };
const PUBLIC = publicPem(ed.publicKey);
const PRIVATE = privatePem(ed.privateKey);

const NEW = { channel: "nightly", version: "0.2.0-nightly.20261205.1", shortSha: "aaaaaaaaaaaa" } as const;
const TAG = `goat2-v${NEW.version}`;
const HOST = "goat2-host-linux-x64.tar.gz";
const priorVersion = (day: number): string => `0.2.0-nightly.2026120${day}.1`;
const priorTag = (day: number): string => `goat2-v${priorVersion(day)}`;
const desktop = (version: string, tail: string, sha = "bbbbbbbbbbbb"): string => `GOAT-2-nightly-${version}-${sha}-${tail}`;

async function withDir(fn: (dir: string) => Promise<void>): Promise<void> {
  const dir = await mkdtemp(join(tmpdir(), "goat2-release-deltas-"));
  try {
    await fn(dir);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
}

interface Goldens {
  readonly cases: ReadonlyArray<{
    readonly name: string; readonly base: InteropPart[]; readonly target: InteropPart[]; readonly targetSha256: string;
    readonly rustPatch: string; readonly typescriptPatch: string;
  }>;
  readonly ed25519PublicKeyPem: string;
  readonly mldsa65PublicKeyPem: string;
  readonly manifest: string;
}

test("the encoder writes the op stream Rust writes, and the Desktop applier rebuilds Rust patches", async () => {
  const path = new URL("../../crates/goat2-host-kit/src/delta_ota/testdata/g2dt-interop.json", import.meta.url);
  const goldens = JSON.parse(await readFile(path, "utf8")) as Goldens;
  assert.equal(goldens.cases.length, 6);
  // The header without its payload length, and the op stream: the compressed bytes may differ.
  const encoded = (patch: Buffer): string[] => [patch.subarray(0, 96).toString("hex"), sha256(inflateSync(patch.subarray(104)))];
  await withDir(async (dir) => {
    const [basePath, patchPath, outPath] = [join(dir, "base"), join(dir, "patch"), join(dir, "out")];
    for (const golden of goldens.cases) {
      const base = buildInteropFile(golden.base);
      const target = buildInteropFile(golden.target, base);
      assert.equal(sha256(target), golden.targetSha256, golden.name);
      const own = (await createG2dtPatch(base, target)).patch;
      for (const patch of [Buffer.from(golden.rustPatch, "base64"), Buffer.from(golden.typescriptPatch, "base64")]) {
        assert.deepEqual(encoded(patch), encoded(own), golden.name);
        await writeFile(basePath, base);
        await writeFile(patchPath, patch);
        const pins = { patchSha256: sha256(patch), patchSize: patch.length, baseSha256: sha256(base), targetSha256: sha256(target), targetSize: target.length };
        await applyG2dtPatch({ basePath, patchPath, outPath, pins });
        assert.ok((await readFile(outPath)).equals(target), golden.name);
        await rm(outPath);
      }
    }
  });
  const manifest = parseDeltaManifest(JSON.parse(goldens.manifest));
  assert.equal(serializeDeltaManifest(manifest), goldens.manifest);
  verifyDeltaManifest(manifest, { ed25519KeysPem: [goldens.ed25519PublicKeyPem], mldsa65KeyPem: goldens.mldsa65PublicKeyPem, requireMldsa65: true });
});

test("a patch that would pass its size limit, or an op limit, is given up", async () => {
  await assert.rejects(createG2dtPatch(random(1, 50_000), random(2, 50_000), { maxPatchBytes: 35_000 }), DeltaTooLargeError);
  const limits = { maxBaseBytes: 1e6, maxOutputBytes: 1e6, maxPatchBytes: 1e6, maxDecompressedBytes: 1e6, maxOps: 2 };
  const base = random(1, 10_000);
  const shuffled = Buffer.concat([base.subarray(5000), base.subarray(0, 3000), base.subarray(4000, 5000)]);
  await assert.rejects(createG2dtPatch(base, shuffled, { limits }), DeltaTooLargeError);
});

test("earlier Desktop installers are found by version and platform, server archives by name", () => {
  const names = [HOST, desktop(priorVersion(4), "linux-x64.tar.gz"), desktop(priorVersion(4), "linux-arm64.tar.gz")];
  const find = (file: string): string | undefined => priorAssetName(file, NEW, priorVersion(4), names);
  assert.equal(find(HOST), names[0]);
  assert.equal(find(desktop(NEW.version, "linux-x64.tar.gz", NEW.shortSha)), names[1]);
  assert.equal(find(desktop(NEW.version, "win-x64-setup.exe", NEW.shortSha)), undefined);
  assert.equal(deltaTargets(NEW).flatMap((target) => target.files).length, 10);
});

const deltaInput = (dir: string, baseDir: string) => ({
  ...NEW, dir, baseDir, releaseTag: TAG, downloadBase: `https://github.com/goat-si/goat2-releases/releases/download/${TAG}`,
  builtAt: "2026-12-05T08:00:00.000Z", ed25519PrivateKeyPem: PRIVATE, ed25519PublicKeysPem: [PUBLIC], mldsa65: MLDSA,
});

test("patches and one signed manifest per platform are written, Windows included, and useless patches are not", async () => {
  await withDir(async (work) => {
    const [dir, baseDir] = [join(work, "release"), join(work, "bases")];
    const put = async (folder: string, name: string, bytes: Buffer): Promise<void> => {
      await mkdir(folder, { recursive: true });
      await writeFile(join(folder, name), bytes);
    };
    const zip = "goat2-host-windows-x64.zip";
    const installer = desktop(NEW.version, "win-x64-setup.exe", NEW.shortSha);
    const body = random(1, 60_000);
    const exe = Buffer.concat([random(6, 40_000), Buffer.from("new")]);
    await put(dir, zip, Buffer.concat([body, random(5, 500)]));
    await put(dir, installer, exe);
    await put(dir, HOST, random(7, 60_000));
    for (const day of [2, 3, 4]) {
      await put(join(baseDir, priorTag(day)), zip, Buffer.concat([body, random(10 + day, 400)]));
      await put(join(baseDir, priorTag(day)), HOST, random(20 + day, 60_000));
    }
    await put(join(baseDir, priorTag(4)), desktop(priorVersion(4), "win-x64-setup.exe"), exe.subarray(0, 40_000));
    const log: string[] = [];
    assert.deepEqual(await writeReleaseDeltas({ ...deltaInput(dir, baseDir), freeBytes: async () => 1024 ** 3, log: (line) => log.push(line) }), []);
    assert.equal(log.filter((line) => line.endsWith("not enough free disk space")).length, 4);
    log.length = 0;
    const written = await writeReleaseDeltas({ ...deltaInput(dir, baseDir), log: (line) => log.push(line) });
    assert.deepEqual(written, [
      ...[4, 3, 2].map((day) => `${zip}.from-${priorTag(day)}.g2dt`), `${installer}.from-${priorTag(4)}.g2dt`, "delta-manifest-windows-x64.json",
    ]);
    assert.equal(log.filter((line) => line.startsWith(`delta skipped: ${HOST}`)).length, 3);
    assert.ok(!(await readdir(dir)).includes("delta-manifest-linux-x64.json"));

    const manifest = parseDeltaManifest(JSON.parse(await readFile(join(dir, "delta-manifest-windows-x64.json"), "utf8")));
    assert.equal(manifest.toVersion, TAG);
    assert.equal(manifest.channel, "nightly");
    assert.equal(manifest.serial, Date.parse("2026-12-05T08:00:00.000Z") / 1000);
    assert.equal(manifest.expiresAt, "2027-12-05T08:00:00.000Z");
    assert.equal(manifest.deltas.length, 4);
    const signature = Buffer.from(manifest.mldsa65Signature ?? "", "base64");
    assert.ok(verify(null, deltaManifestPayload(manifest), { key: mldsa.publicKey, context: Buffer.from(DELTA_MANIFEST_MLDSA65_CONTEXT) }, signature));
    for (const delta of manifest.deltas) {
      const patch = await readFile(join(dir, decodeURIComponent(delta.url.split("/").pop() ?? "")));
      assert.equal(sha256(patch), delta.patchSha256);
      assert.ok(patch.length <= 0.7 * delta.targetSize);
    }
  });
});

test("a base folder that is not an earlier release of the channel stops the release", async () => {
  for (const tag of ["goat2-v0.1.0", TAG, "goat2-v0.3.0-nightly.20261201.1"]) {
    await withDir(async (work) => {
      await mkdir(join(work, "bases", tag), { recursive: true });
      await assert.rejects(writeReleaseDeltas(deltaInput(work, join(work, "bases"))), /not an earlier nightly release/u);
    });
  }
});

test("DELTA_PRIOR_RELEASES defaults to 3 and is bounded", () => {
  assert.deepEqual([undefined, "", "0", "10"].map(parsePriorCount), [3, 3, 0, 10]);
  for (const bad of ["11", "-1", "two", "1.5"]) assert.throws(() => parsePriorCount(bad), /0 to 10/u);
});

const DOWNLOADS = "https://github.com/goat-si/goat2-releases/releases/download";

/** A releases page with six nightlies, stables, a draft and another product; `edit` changes the files served. */
function releasesApi(edit: (files: Map<string, Buffer>) => void = () => undefined): { readonly fetch: typeof globalThis.fetch; readonly requests: string[] } {
  const files = new Map<string, Buffer>();
  const releases: object[] = [];
  const add = (tag: string, version: string, extra: object = {}): void => {
    const names = [HOST, desktop(version, "linux-x64.tar.gz")];
    const put = (name: string, bytes: Buffer): void => void files.set(`${DOWNLOADS}/${tag}/${name}`, bytes);
    const content = (name: string): Buffer => Buffer.from(`${tag} ${name}`);
    for (const name of names) put(name, content(name));
    const sums = Buffer.from(formatSha256Sums(names.map((name) => ({ name, sha256: sha256(content(name)) }))));
    put("SHA256SUMS", sums);
    put("SHA256SUMS.sig", Buffer.from(`${signEd25519Base64(sums, PRIVATE)}\n`));
    const assets = [...names, "SHA256SUMS", "SHA256SUMS.sig"].map((name) => {
      const at = `${DOWNLOADS}/${tag}/${name}`;
      return { name, size: files.get(at)?.length, browser_download_url: at };
    });
    releases.push({ tag_name: tag, draft: false, prerelease: true, assets, ...extra });
  };
  for (const day of [2, 6, 1, 4, 3]) add(priorTag(day), priorVersion(day));
  add("goat2-v0.1.0", "0.1.0", { prerelease: false });
  add("goat2-v0.1.1", "0.1.1");
  add("goat2-v0.2.0-nightly.20261204.9", "0.2.0-nightly.20261204.9", { draft: true });
  add("goat2-native-android-v0.1.0-beta.1", "0.1.0");
  edit(files);
  const requests: string[] = [];
  return {
    requests,
    fetch: async (input) => {
      const at = String(input);
      requests.push(at);
      if (at.startsWith("https://api.github.com/repos/goat-si/goat2-releases/releases?")) return new Response(JSON.stringify(releases));
      const body = files.get(at);
      return body === undefined ? new Response(null, { status: 404 }) : new Response(new Uint8Array(body));
    },
  };
}

async function fetchInto(dir: string, api: ReturnType<typeof releasesApi>, change: Partial<FetchPriorReleasesOptions> = {}): Promise<{ readonly kept: string[]; readonly warnings: string }> {
  const warnings: string[] = [];
  const kept = await fetchPriorReleases({
    repo: "goat-si/goat2-releases", channel: "nightly", version: NEW.version, sha: "a".repeat(40), count: 3, outDir: join(dir, "bases"),
    publicKeyPem: PUBLIC, fetch: api.fetch, freeBytes: async () => Number.MAX_SAFE_INTEGER, warn: (line) => warnings.push(line), ...change,
  });
  return { kept, warnings: warnings.join("\n") };
}

test("the newest earlier releases of the channel are downloaded and verified", async () => {
  await withDir(async (dir) => {
    const { kept, warnings } = await fetchInto(dir, releasesApi());
    assert.deepEqual(kept, [4, 3, 2].flatMap((day) => [HOST, desktop(priorVersion(day), "linux-x64.tar.gz")].map((name) => `${priorTag(day)}/${name}`)));
    assert.equal(warnings, "");
    assert.deepEqual((await readdir(join(dir, "bases"))).sort(), [2, 3, 4].map(priorTag));
  });
  await withDir(async (dir) => {
    // 0.1.1 is a release candidate: a prerelease with a stable tag.
    assert.deepEqual((await fetchInto(dir, releasesApi(), { channel: "stable", version: "0.2.0" })).kept, [`goat2-v0.1.0/${HOST}`]);
    const api = releasesApi();
    assert.deepEqual((await fetchInto(dir, api, { count: 0 })).kept, []);
    assert.deepEqual(api.requests, []);
  });
});

test("an earlier release that does not verify is left out with a warning, and the release goes on", async () => {
  const at = (day: number, name: string): string => `${DOWNLOADS}/${priorTag(day)}/${name}`;
  await withDir(async (dir) => {
    const api = releasesApi((files) => {
      files.set(at(4, "SHA256SUMS.sig"), Buffer.from(Buffer.alloc(64, 1).toString("base64")));
      files.set(at(3, HOST), Buffer.alloc(files.get(at(3, HOST))?.length ?? 0));
      files.delete(at(2, "SHA256SUMS"));
    });
    const { kept, warnings } = await fetchInto(dir, api);
    assert.deepEqual(kept, [`${priorTag(3)}/${desktop(priorVersion(3), "linux-x64.tar.gz")}`]);
    assert.match(warnings, /does not verify[^\n]*\n[^\n]*digest differs[^\n]*\n[^\n]*HTTP 404[^\n]*$/u);
    assert.deepEqual(await readdir(join(dir, "bases", priorTag(3))), [desktop(priorVersion(3), "linux-x64.tar.gz")]);
  });
  await withDir(async (dir) => {
    const full = await fetchInto(dir, releasesApi(), { freeBytes: async () => 1024 });
    assert.deepEqual(full.kept, []);
    assert.match(full.warnings, /free disk space/u);
    const down = await fetchInto(dir, releasesApi(), { fetch: async () => new Response(null, { status: 500 }) });
    assert.deepEqual(down.kept, []);
    assert.match(down.warnings, /HTTP 500/u);
  });
});
test("assemble publishes patches and manifests through SHA256SUMS, and publish and promotion accept them", async () => {
  await withDir(async (work) => {
    const [dir, reportsDir, bases] = [join(work, "release"), join(work, "reports"), join(work, "bases")];
    for (const folder of [dir, reportsDir, join(bases, "goat2-v1.0.0")]) await mkdir(folder, { recursive: true });
    const sha = "c".repeat(40);
    const shortSha = sha.slice(0, 12);
    const common = { schemaVersion: 1, version: "1.1.0", channel: "stable", sha, shortSha, bundledPublicKeySha256: publicKeyPemSha256(PUBLIC), ok: true, checks: ["fixture"], problems: [], verifiedAt: "2026-12-05T08:00:00.000Z" };
    const targets: ReadonlyArray<readonly [ReleasePlatform, CrossArch, string]> = [
      ["darwin", "arm64", "mac-arm64"], ["linux", "x64", "linux-x64"], ["linux", "arm64", "linux-arm64"], ["windows", "x64", "win-x64"], ["windows", "arm64", "win-arm64"],
    ];
    let seed = 100;
    for (const [platform, arch, key] of targets) {
      const inputs = [];
      const names = [desktopPackageFileName("stable", "1.1.0", shortSha, platform, arch), cliArchiveFileName(platform, arch)];
      if (platform === "darwin") names.push(macZipFileName("stable", "1.1.0", shortSha));
      for (const name of names) {
        const body = random((seed += 1), 20_000);
        await writeFile(join(dir, name), body);
        await writeFile(join(bases, "goat2-v1.0.0", name.replace(`1.1.0-${shortSha}`, "1.0.0-dddddddddddd")), Buffer.concat([body.subarray(0, 19_000), random(seed + 50, 900)]));
        inputs.push({ name, size: body.length, sha256: sha256(body) });
      }
      const report = platform === "darwin"
        ? { ...common, mode: "mac", platform, arch, team: GOAT2_APPLE_TEAM_ID, requireSigning: true, notarized: true, stapled: true, inputs }
        : { ...common, mode: "platform", key, platform, arch, inputs };
      await writeFile(join(reportsDir, `verify-${key}.json`), JSON.stringify(report));
    }
    for (const name of ["install-goat2-server.sh", "install-goat2-server.ps1", "goat-browser-bridge.zip"]) await writeFile(join(dir, name), "installer");
    const [publicKeyFile, mldsa65PublicKeyFile] = [join(work, "ed.pem"), join(work, "mldsa.pem")];
    await writeFile(publicKeyFile, PUBLIC);
    await writeFile(mldsa65PublicKeyFile, MLDSA.publicKeyPem);
    const builtAt = "2026-12-05T08:00:00.000Z";
    await assembleReleaseArtifacts({
      dir, reportsDir, version: "1.1.0", channel: "stable", sha, tag: "goat2-v1.1.0", repo: GOAT2_RELEASES_REPO, publicKeyFile, mldsa65PublicKeyFile,
      requireFeedSignature: true, deltaBaseDir: bases, builtAt,
      env: { [DEFAULT_ED25519_SIGNING_KEY_ENV]: PRIVATE, [DEFAULT_MLDSA65_SIGNING_KEY_ENV]: MLDSA.privateKeyPem },
    });

    const listed = parseSha256Sums(await readFile(join(dir, "SHA256SUMS"), "utf8")).map((entry) => entry.name);
    assert.equal(listed.filter((name) => name.endsWith(".from-goat2-v1.0.0.g2dt")).length, 10);
    assert.deepEqual(listed.filter((name) => name.startsWith("delta-manifest-")).sort(), ["darwin-arm64", "linux-arm64", "linux-x64", "windows-arm64", "windows-x64"].map((p) => `delta-manifest-${p}.json`));
    for (const name of listed.filter((entry) => entry.startsWith("delta-manifest-"))) {
      const manifest = parseDeltaManifest(JSON.parse(await readFile(join(dir, name), "utf8")));
      verifyDeltaManifest(manifest, { ed25519KeysPem: [PUBLIC], mldsa65KeyPem: MLDSA.publicKeyPem, requireMldsa65: true });
      assert.equal(manifest.deltas.length, 2);
    }

    const local = { dir, version: "1.1.0", channel: "stable", sha, requireSha256SumsSig: true, requireMldsa65Sig: true } as const;
    const assets = readAndVerifyLocalReleaseAssets(local).map((asset) => asset.name);
    assert.equal(assets.filter((name) => name.endsWith(".g2dt")).length, 10);

    const promote = async (read: (name: string) => Promise<Buffer>) => {
      const { files, patchDigests } = await downloadReleaseFiles(assets, read);
      assert.ok(![...files.keys()].some((name) => name.endsWith(".g2dt")), "patches are not held in memory");
      return verifyNoRebuildArtifacts({
        sourceTag: "goat2-v1.1.0", expectedSha: sha, expectedChannel: "stable", expectedVersion: "1.1.0", files, patchDigests,
        trustedPublicKeyPem: PUBLIC, trustedMldsa65PublicKeyPem: MLDSA.publicKeyPem, requireMldsa65: true, nowMs: Date.parse(builtAt),
      });
    };
    await promote((name) => readFile(join(dir, name)));
    await assert.rejects(promote(async (name) => (name.endsWith(".g2dt") ? Buffer.from("other") : readFile(join(dir, name)))), /SHA-256 mismatch for .*g2dt/u);

    await writeFile(join(dir, "stray.g2dt"), "x");
    assert.throws(() => readAndVerifyLocalReleaseAssets(local), /unexpected file outside SHA256SUMS: stray\.g2dt/u);
  });
});

test("the release workflow downloads the bases before it signs, in a step without signing keys", async () => {
  const workflow = await readFile(new URL("../../.github/workflows/goat2-release.yml", import.meta.url), "utf8");
  const start = workflow.indexOf("- name: Fetch earlier releases for delta patches");
  const assemble = workflow.indexOf("- name: Assemble release manifest, update feeds, and SHA256SUMS");
  assert.ok(start > 0 && assemble > start);
  const step = workflow.slice(start, assemble);
  assert.match(step, /fetch-prior-releases\.ts/u);
  assert.match(step, /vars\.DELTA_PRIOR_RELEASES/u);
  assert.doesNotMatch(step, /secrets\./u);
  assert.match(workflow.slice(assemble, assemble + 3000), /--delta-base-dir "\$RUNNER_TEMP\/delta-bases"/u);
});

test("packaged Linux binaries yield a signed G2DT under 70% and reconstruct the exact archive", {
  skip: process.platform !== "linux" && "Linux release packager",
}, async (t) => {
  await withDir(async (work) => {
    const { repoRoot, binDir, serverRuntimeDir, pubKeyFile } = await seedCrossPlatformRepo(work, "linux", "x64");
    const dir = join(work, "release");
    const baseDir = join(work, "bases");
    const prior = join(baseDir, priorTag(4));
    const binary = join(binDir, "goat2-host");
    const header = await readFile(binary);
    // A code section with recurring instructions and changing operands, then a dense data section.
    const code = random(18, 2 ** 21);
    for (let at = 0; at < code.length; at += 8) code.writeUInt32LE(0xe8c03148, at);
    const data = random(22, 256 * 1024);
    const pack = async (outputDir: string, insert: Buffer) => {
      await writeFile(binary, Buffer.concat([header, code.subarray(0, 8192), insert, code.subarray(8192), data]));
      await packagePlatformRelease({
        platform: "linux", arch: "x64", channel: NEW.channel, version: NEW.version, sha: "a".repeat(40),
        binDir, outputDir, repoRoot, serverRuntimeDir, hostOnly: true, publicKeyFile: pubKeyFile,
      });
    };
    await pack(prior, Buffer.alloc(0));
    await pack(dir, random(33, 317));
    const basePath = join(prior, HOST);
    const target = await readFile(join(dir, HOST));
    const written = await writeReleaseDeltas(deltaInput(dir, baseDir));
    const name = `${HOST}.from-${priorTag(4)}.g2dt`;
    assert.ok(written.includes(name), "missing patch for a small code insertion");
    const manifest = parseDeltaManifest(JSON.parse(await readFile(join(dir, "delta-manifest-linux-x64.json"), "utf8")));
    verifyDeltaManifest(manifest, { ed25519KeysPem: [PUBLIC], mldsa65KeyPem: MLDSA.publicKeyPem, requireMldsa65: true });
    const pins = manifest.deltas[0];
    assert.ok(pins);
    const patchPath = join(dir, name);
    const patch = await readFile(patchPath);
    assert.equal(patch.toString("ascii", 0, 4), "G2DT");
    t.diagnostic(`${patch.length} patch bytes / ${target.length} archive bytes`);
    assert.ok(patch.length < target.length * 0.7);
    const outPath = join(work, "rebuilt");
    await applyG2dtPatch({ basePath, patchPath, outPath, pins });
    assert.ok((await readFile(outPath)).equals(target));
  });
});
