// The offline cache on a real IndexedDB.
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { copyBytes, OFFLINE_MAX_AGE_MS, utf8, type OfflineMeta } from "./offlinePlan.ts";
import { dropCopy, listCopies, OFFLINE_DATABASE, putCopy, takeCopy } from "./offlineStore.ts";

const NOW = 1_000_000;
const meta = (key: string, version = 1): OfflineMeta => ({ key, owner: "o", nodeId: "n", machineName: "m", artifactId: key, version, contentSha256: "", title: key, kind: "markdown", savedAtMs: NOW });
const yes = () => true;
const size = copyBytes(meta("a"), 100);
const text = (n = 100) => utf8("x".repeat(n));
const keys = async () => (await listCopies(NOW)).map((entry) => entry.key);

const clear = () => new Promise<void>((resolve, reject) => {
  const request = indexedDB.deleteDatabase(OFFLINE_DATABASE);
  request.onsuccess = () => resolve();
  request.onerror = () => reject(request.error);
});
beforeEach(clear);
afterEach(() => { vi.restoreAllMocks(); });

it("never holds more than the cap, and evicts by last use", async () => {
  for (const key of ["a", "b", "c"]) expect(await putCopy(meta(key), text(), NOW, yes, size * 3)).toBe(true);
  expect(new TextDecoder().decode((await takeCopy("a", NOW))!.text)).toBe("x".repeat(100));
  await putCopy(meta("d"), text(), NOW, yes, size * 3);
  expect(await keys()).toEqual(["d", "a", "c"]);
  expect((await listCopies(NOW)).reduce((sum, entry) => sum + entry.bytes, 0)).toBe(size * 3);
  expect(await takeCopy("b", NOW)).toBeNull();
  expect(await putCopy(meta("e"), text(1000), NOW, yes, size * 3)).toBe(false);
  expect(await keys()).toEqual(["d", "a", "c"]);
});

it("keeps to the cap when two tabs write at once", async () => {
  const other = await import("./offlineStore.ts?tab=two" as string) as typeof import("./offlineStore.ts");
  expect(other.putCopy).not.toBe(putCopy);
  await Promise.all(Array.from({ length: 12 }, (_, i) => (i % 2 === 0 ? putCopy : other.putCopy)(meta(String.fromCharCode(97 + i)), text(), NOW, yes, size * 4)));
  const held = await listCopies(NOW);
  expect(held).toHaveLength(4);
  expect(new Set(held.map((entry) => entry.use)).size).toBe(4);
});

it("replaces an older version and never a newer one", async () => {
  await putCopy(meta("a", 2), text(), NOW, yes);
  expect(await putCopy(meta("a", 1), text(), NOW, yes)).toBe(false);
  expect(await putCopy(meta("a", 3), text(), NOW, yes)).toBe(true);
  await dropCopy("a", 3);
  expect((await listCopies(NOW)).map((entry) => entry.version)).toEqual([3]);
  await dropCopy("a", 4);
  expect(await keys()).toEqual([]);
});

it("asks inside the transaction whether the write is still allowed", async () => {
  let asked = 0;
  expect(await putCopy(meta("a"), text(), NOW, () => { asked += 1; return asked === 1; })).toBe(false);
  expect(asked).toBe(2);
  expect(await keys()).toEqual([]);
});

it("lets a sign-out delete the database while it is open here", async () => {
  await putCopy(meta("a"), text(), NOW, yes);
  await clear();
  expect(await keys()).toEqual([]);
  expect(await putCopy(meta("b"), text(), NOW, yes)).toBe(true);
});

it("forgets a copy after its time", async () => {
  await putCopy(meta("a"), text(), NOW, yes);
  expect(await listCopies(NOW + OFFLINE_MAX_AGE_MS)).toEqual([]);
  expect(await takeCopy("a", NOW + OFFLINE_MAX_AGE_MS)).toBeNull();
  expect(await keys()).toEqual([]);
});

it("makes room once when the browser gives less than the cap, then gives up quietly", async () => {
  for (const key of ["a", "b", "c", "d"]) await putCopy(meta(key), text(), NOW, yes);
  const put = IDBObjectStore.prototype.put;
  let refusals = 1;
  vi.spyOn(IDBObjectStore.prototype, "put").mockImplementation(function (this: IDBObjectStore, ...args: Parameters<typeof put>) {
    if (this.name === "texts" && refusals > 0) { refusals -= 1; quotaAbort(this.transaction); return {} as IDBRequest<IDBValidKey>; }
    return put.apply(this, args);
  });
  expect(await putCopy(meta("e"), text(), NOW, yes)).toBe(true);
  expect(await keys()).toEqual(["e", "d", "c"]);
  refusals = 2;
  expect(await putCopy(meta("f"), text(), NOW, yes)).toBe(false);
});

/** What a full disk does: the transaction ends with QuotaExceededError. */
function quotaAbort(tx: IDBTransaction): void {
  Object.defineProperty(tx, "error", { value: new DOMException("full", "QuotaExceededError") });
  tx.abort();
}

it("is empty and harmless where the browser has no storage", async () => {
  vi.spyOn(IDBFactory.prototype, "open").mockImplementation(() => { throw new DOMException("no", "SecurityError"); });
  expect(await putCopy(meta("a"), text(), NOW, yes)).toBe(false);
  expect(await listCopies(NOW)).toEqual([]);
  expect(await takeCopy("a", NOW)).toBeNull();
});
