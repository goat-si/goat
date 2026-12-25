import assert from "node:assert/strict";
import { createHash, generateKeyPairSync, sign } from "node:crypto";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, it } from "node:test";
import { desktopFeedRollout } from "../../../../scripts/release/desktop-feed.ts";
import { createElectronUpdaterAdapter } from "./ElectronUpdaterAdapter.ts";
import { createCanonicalManifestPayload } from "./updateIntegrity.ts";
import { createRolloutSeed, isRolloutOpen, parseFeedRollout, rolloutBucket } from "./updateRollout.ts";

const dirs: string[] = [];
const tempDir = async () => {
  const dir = await mkdtemp(join(tmpdir(), "goat2-rollout-"));
  dirs.push(dir);
  return dir;
};
afterEach(async () => {
  for (const dir of dirs.splice(0)) await rm(dir, { recursive: true, force: true });
});

const FROM = "2026-12-25T00:00:00.000Z";
const UNTIL = "2026-12-26T00:00:00.000Z";
const at = (hours: number) => Date.parse(FROM) + hours * 3_600_000;

describe("rollout window of an update feed", () => {
  it("reads an absent window as none and refuses every malformed one", () => {
    assert.equal(parseFeedRollout(undefined), null);
    assert.deepEqual(parseFeedRollout({ from: FROM, until: UNTIL }), { fromMs: at(0), untilMs: at(24) });
    for (const bad of [
      null, "", [], {}, { from: FROM }, { until: UNTIL }, { from: UNTIL, until: FROM }, { from: FROM, until: FROM },
      { from: "2026-12-25", until: UNTIL }, { from: FROM, until: "soon" }, { from: at(0), until: at(24) },
      { from: "2026-12-25T09:00:00+09:00", until: UNTIL }, { from: FROM, until: UNTIL, percent: 5 },
      { from: FROM, until: "2027-01-25T00:00:00.000Z" }, { from: "2026-02-30T00:00:00.000Z", until: UNTIL },
    ]) {
      assert.throws(() => parseFeedRollout(bad), /rollout/iu, JSON.stringify(bad));
    }
  });

  it("gives a machine one place per version, spread evenly", () => {
    assert.equal(rolloutBucket("seed-a", "1.3.0"), rolloutBucket("seed-a", "1.3.0"));
    assert.notEqual(rolloutBucket("seed-a", "1.3.0"), rolloutBucket("seed-a", "1.4.0"));
    const buckets = Array.from({ length: 4_000 }, (_, i) => rolloutBucket("seed-" + String(i), "1.3.0"));
    assert.ok(buckets.every((b) => b >= 0 && b < 1));
    const early = buckets.filter((b) => b < 0.25).length / buckets.length;
    assert.ok(early > 0.22 && early < 0.28, String(early));
  });

  it("opens from the first moment to the last, and never closes again", () => {
    const window = parseFeedRollout({ from: FROM, until: UNTIL });
    assert.equal(isRolloutOpen(null, 0.99, 0), true);
    assert.equal(isRolloutOpen(window, 0, at(-0.01)), false);
    assert.equal(isRolloutOpen(window, 0, at(0)), true);
    assert.equal(isRolloutOpen(window, 0.5, at(11.99)), false);
    assert.equal(isRolloutOpen(window, 0.5, at(12)), true);
    assert.equal(isRolloutOpen(window, 1, at(23.99)), false);
    assert.equal(isRolloutOpen(window, 1, at(24)), true);
    assert.equal(isRolloutOpen(window, 1, at(9_999)), true);
  });

  it("accepts what the release writes", () => {
    const { rollout } = desktopFeedRollout(FROM, "24");
    assert.deepEqual(parseFeedRollout(rollout), { fromMs: at(0), untilMs: at(24) });
  });
});

