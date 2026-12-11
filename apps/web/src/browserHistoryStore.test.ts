import { scopeThreadRef } from "~/runtime-overrides/client-runtime/environment/index.ts";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { afterEach, describe, expect, it } from "vitest";

import {
  BROWSER_HISTORY_MAX_ENTRIES_PER_THREAD,
  migratePersistedBrowserHistoryState,
  normalizeHistoryUrl,
  readThreadRecentHistory,
  recordTitleForThread,
  recordVisitForThread,
  removeUrlForThread,
  resetBrowserHistoryForTests,
} from "./browserHistoryStore";

const threadA = scopeThreadRef(EnvironmentId.make("env-1"), ThreadId.make("thread-a"));
const threadB = scopeThreadRef(EnvironmentId.make("env-1"), ThreadId.make("thread-b"));

afterEach(() => {
  resetBrowserHistoryForTests();
});

describe("browserHistoryStore", () => {
  it("normalizes URLs, strips credentials, and rejects invalid or oversized URLs", () => {
    expect(normalizeHistoryUrl("https://user:secret@example.com/path?a=1")).toBe(
      "https://example.com/path?a=1",
    );
    expect(normalizeHistoryUrl("http://localhost:3000")).toBe("http://localhost:3000/");
    expect(normalizeHistoryUrl("javascript:alert(1)")).toBeNull();
    expect(normalizeHistoryUrl(`https://example.com/${"a".repeat(2100)}`)).toBeNull();
  });

  it("records visits per thread in most-recent-first order, deduplicates, and preserves titles", () => {
    recordVisitForThread(threadA, "https://one.test/page", 100);
    recordVisitForThread(threadA, "https://two.test/", 200);
    recordTitleForThread(threadA, "https://one.test/page/", "Page One");
    recordVisitForThread(threadA, "https://one.test/page", 300);
    recordVisitForThread(threadB, "https://other.test/", 150);

    expect(readThreadRecentHistory(threadA)).toEqual([
      { url: "https://one.test/page", lastVisitedAt: 300, title: "Page One" },
      { url: "https://two.test/", lastVisitedAt: 200 },
    ]);
    expect(readThreadRecentHistory(threadB)).toEqual([
      { url: "https://other.test/", lastVisitedAt: 150 },
    ]);

    removeUrlForThread(threadA, "https://two.test/");
    expect(readThreadRecentHistory(threadA)).toEqual([
      { url: "https://one.test/page", lastVisitedAt: 300, title: "Page One" },
    ]);
  });

  it("caps history entries per thread", () => {
    for (let i = 0; i < BROWSER_HISTORY_MAX_ENTRIES_PER_THREAD + 10; i += 1) {
      recordVisitForThread(threadA, `https://site-${i}.test/`, 1_000 + i);
    }
    const entries = readThreadRecentHistory(threadA, 100);
    expect(entries).toHaveLength(BROWSER_HISTORY_MAX_ENTRIES_PER_THREAD);
    expect(entries[0]?.url).toBe(`https://site-${BROWSER_HISTORY_MAX_ENTRIES_PER_THREAD + 9}.test/`);
  });

  it("migrates persisted history cleanly while dropping invalid rows and duplicates", () => {
    const migrated = migratePersistedBrowserHistoryState({
      byThreadKey: {
        "env-1:thread-a": [
          { url: "https://dup.test/", lastVisitedAt: 100, title: "Older" },
          { url: "https://dup.test/", lastVisitedAt: 200, title: "Newer" },
          { url: "javascript:bad", lastVisitedAt: 300 },
          { url: "https://valid.test/", lastVisitedAt: Number.NaN },
          { url: "https://user:pass@clean.test/docs", lastVisitedAt: 150, title: "  Docs  " },
        ],
        bad: "not-an-array",
      },
    });

    expect(migrated.byThreadKey).toEqual({
      "env-1:thread-a": [
        { url: "https://dup.test/", lastVisitedAt: 200, title: "Newer" },
        { url: "https://clean.test/docs", lastVisitedAt: 150, title: "Docs" },
      ],
    });
  });
});
