import assert from "node:assert/strict";
import { test } from "node:test";
import { ConditionalRestCache } from "../src/drivers/github-conditional-cache.ts";
const pr = { host: "github.com", repository: "acme/web", number: 7 };
const scope = (fingerprint = "credential-a", account = "alice", path = "repos/acme/web/check-runs") => ({ ...pr, fingerprint, account, path });
const ok = (body = "body") => ({ status: 200, body, headers: { etag: '"v1"' }, truncated: false, invalidUtf8: false });
const notModified = { status: 304, body: "", headers: {}, truncated: false, invalidUtf8: false };
test("revalidates and isolates credentials and accounts with LRU eviction", async () => {
  const cache = new ConditionalRestCache(2, 1024), headers: (string | undefined)[] = [];
  const read = (s = scope()) => cache.read(s, async (etag) => { headers.push(etag); return etag ? notModified : ok(); });
  assert.equal((await read()).body, "body"); assert.equal((await read()).body, "body");
  await read(scope("credential-b")); await read(scope("credential-a", "bob")); await read();
  assert.deepEqual(headers, [undefined, '"v1"', undefined, undefined, undefined]);
});
test("bounds bytes, ignores failures and invalidates in-flight reads on writes", async () => {
  const cache = new ConditionalRestCache(5, 128), seen: (string | undefined)[] = [];
  const read = (response: ReturnType<typeof ok>) => cache.read(scope(), async (etag) => { seen.push(etag); return response; });
  await read(ok("a".repeat(300))); await read(ok());
  cache.invalidate(pr); await read({ ...ok(), status: 500 }); await read(ok()); cache.invalidate(pr);
  let resolve!: (value: ReturnType<typeof ok>) => void;
  const pending = cache.read(scope(), () => new Promise((r) => { resolve = r; }));
  cache.invalidate(pr); resolve(ok()); await pending; await read(ok());
  assert.deepEqual(seen, [undefined, undefined, undefined, undefined, undefined]);
});
test("LRU byte budget, error responses and a stale 304 are fail-closed", async () => {
  const cache = new ConditionalRestCache(8, 220), first = scope(), second = scope("credential-b");
  const seen: (string | undefined)[] = [];
  const run = (s: ReturnType<typeof scope>, response = ok("x".repeat(25))) => cache.read(s, async (etag) => { seen.push(etag); return response; });
  await run(first); await run(second); await run(first);
  assert.deepEqual(seen, [undefined, undefined, undefined]);
  await run(first, { ...ok(), status: 404 }); await run(first, { ...ok(), status: 500 }); await run(first, { ...ok(), status: 302 });
  await run(first); assert.deepEqual(seen.slice(-4), ['"v1"', undefined, undefined, undefined]);
  let resolve!: (value: typeof notModified) => void;
  const pending = cache.read(first, () => new Promise((r) => { resolve = r; }));
  cache.invalidate(pr); resolve(notModified);
  await assert.rejects(pending, { code: "transport" });
});
