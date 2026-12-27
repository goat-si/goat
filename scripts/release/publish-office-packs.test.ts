import * as NodeAssert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import type { AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import { gzipSync } from "node:zlib";
import type { GitHubRelease, GitHubReleaseAsset } from "./publish-release.ts";
import { checkOfficePackFile, expectedOfficePacks, officePackDownloader, publishOfficePacks, readOfficePackFolders, type OfficePackFolder } from "./publish-office-packs.ts";
import { evalWorkflowExpression, jobField, RELEASE_YML_URL, releaseJobBlock } from "./release-workflow-yaml.ts";

const TAG = "office-pack-office-0123456789abcdef";
const file = (text: string, level = 9) => {
  const content = Buffer.from(text);
  return { name: createHash("sha256").update(content).digest("hex") + ".gz", bytes: new Uint8Array(gzipSync(content, { level })) };
};
const byName = (files: { readonly name: string; readonly bytes: Uint8Array }[]) => files.sort((a, b) => (a.name < b.name ? -1 : 1));
const pack = (level?: number): OfficePackFolder => ({ tag: TAG, files: byName([file("engine ".repeat(500), level), file("font ".repeat(500), level)]) });

/** GitHub as far as the publisher uses it. */
function fakeGitHub(options: { readonly failUploadAfter?: number; readonly latestAfterPublish?: string; readonly store?: (bytes: Uint8Array) => Uint8Array; readonly state?: string } = {}) {
  const releases: GitHubRelease[] = [{ id: 1, tag_name: "goat2-v0.1.0", draft: false, prerelease: false }];
  const assets = new Map<number, (GitHubReleaseAsset & { readonly bytes: Uint8Array })[]>([[1, []]]);
  const calls: string[] = [];
  let nextId = 10;
  let latest = "goat2-v0.1.0";
  let uploads = 0;
  const limits = { failUploadAfter: options.failUploadAfter ?? Infinity };
  const client = {
    listReleases: async () => [...releases],
    listAssets: async (id: number) => assets.get(id) ?? [],
    getRelease: async (id: number) => github.getRelease ?? releases.find((entry) => entry.id === id)!,
    createDraft: async (input: { readonly tag: string; readonly prerelease: boolean }) => {
      calls.push("create " + input.tag);
      const release = { id: nextId++, tag_name: input.tag, draft: true, prerelease: input.prerelease };
      releases.push(release);
      assets.set(release.id, []);
      return release;
    },
    publishDraft: async (input: { readonly id: number; readonly prerelease: boolean; readonly makeLatest: string }) => {
      calls.push("publish prerelease=" + input.prerelease + " latest=" + input.makeLatest);
      const index = releases.findIndex((entry) => entry.id === input.id);
      releases[index] = { ...releases[index]!, draft: false, prerelease: input.prerelease };
      latest = options.latestAfterPublish ?? latest;
    },
    deleteAsset: async (id: number) => {
      calls.push("delete asset");
      for (const [release, list] of assets) assets.set(release, list.filter((entry) => entry.id !== id));
    },
    uploadAsset: async (id: number, name: string, bytes: Uint8Array) => {
      if (++uploads > limits.failUploadAfter) throw new Error("upload failed");
      calls.push("upload");
      const asset = { id: nextId++, name, size: bytes.length, state: options.state ?? "uploaded", bytes: options.store?.(bytes) ?? bytes };
      assets.get(id)!.push(asset);
      return asset;
    },
    downloadAsset: async (id: number) => [...assets.values()].flat().find((entry) => entry.id === id)!.bytes,
  };
  const download = async (tag: string, name: string) => {
    const release = releases.find((entry) => entry.tag_name === tag && !entry.draft);
    const asset = release && assets.get(release.id)?.find((entry) => entry.name === name);
    if (!asset) throw new Error("HTTP 404");
    return asset.bytes;
  };
  const publish = (...packs: OfficePackFolder[]) => publishOfficePacks({ packs, client, download, latestTag: async () => latest, log: () => undefined });
  const github = { releases, assets, calls, limits, publish, getRelease: undefined as GitHubRelease | undefined };
  return github;
}

describe("publishOfficePacks", () => {
  it("publishes a pack as a prerelease that never becomes the latest release", async () => {
    const github = fakeGitHub();
    await github.publish(pack());
    NodeAssert.deepEqual(github.calls, ["create " + TAG, "upload", "upload", "publish prerelease=true latest=false"]);
  });

  it("changes nothing when the pack is public, also when another zlib compressed it", async () => {
    const github = fakeGitHub();
    await github.publish(pack(9));
    const before = github.calls.length;
    await github.publish(pack(1));
    NodeAssert.equal(github.calls.length, before);
  });

  it("continues a draft an earlier run left behind", async () => {
    const github = fakeGitHub({ failUploadAfter: 1 });
    await NodeAssert.rejects(github.publish(pack()), /upload failed/);
    NodeAssert.equal(github.releases.some((entry) => entry.tag_name === TAG && !entry.draft), false);
    github.limits.failUploadAfter = Infinity;
    await github.publish(pack());
    NodeAssert.equal(github.calls.filter((call) => call.startsWith("create")).length, 1);
    NodeAssert.equal(github.calls.filter((call) => call === "upload").length, 2);
  });

  it("replaces wrong bytes in a draft", async () => {
    const github = fakeGitHub();
    github.releases.push({ id: 5, tag_name: TAG, draft: true, prerelease: true });
    const [first] = pack().files;
    const bytes = first!.bytes.map((byte) => byte ^ 1);
    github.assets.set(5, [{ id: 6, name: first!.name, size: bytes.length, state: "uploaded", bytes }]);
    await github.publish(pack());
    NodeAssert.deepEqual(github.calls, ["delete asset", "upload", "upload", "publish prerelease=true latest=false"]);
  });

  it("does not publish what GitHub stored wrongly, and repairs it on the next run", async () => {
    let damage = true;
    const github = fakeGitHub({ store: (bytes) => (damage ? bytes.map((byte) => byte ^ 1) : bytes) });
    await NodeAssert.rejects(github.publish(pack()), /was not stored correctly/);
    NodeAssert.equal(github.calls.some((call) => call.startsWith("publish")), false);
    damage = false;
    await github.publish(pack());
    NodeAssert.equal(github.releases.at(-1)?.draft, false);
    await NodeAssert.rejects(fakeGitHub({ state: "starter" }).publish(pack()), /was not stored correctly/);
  });

  it("does not touch a draft another run published in the meantime", async () => {
    const github = fakeGitHub();
    github.releases.push({ id: 5, tag_name: TAG, draft: true, prerelease: true });
    github.assets.set(5, [{ id: 6, name: "other", size: 1, bytes: new Uint8Array(1) }]);
    github.getRelease = { id: 5, tag_name: TAG, draft: false, prerelease: true };
    await NodeAssert.rejects(github.publish(pack()), /published by another run/);
    NodeAssert.deepEqual(github.calls, []);
  });

  it("refuses a public release with other files or other content and leaves it alone", async () => {
    for (const damage of ["missing", "changed"]) {
      const github = fakeGitHub();
      await github.publish(pack());
      const { id } = github.releases.at(-1)!;
      const [first, second] = github.assets.get(id)!;
      github.assets.set(id, damage === "missing" ? [first!] : [first!, { ...second!, bytes: first!.bytes }]);
      const before = github.calls.length;
      await NodeAssert.rejects(github.publish(pack()), /does not (hold|contain)/, damage);
      NodeAssert.equal(github.calls.length, before);
    }
  });

  it("refuses a public release that is not a prerelease", async () => {
    const github = fakeGitHub();
    github.releases.push({ id: 5, tag_name: TAG, draft: false, prerelease: false });
    await NodeAssert.rejects(github.publish(pack()), /must be a public prerelease/);
    NodeAssert.deepEqual(github.calls, []);
  });

  it("fails when releases/latest changed", async () => {
    await NodeAssert.rejects(fakeGitHub({ latestAfterPublish: TAG }).publish(pack()), /releases\/latest changed/);
  });
});

describe("the files of a pack", () => {
  it("are checked by their unpacked content", () => {
    const { name, bytes } = file("engine");
    checkOfficePackFile(name, bytes);
    NodeAssert.throws(() => checkOfficePackFile(name, file("other").bytes), /does not contain/);
    NodeAssert.throws(() => checkOfficePackFile(name, new Uint8Array([1, 2, 3])), /cannot be unpacked/);
    NodeAssert.throws(() => checkOfficePackFile("engine.wasm", bytes), /Not an office pack file/);
  });

  it("are named the way office-packs.ts and the app name them", () => {
    // The tag is what officePackTag of office-packs.ts makes from the same lock.
    const files = { "a.wasm": { sha256: "a".repeat(64), encoding: "gzip" }, "b.zst": { sha256: "b".repeat(64), encoding: "identity" } };
    const lock = { schema: 1, packs: { office: { files: ["b.zst", "a.wasm"] } }, files };
    NodeAssert.deepEqual([...expectedOfficePacks(JSON.stringify(lock))], [["office-pack-office-164a5738b9522449", ["a".repeat(64) + ".gz", "b".repeat(64) + ".bin"]]]);
    NodeAssert.throws(() => expectedOfficePacks(JSON.stringify({ ...lock, schema: 2 })), /schema/);
    NodeAssert.throws(() => expectedOfficePacks(JSON.stringify({ ...lock, packs: {} })), /no packs/);
    NodeAssert.throws(() => expectedOfficePacks(JSON.stringify({ ...lock, files: {} })), /does not describe/);
  });

  it("have to be exactly the ones of the lock", () => {
    const dir = mkdtempSync(join(tmpdir(), "office-packs-"));
    const names = pack().files.map((entry) => entry.name);
    const read = (lock: readonly (readonly [string, readonly string[]])[] = [[TAG, names]]) => readOfficePackFolders(dir, new Map(lock));
    try {
      NodeAssert.throws(() => read(), /packs of the lock/);
      mkdirSync(join(dir, TAG));
      NodeAssert.throws(() => read(), /files of the lock/);
      for (const { name, bytes } of pack().files) writeFileSync(join(dir, TAG, name), bytes);
      NodeAssert.deepEqual(read(), [pack()]);
      // A valid pack in place of the expected one, one pack too few, one file too many, and an extra folder.
      NodeAssert.throws(() => read([["office-pack-office-ffffffffffffffff", names]]), /packs of the lock/);
      NodeAssert.throws(() => read([[TAG, names], ["office-pack-hangul-ffffffffffffffff", names]]), /packs of the lock/);
      NodeAssert.throws(() => read([[TAG, names.slice(1)]]), /files of the lock/);
      mkdirSync(join(dir, "goat2-v0.1.1"));
      NodeAssert.throws(() => read(), /packs of the lock/);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("are downloaded again when they are not there yet, and not for ever", async () => {
    let asked = 0;
    const server = createServer((_, response) => {
      response.statusCode = ++asked < 3 ? 404 : 200;
      response.end("here");
    });
    await new Promise<void>((ready) => server.listen(0, "127.0.0.1", ready));
    try {
      const base = "http://127.0.0.1:" + (server.address() as AddressInfo).port;
      NodeAssert.equal(Buffer.from(await officePackDownloader(base, { attempts: 3, waitMs: 1 })(TAG, "a")).toString(), "here");
      asked = 0;
      await NodeAssert.rejects(officePackDownloader(base, { attempts: 2, waitMs: 1 })(TAG, "a"), /HTTP 404/);
    } finally {
      server.close();
    }
  });
});

describe("goat2-release.yml", () => {
  const workflow = readFileSync(RELEASE_YML_URL, "utf8");
  const job = (name: string) => new RegExp("\\n  " + name + ":\\n(?:(?:    .*)?\\n|  #.*\\n)+").exec(workflow)?.[0] ?? "";

  it("publishes the packs before the app, and no app without them", () => {
    const publish = job("publish");
    NodeAssert.match(publish, /needs: \[prepare, assemble, office_packs\]/);
    NodeAssert.match(publish, /needs\.office_packs\.result == 'success' &&/);
    const packs = publish.indexOf("publish-office-packs.ts --repo goat-si/goat2-releases");
    NodeAssert.match(publish, /--lock apps\/web\/office-packs\.lock\.json/);
    NodeAssert.ok(packs > 0 && packs < publish.indexOf("scripts/release/publish-release.ts"));
  });

  it("waits for the Windows apps on both routes before it publishes anything", () => {
    const vars = { LIDGE_RUNNERS: "on", GOAT2_SIGNPATH_ENABLED: "off", GOAT2_RELEASES_PUBLISH: "true" };
    const folded = /\n    if: >-\n((?:      .*\n)+)/.exec(releaseJobBlock(workflow, "publish"))?.[1] ?? "";
    // Who started the run does not matter here, and the evaluator does not know those contexts.
    const publishIf = folded.replace(/\s+/g, " ").replace("(github.event_name != 'workflow_dispatch' || inputs.publish == true)", "true");
    const assembleIf = jobField(releaseJobBlock(workflow, "assemble"), "    ", "if");
    const publishes = (route: string, results: Record<string, string>, dryRun = "false") => {
      const context = { vars, outputs: { windows_route: route, dry_run: dryRun }, results };
      const assemble = evalWorkflowExpression(assembleIf, context, true) === true ? "success" : "skipped";
      return evalWorkflowExpression(publishIf, { ...context, results: { ...results, assemble } }, true);
    };
    // SignPath off: this run builds Windows in desktop_other and skips windows_signpath.
    NodeAssert.equal(publishes("release-run", { windows_signpath: "skipped" }), true);
    NodeAssert.equal(publishes("release-run", { windows_signpath: "skipped", desktop_other: "failure" }), false);
    NodeAssert.equal(publishes("windows-run", { windows_signpath: "success" }), true);
    NodeAssert.equal(publishes("windows-run", { windows_signpath: "failure" }), false);
    for (const route of ["release-run", "windows-run"]) {
      const windows = { windows_signpath: route === "release-run" ? "skipped" : "success" };
      for (const packs of ["failure", "cancelled", "skipped"]) NodeAssert.equal(publishes(route, { ...windows, office_packs: packs }), false);
      NodeAssert.equal(publishes(route, windows, "true"), false);
    }
  });

  it("builds the packs without secrets", () => {
    const build = job("office_packs");
    NodeAssert.match(build, /office-packs\.ts assets/);
    NodeAssert.doesNotMatch(build, /secrets\.|environment:|publish-office-packs/);
  });
});
