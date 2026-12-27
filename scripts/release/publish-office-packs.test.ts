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
import { checkOfficePackFile, officePackDownloader, publishOfficePacks, readOfficePackFolders, type OfficePackFolder } from "./publish-office-packs.ts";
import { RELEASE_YML_URL } from "./release-workflow-yaml.ts";

const TAG = "office-pack-office-0123456789abcdef";
const file = (text: string, level = 9) => {
  const content = Buffer.from(text);
  return { name: createHash("sha256").update(content).digest("hex") + ".gz", bytes: new Uint8Array(gzipSync(content, { level })) };
};
const byName = (files: { readonly name: string; readonly bytes: Uint8Array }[]) => files.sort((a, b) => (a.name < b.name ? -1 : 1));
const pack = (level?: number): OfficePackFolder => ({ tag: TAG, files: byName([file("engine ".repeat(500), level), file("font ".repeat(500), level)]) });

/** GitHub as far as the publisher uses it. */
function fakeGitHub(options: { readonly failUploadAfter?: number; readonly latestAfterPublish?: string } = {}) {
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
    getRelease: async (id: number) => releases.find((entry) => entry.id === id)!,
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
      const asset = { id: nextId++, name, size: bytes.length, state: "uploaded", bytes };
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
  return { releases, assets, calls, limits, publish };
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

  it("are read only from folders named like a pack", () => {
    const dir = mkdtempSync(join(tmpdir(), "office-packs-"));
    try {
      NodeAssert.throws(() => readOfficePackFolders(dir), /No office packs/);
      mkdirSync(join(dir, TAG));
      NodeAssert.throws(() => readOfficePackFolders(dir), /has no files/);
      for (const { name, bytes } of pack().files) writeFileSync(join(dir, TAG, name), bytes);
      NodeAssert.deepEqual(readOfficePackFolders(dir), [pack()]);
      mkdirSync(join(dir, "goat2-v0.1.1"));
      NodeAssert.throws(() => readOfficePackFolders(dir), /Not an office pack tag/);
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
    NodeAssert.ok(packs > 0 && packs < publish.indexOf("scripts/release/publish-release.ts"));
  });

  it("builds the packs without secrets", () => {
    const build = job("office_packs");
    NodeAssert.match(build, /office-packs\.ts assets/);
    NodeAssert.doesNotMatch(build, /secrets\.|environment:|publish-office-packs/);
  });
});
