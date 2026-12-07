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
  let calls = 0;
  const pending = cache.read(first, () => ++calls === 1 ? new Promise((r) => { resolve = r; }) : Promise.resolve(ok("fresh")));
  cache.invalidate(pr); resolve(notModified);
  assert.equal((await pending).body, "fresh");
});

test("a write to another PR does not fence an in-flight 304", async () => {
  const cache = new ConditionalRestCache();
  await cache.read(scope(), async () => ok());
  let resolve!: (value: typeof notModified) => void;
  const pending = cache.read(scope(), () => new Promise((r) => { resolve = r; }));
  cache.invalidate({ ...pr, number: 8 }); resolve(notModified);
  assert.equal((await pending).body, "body");
});

test("a fenced 304 retries once unconditionally", async () => {
  const cache = new ConditionalRestCache();
  await cache.read(scope(), async () => ok());
  let resolve!: (value: typeof notModified) => void;
  const seen: (string | undefined)[] = [];
  const pending = cache.read(scope(), (etag) => { seen.push(etag); return seen.length === 1 ? new Promise((r) => { resolve = r; }) : Promise.resolve(ok("fresh")); });
  cache.invalidate(pr); resolve(notModified);
  assert.equal((await pending).body, "fresh");
  assert.deepEqual(seen, ['"v1"', undefined]);
});

test("overlapping responses do not clobber newer results or reject matching 304", async () => {
  const cache = new ConditionalRestCache();
  await cache.read(scope(), async () => ok());
  let old304!: (value: typeof notModified) => void;
  const older = cache.read(scope(), () => new Promise((r) => { old304 = r; }));
  await cache.read(scope(), async () => ok("new body"));
  old304(notModified); assert.equal((await older).body, "new body");
  let old200!: (value: ReturnType<typeof ok>) => void;
  const slow = cache.read(scope(), () => new Promise((r) => { old200 = r; }));
  const newer = { ...ok("latest"), headers: { etag: '"v2"' } };
  await cache.read(scope(), async () => newer);
  old200(ok("old")); await slow;
  let sent: string | undefined;
  const result = await cache.read(scope(), async (etag) => { sent = etag; return notModified; });
  assert.equal(sent, '"v2"'); assert.equal(result.body, "latest");
});

test("a 304 for a replaced validator retries without a header", async () => {
  const cache = new ConditionalRestCache();
  await cache.read(scope(), async () => ok());
  let resolve!: (value: typeof notModified) => void;
  const headers: (string | undefined)[] = [];
  const pending = cache.read(scope(), (etag) => { headers.push(etag); return headers.length === 1 ? new Promise((r) => { resolve = r; }) : Promise.resolve({ ...ok("retried"), headers: { etag: '"v2"' } }); });
  await cache.read(scope(), async () => ({ ...ok("new"), headers: { etag: '"v2"' } }));
  resolve(notModified); assert.equal((await pending).body, "retried");
  assert.deepEqual(headers, ['"v1"', undefined]);
});

test("flight tracking stays bounded and overflow reads never use validators", async () => {
  const cache = new ConditionalRestCache();
  const first = scope(); await cache.read(first, async () => ok());
  const flights = Array.from({ length: 512 }, (_, i) => cache.begin({ ...scope(), number: i + 10 }));
  const overflow = cache.begin(first);
  assert.equal(overflow.etag, undefined); assert.equal(overflow.uncached, true);
  cache.finish(overflow, ok());
  for (const flight of flights) cache.release(flight);
  const normal = cache.begin(first); assert.equal(normal.etag, '"v1"'); cache.release(normal);
});
