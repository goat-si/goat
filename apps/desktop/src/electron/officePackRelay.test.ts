import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, describe, it } from "node:test";
import { officePackBaseUrl, serveOfficePackAsset, type RelayFetch } from "./officePackRelay.ts";

const NAME = `${"a".repeat(64)}.gz`;
const TAG = `office-pack-office-${"b".repeat(16)}`;
const root = mkdtempSync(join(tmpdir(), "goat2-office-relay-"));
writeFileSync(
  join(root, "office-packs.json"),
  JSON.stringify({ schema: 1, assets: { [NAME]: { tag: TAG }, [`${"c".repeat(64)}.gz`]: { tag: "../../evil" } } }),
);
after(() => rmSync(root, { recursive: true, force: true }));

function relay(path: string, init: RequestInit = {}, answer: () => Response = () => new Response("packed")) {
  const calls: { url: string; headers: Record<string, string> }[] = [];
  const fetch: RelayFetch = async (url, { headers }) => {
    calls.push({ url, headers });
    return answer();
  };
  return serveOfficePackAsset(new Request(`goat2://app${path}`, init), { assetDirectory: root, fetch }).then((response) => ({ response, calls }));
}

describe("serveOfficePackAsset", () => {
  it("fetches a listed file from its own release and passes only a plain range on", async () => {
    const { response, calls } = await relay(`/office-packs/${NAME}`, { headers: { range: "bytes=100-", cookie: "x=1", referer: "goat2://app/secret" } }, () =>
      new Response("rest", { status: 206, headers: { "content-range": "bytes 100-103/104", "set-cookie": "tracker=1" } }));
    assert.deepEqual(calls, [{ url: `https://github.com/goat-si/goat2-releases/releases/download/${TAG}/${NAME}`, headers: { range: "bytes=100-" } }]);
    assert.equal(response.status, 206);
    assert.equal(response.headers.get("content-range"), "bytes 100-103/104");
    assert.equal(response.headers.get("set-cookie"), null);
    assert.equal(await response.text(), "rest");
    assert.deepEqual((await relay(`/office-packs/${NAME}`, { headers: { range: "bytes=0-1,5-6" } })).calls[0]?.headers, {});
  });

  it("makes no request for a name the app does not list", async () => {
    for (const path of [`/office-packs/${"d".repeat(64)}.gz`, "/office-packs/", "/office-packs/constructor", "/office-packs/..%2f..%2fx.gz", `/office-packs/${"c".repeat(64)}.gz`, `/office-packs/https://example.com/${NAME}`]) {
      const { response, calls } = await relay(path);
      assert.equal(response.status, 404, path);
      assert.equal(calls.length, 0, path);
    }
    assert.equal((await relay(`/office-packs/${NAME}`, { method: "POST", body: "x" })).response.status, 405);
    const elsewhere = await serveOfficePackAsset(new Request(`goat2://other/office-packs/${NAME}`), { assetDirectory: root, fetch: () => assert.fail("no request") });
    assert.equal(elsewhere.status, 404);
  });

  it("answers 502 when the release cannot be reached", async () => {
    const { response } = await relay(`/office-packs/${NAME}`, {}, () => { throw new TypeError("offline"); });
    assert.equal(response.status, 502);
  });
});

describe("officePackBaseUrl", () => {
  const release = "https://github.com/goat-si/goat2-releases/releases/download";
  it("lets only a Dev build use a stand-in, and only on loopback", () => {
    assert.equal(officePackBaseUrl(true, undefined), release);
    assert.equal(officePackBaseUrl(true, "http://127.0.0.1:4100/"), "http://127.0.0.1:4100");
    assert.equal(officePackBaseUrl(false, "http://127.0.0.1:4100"), release);
    for (const bad of ["https://example.com", "http://127.0.0.1.example.com", "file:///tmp", "nonsense"]) {
      assert.throws(() => officePackBaseUrl(true, bad));
    }
  });
});
