// The demo host serves workspace search as goat2-host does (P3-F): a read whose clientRequestId is reserved with its
// arguments; an identical repeat searches again (never a replayed answer), other arguments or another command
// under the same key answer idempotency_conflict.
import { expect, it } from "vitest";
import { openCommandHost } from "./__tests__/fakeHostFixtures.ts";

it("reserves a search's key with its arguments and searches again for an identical repeat", async () => {
  const { command: ask } = await openCommandHost();
  const names = (query: string) => ({ type: "workspace_search_entries" as const, input: { cwd: "/demo", query, limit: 20 } });
  const first = await ask(names("src"), "k1");
  expect(first.ok).toBe(true);
  expect(first.value?.workspaceSearchEntries?.entries.length).toBeGreaterThan(0);
  expect(first.value?.workspaceSearchEntries?.entries.every((e) => e.path.toLowerCase().includes("src"))).toBe(true);
  const again = await ask(names("src"), "k1");
  expect(again.ok).toBe(true);
  expect(again.value?.deduped).toBeUndefined();
  expect((await ask(names("other"), "k1")).error?.reason).toBe("idempotency_conflict");
  const lines = { type: "workspace_search_contents" as const, input: { cwd: "/demo", query: "x", limit: 5, caseSensitive: false, wholeWord: false, useRegex: false } };
  expect((await ask(lines, "k1")).error?.reason).toBe("idempotency_conflict");
  const content = await ask(lines, "k2");
  expect(content.value?.workspaceSearchContents).toEqual({ matches: [], truncated: false });
  expect((await ask(lines, "k2")).value?.deduped).toBeUndefined();
  expect((await ask(names("src"), "k2")).error?.reason).toBe("idempotency_conflict");
});
