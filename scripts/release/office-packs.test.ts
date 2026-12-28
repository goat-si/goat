import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { computeBaseVersionFromReleases } from "../goat2-release.ts";
import { fetchPriorReleases } from "./fetch-prior-releases.ts";
import { findPreviousPublicTag, hasNewerPublishedStable, type TargetRelease } from "./mirror-public-release.ts";
import { previousChannelRelease } from "./mldsa65-publish-guard.ts";
import { OFFICE_PACK_TAG_PREFIX, officePackAssetName, officePackLockDrift, officePackTag, readOfficePackLock, type OfficePackLock } from "./office-packs.ts";
import type { GitHubReleasesClient } from "./publish-release.ts";
import { parseReleaseTag } from "./release-types.ts";

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const lock = readOfficePackLock();
const packTags = Object.keys(lock.packs).map((pack) => officePackTag(lock, pack));

/** Pack releases as published, and as a mistake could leave them: a full release instead of a prerelease. */
const packReleases: TargetRelease[] = packTags.flatMap((tag, index) => [
  { id: 900 + index * 2, tag_name: tag, draft: false, prerelease: true },
  { id: 901 + index * 2, tag_name: tag, draft: false, prerelease: false },
]);

test("a pack tag is never an app release tag", () => {
  assert.ok(packTags.length > 0);
  for (const tag of packTags) {
    assert.ok(tag.startsWith(OFFICE_PACK_TAG_PREFIX));
    // goat2-release-live.ts lists existing tags with the glob goat2-*.
    assert.ok(!tag.startsWith("goat2-"));
    assert.throws(() => parseReleaseTag(tag));
  }
});

test("fetch-prior-releases ignores pack releases on both channels", async () => {
  for (const [channel, version] of [["nightly", "9.0.0-nightly.20270101.1"], ["stable", "9.0.0"]] as const) {
    const outDir = await mkdtemp(join(tmpdir(), "goat2-office-pack-prior-"));
    const requests: string[] = [];
    const warnings: string[] = [];
    try {
      const kept = await fetchPriorReleases({
        repo: "goat-si/goat2-releases", channel, version, sha: "a".repeat(40), count: 3, outDir, publicKeyPem: "unused",
        freeBytes: async () => Number.MAX_SAFE_INTEGER,
        warn: (line) => void warnings.push(line),
        fetch: async (input) => {
          requests.push(String(input));
          return new Response(JSON.stringify(packReleases.map((release) => ({ ...release, assets: [] }))));
        },
      });
      assert.deepEqual(kept, []);
      assert.deepEqual(warnings, []);
      assert.equal(requests.length, 1, "only the listing itself is requested");
    } finally {
      await rm(outDir, { recursive: true, force: true });
    }
  }
});

test("the public mirror neither compares against a pack release nor takes it for a newer stable", () => {
  const app: TargetRelease[] = [
    { id: 1, tag_name: "goat2-v0.1.0", draft: false, prerelease: false },
    { id: 2, tag_name: "goat2-v0.1.0-nightly.20261226.4", draft: false, prerelease: true },
  ];
  const releases = [...packReleases, ...app];
  assert.equal(findPreviousPublicTag({ releases, channel: "stable", currentVersion: "0.2.0", currentTag: "goat2-v0.2.0" }), "goat2-v0.1.0");
  assert.equal(
    findPreviousPublicTag({ releases, channel: "nightly", currentVersion: "0.1.0-nightly.20261228.1", currentTag: "goat2-v0.1.0-nightly.20261228.1" }),
    "goat2-v0.1.0-nightly.20261226.4",
  );
  assert.equal(hasNewerPublishedStable(packReleases, "0.0.1", "goat2-v0.0.1"), false);
});

test("the publish guard finds no previous release among pack releases", async () => {
  const refuse = async (): Promise<never> => assert.fail("a pack release was read as an app release");
  const client = { listReleases: async () => packReleases, listAssets: refuse, downloadAsset: refuse } as unknown as GitHubReleasesClient;
  for (const channel of ["nightly", "stable"] as const) {
    assert.equal(await previousChannelRelease(client, channel, "goat2-v9.0.0"), undefined);
  }
});

test("pack releases do not move the next app version", () => {
  const app = [
    { tagName: "goat2-v0.1.0", name: "GOAT 2 v0.1.0", draft: false, prerelease: false },
    { tagName: "goat2-v0.2.0-nightly.20270101.1", name: "GOAT 2 Nightly", draft: false, prerelease: true },
  ];
  const packs = packReleases.map((release) => ({ tagName: release.tag_name, name: "", draft: release.draft, prerelease: release.prerelease }));
  assert.equal(computeBaseVersionFromReleases([...packs, ...app]), computeBaseVersionFromReleases(app));
});

// The remaining listings keep their patterns private, so the test reads the patterns out of the files that use them.
test("the promotion ladder and the release workflow select releases by patterns no pack tag matches", async () => {
  const ladder = await readFile(join(repoRoot, "scripts/release/promotion-ladder.ts"), "utf8");
  const ladderPatterns = [...ladder.matchAll(/^const (?:STABLE|NIGHTLY)_TAG_RE = \/(.+)\/;$/gmu)].map((match) => match[1]!);
  assert.equal(ladderPatterns.length, 2);
  const workflow = await readFile(join(repoRoot, ".github/workflows/goat2-release.yml"), "utf8");
  const workflowPatterns = [...workflow.matchAll(/^\s*nightly_tag_re='(.+)'$/gmu)].map((match) => match[1]!);
  assert.ok(workflowPatterns.length > 0);
  for (const pattern of [...ladderPatterns, ...workflowPatterns]) {
    assert.match(pattern, /^\^goat2-v/u);
    for (const tag of packTags) assert.doesNotMatch(tag, new RegExp(pattern));
  }
});

test("a pack tag follows the contents of its files and nothing else", () => {
  const [name] = lock.packs.office!.files;
  const file = lock.files[name!]!;
  const withFile = (change: object): OfficePackLock => ({ ...lock, files: { ...lock.files, [name!]: { ...file, ...change } } });
  const tag = officePackTag(lock, "office");
  assert.equal(officePackTag(withFile({ downloadBytes: 1, path: "moved/elsewhere.wasm" }), "office"), tag);
  assert.notEqual(officePackTag(withFile({ sha256: createHash("sha256").update("other").digest("hex") }), "office"), tag);
  assert.equal(officePackAssetName(file), `${file.sha256}.gz`);
});

test("a changed engine is reported, a different zlib is not", () => {
  const name = "docx_edit_bg.wasm";
  const change = (patch: object): OfficePackLock => ({ ...lock, files: { ...lock.files, [name]: { ...lock.files[name]!, ...patch } } });
  assert.deepEqual(officePackLockDrift(lock, lock), []);
  assert.deepEqual(officePackLockDrift(lock, change({ downloadBytes: 1 })), []);
  assert.match(officePackLockDrift(lock, change({ sha256: "0".repeat(64) })).join("\n"), /docx_edit_bg\.wasm/u);
});
