import { afterEach, describe, expect, it } from "vitest";
import {
  countChangesByStatus,
  DEFAULT_CHANGES_FILTER,
  filterChangeFiles,
  hasActiveChangesFilter,
  isGeneratedDiffPath,
  isTestDiffPath,
  matchesChangesFilter,
  normalizeChangeStatus,
  selectChangesFilter,
  useChangesFilterStore,
  type ChangesFilterableFile,
} from "./changesFilterStore.ts";

const SAMPLE_FILES: readonly ChangesFilterableFile[] = [
  { path: "src/app.ts", previousPath: null, changeType: "change" },
  { path: "src/feature.ts", previousPath: "src/legacyFeature.ts", changeType: "renamed" },
  { path: "src/newHelper.ts", previousPath: null, changeType: "new" },
  { path: "docs/old.md", previousPath: null, changeType: "deleted" },
  { path: "src/app.test.tsx", previousPath: null, changeType: "change" },
  { path: "tests/integration/flow.spec.ts", previousPath: null, changeType: "added" },
  { path: "src/__snapshots__/card.test.tsx.snap", previousPath: null, changeType: "change" },
  { path: "pnpm-lock.yaml", previousPath: null, changeType: "change" },
  { path: "packages/contracts/types.gen.ts", previousPath: null, changeType: "change" },
  { path: "public/bundle.min.js", previousPath: null, changeType: "new" },
];

afterEach(() => {
  useChangesFilterStore.setState({ byThreadId: {} });
});

describe("changesFilterStore pure helpers", () => {
  it("normalizes change statuses consistently", () => {
    expect(normalizeChangeStatus("new")).toBe("added");
    expect(normalizeChangeStatus("added")).toBe("added");
    expect(normalizeChangeStatus(" ADDED ")).toBe("added");
    expect(normalizeChangeStatus("deleted")).toBe("deleted");
    expect(normalizeChangeStatus("Deleted")).toBe("deleted");
    expect(normalizeChangeStatus("change")).toBe("modified");
    expect(normalizeChangeStatus("modified")).toBe("modified");
    expect(normalizeChangeStatus("renamed")).toBe("modified");
    expect(normalizeChangeStatus(null)).toBe("modified");
    expect(normalizeChangeStatus(undefined)).toBe("modified");
  });

  it("identifies test diff paths accurately without false positives", () => {
    expect(isTestDiffPath("src/app.test.ts")).toBe(true);
    expect(isTestDiffPath("src/app.browser.test.tsx")).toBe(true);
    expect(isTestDiffPath("src/utils.spec.js")).toBe(true);
    expect(isTestDiffPath("src/__tests__/modal.tsx")).toBe(true);
    expect(isTestDiffPath("tests/e2e/smoke.ts")).toBe(true);
    expect(isTestDiffPath("crates/host/tests/checkpoint.rs")).toBe(true);
    expect(isTestDiffPath("pkg/server_test.go")).toBe(true);
    expect(isTestDiffPath("py/test_runner.py")).toBe(true);
    expect(isTestDiffPath("src\\__tests__\\win.ts")).toBe(true);
    expect(isTestDiffPath("src/__snapshots__/card.test.tsx.snap")).toBe(true);

    expect(isTestDiffPath("src/app.ts")).toBe(false);
    expect(isTestDiffPath("src/latest/index.ts")).toBe(false);
    expect(isTestDiffPath("src/contest.ts")).toBe(false);
    expect(isTestDiffPath("src/inspection.ts")).toBe(false);
  });

  it("identifies generated and lockfile diff paths via canonical changedFileKind rules", () => {
    expect(isGeneratedDiffPath("pnpm-lock.yaml")).toBe(true);
    expect(isGeneratedDiffPath("apps/web/package-lock.json")).toBe(true);
    expect(isGeneratedDiffPath("yarn.lock")).toBe(true);
    expect(isGeneratedDiffPath("Cargo.lock")).toBe(true);
    expect(isGeneratedDiffPath("packages/contracts/fixtures.gen.ts")).toBe(true);
    expect(isGeneratedDiffPath("src/schema.generated.ts")).toBe(true);
    expect(isGeneratedDiffPath("public/app.min.js")).toBe(true);
    expect(isGeneratedDiffPath("src/__generated__/schema.ts")).toBe(true);
    expect(isGeneratedDiffPath("proto/service.pb.go")).toBe(true);

    expect(isGeneratedDiffPath("src/generator.ts")).toBe(false);
    expect(isGeneratedDiffPath("src/snapshot.ts")).toBe(false);
    expect(isGeneratedDiffPath("src/distribute.ts")).toBe(false);
    expect(isGeneratedDiffPath("src/minimal.ts")).toBe(false);
  });

  it("counts files by normalized status", () => {
    expect(countChangesByStatus(SAMPLE_FILES)).toEqual({
      all: 10,
      added: 3,
      modified: 6,
      deleted: 1,
    });
    expect(countChangesByStatus([])).toEqual({
      all: 0,
      added: 0,
      modified: 0,
      deleted: 0,
    });
  });

  it("reports whether a filter is active", () => {
    expect(hasActiveChangesFilter(DEFAULT_CHANGES_FILTER)).toBe(false);
    expect(hasActiveChangesFilter({ ...DEFAULT_CHANGES_FILTER, query: "   " })).toBe(false);
    expect(hasActiveChangesFilter({ ...DEFAULT_CHANGES_FILTER, query: "src" })).toBe(true);
    expect(hasActiveChangesFilter({ ...DEFAULT_CHANGES_FILTER, status: "added" })).toBe(true);
    expect(hasActiveChangesFilter({ ...DEFAULT_CHANGES_FILTER, hideTests: true })).toBe(true);
    expect(hasActiveChangesFilter({ ...DEFAULT_CHANGES_FILTER, hideGenerated: true })).toBe(true);
  });

  it("filters files by query (path or previousPath), status, hideTests, and hideGenerated", () => {
    expect(filterChangeFiles(SAMPLE_FILES, DEFAULT_CHANGES_FILTER)).toHaveLength(SAMPLE_FILES.length);

    // Case-insensitive substring on path and previousPath
    const legacyMatches = filterChangeFiles(SAMPLE_FILES, {
      ...DEFAULT_CHANGES_FILTER,
      query: "LEGACYFEATURE",
    });
    expect(legacyMatches.map((f) => f.path)).toEqual(["src/feature.ts"]);

    // Status filter
    expect(
      filterChangeFiles(SAMPLE_FILES, { ...DEFAULT_CHANGES_FILTER, status: "deleted" }).map(
        (f) => f.path,
      ),
    ).toEqual(["docs/old.md"]);

    // Hide tests + hide generated
    expect(
      filterChangeFiles(SAMPLE_FILES, {
        ...DEFAULT_CHANGES_FILTER,
        hideTests: true,
        hideGenerated: true,
      }).map((f) => f.path),
    ).toEqual(["src/app.ts", "src/feature.ts", "src/newHelper.ts", "docs/old.md"]);

    // Combined filter
    expect(
      matchesChangesFilter(
        { path: "src/newHelper.ts", previousPath: null, changeType: "new" },
        { query: "helper", status: "added", hideTests: true, hideGenerated: true },
      ),
    ).toBe(true);
    expect(
      matchesChangesFilter(
        { path: "src/newHelper.test.ts", previousPath: null, changeType: "new" },
        { query: "helper", status: "added", hideTests: true, hideGenerated: true },
      ),
    ).toBe(false);
  });
});