describe("rollout seed", () => {
  it("is random, kept across starts and repaired when damaged", async () => {
    const dir = await tempDir();
    const first = await createRolloutSeed(dir)();
    assert.match(first, /^[0-9a-f-]{36}$/u);
    assert.equal(await createRolloutSeed(dir)(), first);
    assert.notEqual(await createRolloutSeed(await tempDir())(), first);
    await writeFile(join(dir, "rollout-seed"), "damaged\n");
    const repaired = await createRolloutSeed(dir)();
    assert.match(repaired, /^[0-9a-f-]{36}$/u);
    assert.equal((await readFile(join(dir, "rollout-seed"), "utf8")).trim(), repaired);
  });

  it("stays the same without a writable folder, so successive ramps still reach the machine", async () => {
    const dir = await tempDir();
    await writeFile(join(dir, "file"), "");
    const blocked = join(dir, "file", "updates");
    const first = await createRolloutSeed(blocked)();
    assert.equal(await createRolloutSeed(blocked)(), first);
    const reached = Array.from({ length: 40 }, (_, i) => rolloutBucket(first, "1." + String(i) + ".0")).filter((b) => b < 0.5).length;
    assert.ok(reached > 5 && reached < 35, "each release gives it a new place in line");
  });
});

describe("the updater under a rollout", () => {
  const payload = Buffer.from("release");
  const { publicKey, privateKey } = generateKeyPairSync("ed25519");
  const publicPem = publicKey.export({ type: "spki", format: "pem" }).toString();
  const signed = (fields: Record<string, unknown>) => ({
    ...fields,
    manifestSignature: sign(null, createCanonicalManifestPayload(fields), privateKey).toString("base64"),
    manifestSignatureAlgorithm: "ed25519",
  });
  const feed = (extra: Record<string, unknown> = {}) => ({
    version: "1.3.0", channel: "latest", serial: 1_798_156_800, expiresAt: "2027-06-01T00:00:00.000Z",
    url: "https://updates.example.com/files/goat2-1.3.0-arm64.dmg", size: payload.byteLength,
    sha256: createHash("sha256").update(payload).digest("hex"), signature: sign(null, payload, privateKey).toString("base64"),
    ...extra,
  });
  const seed = "00000000-0000-4000-8000-000000000001";
  const opensAt = at(rolloutBucket(seed, "1.3.0") * 24);
  const check = async (manifest: Record<string, unknown>, now: number, over: { currentVersion?: string; noSeed?: boolean } = {}) => {
    const adapter = createElectronUpdaterAdapter({
      currentVersion: over.currentVersion ?? "1.0.0", cacheDir: await tempDir(), feedBaseUrl: "https://updates.example.com/desktop",
      platform: "darwin", arch: "arm64", osVersion: "15.0", trustedPublicKeysPem: [publicPem], requireSignature: true,
      requireSignedManifest: true, now: () => now, fetch: async () => new Response(JSON.stringify(manifest), { status: 200 }),
      ...(over.noSeed ? {} : { rolloutSeed: async () => seed }),
    });
    const events: string[] = [];
    for (const event of ["update-available", "update-not-available", "error"] as const) adapter.on(event, () => events.push(event));
    await adapter.checkForUpdates().catch(() => undefined);
    return { adapter, events };
  };
  const ramped = signed(feed({ rollout: { from: FROM, until: UNTIL } }));

  it("offers the update once this machine's turn has come, and downloads nothing before", async () => {
    const early = await check(ramped, opensAt - 1_000);
    assert.deepEqual(early.events, ["update-not-available"]);
    await assert.rejects(() => early.adapter.downloadUpdate(), /no update/iu);
    assert.deepEqual((await check(ramped, opensAt + 1_000)).events, ["update-available"]);
  });

  it("offers a feed without a window at once", async () => {
    assert.deepEqual((await check(signed(feed()), at(-100))).events, ["update-available"]);
  });

  it("waits for the end of the window when nothing can place this machine", async () => {
    assert.deepEqual((await check(ramped, at(23), { noSeed: true })).events, ["update-not-available"]);
    assert.deepEqual((await check(ramped, at(24), { noSeed: true })).events, ["update-available"]);
  });

  it("fails the check on a malformed or altered window", async () => {
    assert.deepEqual((await check(signed(feed({ rollout: { from: UNTIL, until: FROM } })), at(99))).events, ["error"]);
    assert.deepEqual((await check(signed(feed({ rollout: null })), at(99))).events, ["error"]);
    assert.deepEqual((await check({ ...ramped, rollout: { from: "2026-12-01T00:00:00.000Z", until: "2026-12-02T00:00:00.000Z" } }, at(0))).events, ["error"]);
  });
});
