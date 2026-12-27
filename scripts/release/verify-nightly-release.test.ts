import * as NodeAssert from "node:assert/strict";
import * as NodeChild from "node:child_process";
import { createHash } from "node:crypto";
import * as NodeFS from "node:fs/promises";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeProcess from "node:process";
import * as NodeTest from "node:test";
import { fileURLToPath } from "node:url";

import { buildMockReleaseBundle, generateReleaseKeypairs } from "./promotion-test-fixtures.ts";

const TEST_SHA = "d23021ae6611223344556677889900aabbccddee";
const TEST_TAG = "goat2-v0.1.0-nightly.20261226.1";

function apiUrl(): string {
  return `https://api.github.com/repos/goat-si/goat2-releases/releases/tags/${encodeURIComponent(TEST_TAG)}`;
}

function childScript(): string {
  return fileURLToPath(new URL("./verify-nightly-release.ts", import.meta.url));
}

async function runCliFixture(badAssetUrl = false) {
  const dir = await NodeFS.mkdtemp(NodePath.join(NodeOS.tmpdir(), "goat2-verify-cli-"));
  const keys = generateReleaseKeypairs();
  const bundle = buildMockReleaseBundle({
    tag: TEST_TAG,
    version: "0.1.0-nightly.20261226.1",
    channel: "nightly",
    sha: TEST_SHA,
    builtAt: "2026-12-26T00:00:00.000Z",
    serial: 404,
    keys,
    includeMldsa65: false,
    includeChannelSafeWebDist: true,
  });
  const release = {
    id: 42,
    tag_name: bundle.tag,
    name: bundle.releaseName,
    draft: false,
    prerelease: true,
    published_at: "2026-12-26T00:00:00.000Z",
    assets: [...bundle.files.keys()].map((name, id) => ({
      id: id + 1,
      name,
      size: (bundle.files.get(name) as Uint8Array).byteLength,
      browser_download_url: badAssetUrl && id === 0
        ? `https://evil.example.invalid/${name}`
        : `https://github.com/goat-si/goat2-releases/releases/download/${bundle.tag}/${name}`,
    })),
  };
  const responses: Record<string, { readonly text?: string; readonly base64?: string }> = {
    [apiUrl()]: { text: JSON.stringify(release) },
  };
  for (const [name, bytes] of bundle.files) {
    const url = `https://github.com/goat-si/goat2-releases/releases/download/${bundle.tag}/${name}`;
    responses[url] = { base64: Buffer.from(bytes).toString("base64") };
  }
  const responsesPath = NodePath.join(dir, "responses.json");
  const preloadPath = NodePath.join(dir, "mock-fetch.mjs");
  const keyPath = NodePath.join(dir, "release-public-key.pem");
  const outDir = NodePath.join(dir, "out");
  await NodeFS.writeFile(responsesPath, JSON.stringify(responses));
  await NodeFS.writeFile(keyPath, keys.ed25519PublicPem);
  await NodeFS.writeFile(preloadPath, `
    import { readFile } from "node:fs/promises";
    const responses = JSON.parse(await readFile(process.env.GOAT2_VERIFY_RESPONSES, "utf8"));
    globalThis.fetch = async (input) => {
      const url = typeof input === "string" ? input : input.url;
      const response = responses[url];
      if (!response) return new Response("missing mocked response", { status: 404 });
      const body = response.base64 ? Buffer.from(response.base64, "base64") : Buffer.from(response.text ?? "", "utf8");
      return new Response(body, { status: 200 });
    };
  `);
  const child = NodeChild.spawnSync(process.execPath, [
    childScript(),
    "--tag", TEST_TAG,
    "--trusted-public-key-file", keyPath,
    ...(badAssetUrl ? ["--resolve-only"] : ["--out-dir", outDir]),
    "--json",
  ], {
    encoding: "utf8",
    timeout: 30_000,
    env: {
      PATH: NodeProcess.env.PATH ?? "/usr/bin:/bin",
      NODE_OPTIONS: `--import=${preloadPath}`,
      GOAT2_VERIFY_RESPONSES: responsesPath,
    },
  });
  return { dir, outDir, child, bundle };
}

NodeTest.test("verify-nightly-release CLI verifies signed metadata and leaves the streamed web tarball on disk", async () => {
  const fixture = await runCliFixture();
  try {
    NodeAssert.equal(fixture.child.status, 0, fixture.child.stdout + fixture.child.stderr);
    const result = JSON.parse(fixture.child.stdout) as { readonly commit: string; readonly webDistAssetName: string; readonly webDistSha256: string };
    NodeAssert.equal(result.commit, TEST_SHA);
    const assetPath = NodePath.join(fixture.outDir, result.webDistAssetName);
    NodeAssert.equal(Buffer.compare(await NodeFS.readFile(assetPath), Buffer.from(fixture.bundle.files.get(result.webDistAssetName) as Uint8Array)), 0);
    NodeAssert.equal(result.webDistSha256, "" + requireDigest(fixture.bundle.files.get(result.webDistAssetName) as Uint8Array));
  } finally {
    await NodeFS.rm(fixture.dir, { recursive: true, force: true });
  }
});

NodeTest.test("verify-nightly-release CLI rejects an untrusted asset URL before metadata downloads", async () => {
  const fixture = await runCliFixture(true);
  try {
    NodeAssert.notEqual(fixture.child.status, 0);
    NodeAssert.match(fixture.child.stderr, /allowed GitHub release URL/);
  } finally {
    await NodeFS.rm(fixture.dir, { recursive: true, force: true });
  }
});

function requireDigest(bytes: Uint8Array): string {
  return createHash("sha256").update(bytes).digest("hex");
}