describe("useChangesFilterStore", () => {
  it("stores independent per-thread filter state and resets/clears cleanly", () => {
    const store = useChangesFilterStore.getState();

    store.setQuery("t-1", "src/");
    store.setStatus("t-1", "added");
    store.toggleHideTests("t-1");
    store.toggleHideGenerated("t-2");

    expect(selectChangesFilter(useChangesFilterStore.getState().byThreadId, "t-1")).toEqual({
      query: "src/",
      status: "added",
      hideTests: true,
      hideGenerated: false,
    });
    expect(selectChangesFilter(useChangesFilterStore.getState().byThreadId, "t-2")).toEqual({
      query: "",
      status: "all",
      hideTests: false,
      hideGenerated: true,
    });
    expect(selectChangesFilter(useChangesFilterStore.getState().byThreadId, "t-unknown")).toBe(
      DEFAULT_CHANGES_FILTER,
    );

    store.resetFilter("t-1");
    expect(selectChangesFilter(useChangesFilterStore.getState().byThreadId, "t-1")).toBe(
      DEFAULT_CHANGES_FILTER,
    );
    expect("t-1" in useChangesFilterStore.getState().byThreadId).toBe(false);
    expect("t-2" in useChangesFilterStore.getState().byThreadId).toBe(true);

    store.clearThread("t-2");
    expect("t-2" in useChangesFilterStore.getState().byThreadId).toBe(false);
  });

  it("prunes entry when toggled back to exact default while preserving whitespace query while typing", () => {
    const store = useChangesFilterStore.getState();
    store.setQuery("t-space", " ");
    expect(selectChangesFilter(useChangesFilterStore.getState().byThreadId, "t-space").query).toBe(
      " ",
    );
    store.setQuery("t-space", "");
    expect("t-space" in useChangesFilterStore.getState().byThreadId).toBe(false);
  });
});
