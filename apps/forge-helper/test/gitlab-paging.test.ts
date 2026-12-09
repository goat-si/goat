import assert from "node:assert/strict";
import { test } from "node:test";
import * as Effect from "effect/Effect";
import { pagedPath, readSplitPage } from "../src/drivers/gitlab-paging.ts";

const list = "projects/team%2Frepo/merge_requests/7/notes?per_page=100&page=3&order_by=created_at&sort=asc";

test("only a plain GET list page with one per_page and one page is re-paged", () => {
  const paged = pagedPath(["api", list], undefined);
  assert.ok(paged);
  assert.equal(paged.perPage, 100);
  assert.equal(paged.page, 3);
  assert.equal(paged.at(50, 5), "projects/team%2Frepo/merge_requests/7/notes?per_page=50&page=5&order_by=created_at&sort=asc");
  for (const [args, stdin] of [
    [["api", list, "--method", "POST"], undefined],
    [["api", list], "{}"],
    [["mr", "merge", "7"], undefined],
    [["api", "projects/team%2Frepo/merge_requests/7"], undefined],
    [["api", "graphql?per_page=2&page=1"], undefined],
    [["api", "projects/x/notes?per_page=2&per_page=4&page=1"], undefined],
    [["api", "projects/x/notes?per_page=2"], undefined],
    [["api", "projects/x/notes?per_page=1&page=1"], undefined],
    [["api", "projects/x/notes?per_page=101&page=1"], undefined],
    [["api", "projects/x/notes?per_page=02&page=1"], undefined],
    [["api", "projects/x/notes?per_page=20&page=0"], undefined],
  ] as const) assert.equal(pagedPath(args, stdin), null, JSON.stringify(args));
});

/** A list of `total` items where `heavy` pages (by item count) overflow; records every read. */
function source(total: number, overflows: (size: number) => boolean) {
  const reads: string[] = [];
  const read = (path: string) => Effect.sync(() => {
    const query = new URLSearchParams(path.split("?")[1]);
    const size = Number(query.get("per_page")), page = Number(query.get("page"));
    reads.push(size + "/" + page);
    if (overflows(size)) return null;
    const items = [];
    for (let index = (page - 1) * size; index < Math.min(page * size, total); index++) items.push(index);
    return JSON.stringify(items);
  });
  return { reads, read };
}

test("an odd page size splits by its smallest factor and keeps item order", async () => {
  const paged = pagedPath(["api", "projects/x/merge_requests?per_page=21&page=2"], undefined);
  assert.ok(paged);
  const { reads, read } = source(100, (size) => size > 7);
  const outcome = await Effect.runPromise(readSplitPage(paged, read));
  assert.deepEqual(outcome, { kind: "ok", stdout: JSON.stringify(Array.from({ length: 21 }, (_, i) => 21 + i)) });
  assert.deepEqual(reads, ["7/4", "7/5", "7/6"]);
});

test("a short sub-page ends the list without reading later sub-pages", async () => {
  const paged = pagedPath(["api", "projects/x/notes?per_page=100&page=1"], undefined);
  assert.ok(paged);
  const { reads, read } = source(30, (size) => size > 25);
  const outcome = await Effect.runPromise(readSplitPage(paged, read));
  assert.deepEqual(outcome, { kind: "ok", stdout: JSON.stringify(Array.from({ length: 30 }, (_, i) => i)) });
  assert.deepEqual(reads, ["50/1", "25/1", "25/2"]);
});

test("a malformed or oversized sub-page is invalid and a budget overrun is too_large", async () => {
  const paged = pagedPath(["api", "projects/x/notes?per_page=4&page=1"], undefined);
  assert.ok(paged);
  for (const reply of ["{}", "not json", "", "  \n", JSON.stringify([1, 2, 3])]) {
    assert.deepEqual(await Effect.runPromise(readSplitPage(paged, () => Effect.succeed(reply))), { kind: "invalid" }, reply);
  }
  // A full first sub-page followed by empty output is malformed, never the end of the list.
  const halves = (second: string) => (path: string) => Effect.succeed(path.includes("page=1") ? "[1,2]" : second);
  for (const second of ["", " "]) assert.deepEqual(await Effect.runPromise(readSplitPage(paged, halves(second))), { kind: "invalid" });
  assert.deepEqual(await Effect.runPromise(readSplitPage(paged, halves("[]"))), { kind: "ok", stdout: "[1,2]" });
  const { read } = source(4, () => false);
  assert.deepEqual(await Effect.runPromise(readSplitPage(paged, read, 6)), { kind: "too_large" });
  assert.deepEqual(await Effect.runPromise(readSplitPage(paged, () => Effect.succeed(null))), { kind: "too_large" });
});
