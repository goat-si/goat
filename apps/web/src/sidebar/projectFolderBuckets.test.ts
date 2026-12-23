import { describe, expect, it } from "vitest";
import type { EnvironmentThreadShell } from "@goat2/client/runtime/state/models";
import { bucketCollapsed, folderBucketsOf, type FolderMember } from "./projectFolderBuckets.ts";

function member(
  id: string,
  root: string,
  options: {
    scope?: string;
    machineName?: string;
    repositoryKey?: string | null;
    title?: string;
    exact?: boolean;
  } = {},
): FolderMember {
  return {
    thread: { id, environmentId: options.scope || "local" } as unknown as EnvironmentThreadShell,
    scope: options.scope ?? "node-cc01",
    machineName: options.scope === "" ? undefined : (options.machineName ?? "cc-01"),
    repositoryKey: options.repositoryKey ?? null,
    root,
    title: options.title ?? (root.split(/[\\/]+/).filter(Boolean).at(-1) ?? root),
    exact: options.exact ?? true,
  };
}

describe("folderBucketsOf cross-machine unification", () => {
  it("strips internal bare-repo cache suffixes and unifies bare and review checkouts across machines", () => {
    const buckets = folderBucketsOf([
      member("bare-cc01", "/home/ubuntu/.goat2/repos/github.com/goat-si/goat--daba010135ed.git", {
        repositoryKey: "github.com/goat-si/goat",
      }),
      member("bare-studio", "/Users/jun/.goat2/repos/github.com/goat-si/goat--daba010135ed.git", {
        scope: "node-studio",
        machineName: "mac-studio",
        repositoryKey: "github.com/goat-si/goat",
      }),
      member("review-studio", "/Users/jun/Developer/goat2_review", {
        scope: "node-studio",
        machineName: "mac-studio",
        repositoryKey: "github.com/goat-si/goat",
      }),
    ]);
    expect(buckets).toHaveLength(1);
    expect(buckets[0]).toMatchObject({
      key: "folder:repo:github.com/goat-si/goat",
      displayName: "goat",
      machineName: undefined,
      pathHint: undefined,
    });
    expect(buckets[0]!.threads.map((t) => t.id).sort()).toEqual(["bare-cc01", "bare-studio", "review-studio"]);
  });

  it("never transitively merges distinct repository keys through a shared physical path or unkeyed card", () => {
    const buckets = folderBucketsOf([
      member("old-key", "/home/ubuntu/Developer/app", { repositoryKey: "github.com/org/old-app" }),
      member("new-key", "/home/ubuntu/Developer/app", { repositoryKey: "github.com/org/new-app" }),
      member("unkeyed-bridge", "/home/ubuntu/Developer/app", { repositoryKey: null }),
      member("remote-old", "/srv/app", {
        scope: "node-lidge",
        machineName: "lidge",
        repositoryKey: "github.com/org/old-app",
      }),
    ]);
    const rowsByKey = Object.fromEntries(
      buckets.map((b) => [b.key, b.threads.map((t) => t.id).sort()]),
    );
    expect(rowsByKey).toEqual({
      "folder:repo:github.com/org/old-app": ["old-key", "remote-old"],
      "folder:repo:github.com/org/new-app": ["new-key"],
      "folder:@node-cc01:/home/ubuntu/Developer/app": ["unkeyed-bridge"],
    });
  });

  it("respects separate grouping mode by keeping folder buckets split per machine and path", () => {
    const buckets = folderBucketsOf(
      [
        member("a", "/home/ubuntu/Developer/goat", { repositoryKey: "github.com/goat-si/goat" }),
        member("b", "/home/ubuntu/Developer/goat", {
          scope: "node-lidge",
          machineName: "lidge",
          repositoryKey: "github.com/goat-si/goat",
        }),
      ],
      { groupingMode: "separate" },
    );
    expect(buckets.map((b) => ({ key: b.key, name: b.displayName, machine: b.machineName }))).toEqual([
      { key: "folder:@node-cc01:/home/ubuntu/Developer/goat", name: "goat", machine: "cc-01" },
      { key: "folder:@node-lidge:/home/ubuntu/Developer/goat", name: "goat", machine: "lidge" },
    ]);
  });

  it("disambiguates two distinct repositories with identical folder paths using repository owner", () => {
    const buckets = folderBucketsOf([
      member("a", "/home/ubuntu/Developer/goat", { repositoryKey: "github.com/goat-si/goat" }),
      member("b", "/home/ubuntu/Developer/goat", {
        scope: "node-lidge",
        machineName: "lidge",
        repositoryKey: "github.com/someone/goat",
      }),
    ]);
    expect(buckets.map((b) => ({ key: b.key, name: b.displayName, pathHint: b.pathHint }))).toEqual([
      { key: "folder:repo:github.com/goat-si/goat", name: "goat", pathHint: "goat-si" },
      { key: "folder:repo:github.com/someone/goat", name: "goat", pathHint: "someone" },
    ]);
  });

  it("honors per-checkout separate overrides and repository_path relative paths in fallback buckets", () => {
    const overridden = folderBucketsOf(
      [
        member("a", "/home/ubuntu/Developer/goat", { repositoryKey: "github.com/goat-si/goat" }),
        member("b", "/home/ubuntu/Developer/goat2_review", {
          scope: "node-lidge",
          machineName: "lidge",
          repositoryKey: "github.com/goat-si/goat",
        }),
      ],
      {
        grouping: {
          sidebarProjectGroupingMode: "repository",
          sidebarProjectGroupingOverrides: { "node-lidge:/home/ubuntu/Developer/goat2_review": "separate" },
        },
      },
    );
    expect(overridden.map((b) => b.key).sort()).toEqual([
      "folder:@node-lidge:/home/ubuntu/Developer/goat2_review",
      "folder:repo:github.com/goat-si/goat",
    ]);

    const mono = folderBucketsOf(
      [
        { ...member("web-a", "/home/ubuntu/goat", { repositoryKey: "github.com/goat-si/goat" }), cardFolder: "/home/ubuntu/goat/apps/web" },
        { ...member("web-b", "/srv/goat", { scope: "node-lidge", machineName: "lidge", repositoryKey: "github.com/goat-si/goat" }), cardFolder: "/srv/goat/apps/web" },
        { ...member("mob-a", "/home/ubuntu/goat", { repositoryKey: "github.com/goat-si/goat" }), cardFolder: "/home/ubuntu/goat/apps/mobile" },
      ],
      { groupingMode: "repository_path" },
    );
    const byKey = Object.fromEntries(mono.map((b) => [b.key, b.threads.map((t) => t.id).sort()]));
    expect(byKey).toEqual({
      "folder:repo:github.com/goat-si/goat::apps/web": ["web-a", "web-b"],
      "folder:repo:github.com/goat-si/goat::apps/mobile": ["mob-a"],
    });
  });

  it("matches physical linked-worktree overrides rather than checkout.mainRoot in fallback buckets", () => {
    const mainCard = {
      ...member("main", "/Users/dev/goat", { scope: "", repositoryKey: "github.com/goat-si/goat" }),
      cardFolder: "/Users/dev/goat",
      physicalPaths: ["/Users/dev/goat"],
    };
    const linkedWtCard = {
      ...member("wt-b", "/Users/dev/goat", { scope: "", repositoryKey: "github.com/goat-si/goat" }),
      cardFolder: "/Users/dev/goat-wt-b",
      physicalPaths: ["/Users/dev/goat-wt-b"],
    };
    const buckets = folderBucketsOf([mainCard, linkedWtCard], {
      grouping: {
        sidebarProjectGroupingMode: "repository",
        sidebarProjectGroupingOverrides: { "goat2-local:/Users/dev/goat-wt-b": "separate" },
      },
    });
    expect(
      buckets
        .map((b) => ({ key: b.key, name: b.displayName, ids: b.threads.map((t) => t.id) }))
        .sort((a, b) => a.key.localeCompare(b.key)),
    ).toEqual([
      { key: "folder:/Users/dev/goat-wt-b", name: "goat-wt-b", ids: ["wt-b"] },
      { key: "folder:repo:github.com/goat-si/goat", name: "goat", ids: ["main"] },
    ]);

    // Conversely, an override on main checkout A does not hijack linked worktree B's grouping mode.
    const reverseBuckets = folderBucketsOf([mainCard, linkedWtCard], {
      grouping: {
        sidebarProjectGroupingMode: "repository",
        sidebarProjectGroupingOverrides: { "goat2-local:/Users/dev/goat": "separate" },
      },
    });
    expect(
      reverseBuckets
        .map((b) => ({ key: b.key, ids: b.threads.map((t) => t.id) }))
        .sort((a, b) => a.key.localeCompare(b.key)),
    ).toEqual([
      { key: "folder:/Users/dev/goat", ids: ["main"] },
      { key: "folder:repo:github.com/goat-si/goat", ids: ["wt-b"] },
    ]);
  });

  it("groups local-only and single-remote clones by rootCommitSha while blocking distinct-remote false merges across all permutations", () => {
    const shaA = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const shaB = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    // Two local-only checkouts (no remote) sharing rootCommitSha unify across machines.
    const localOnly = folderBucketsOf([
      { ...member("local-1", "/Users/dev/scratch-repo", { scope: "" }), rootCommitSha: shaA },
      {
        ...member("remote-1", "/home/ubuntu/scratch-repo", { scope: "node-lidge", machineName: "lidge" }),
        rootCommitSha: shaA,
      },
    ]);
    expect(localOnly).toHaveLength(1);
    expect(localOnly[0]).toMatchObject({
      key: `folder:root:${shaA}`,
      displayName: "scratch-repo",
      machineName: undefined,
    });

    // Unkeyed local clone + single confirmed remote clone sharing rootCommitSha unify into the remote repo bucket.
    const mixedSingle = folderBucketsOf([
      { ...member("local-unkeyed", "/Users/dev/goat-local", { scope: "" }), rootCommitSha: shaA },
      {
        ...member("remote-keyed", "/home/ubuntu/goat", {
          scope: "node-lidge",
          machineName: "lidge",
          repositoryKey: "github.com/goat-si/goat",
        }),
        rootCommitSha: shaA,
      },
    ]);
    expect(mixedSingle).toHaveLength(1);
    expect(mixedSingle[0]).toMatchObject({
      key: "folder:repo:github.com/goat-si/goat",
      displayName: "goat",
    });

    // Two distinct confirmed remote repos sharing the same root commit (template/fork) + an unkeyed clone
    // + a multi-SHA bridge MUST NEVER merge distinct remote repos and MUST be 100% permutation-invariant.
    const baseItems: FolderMember[] = [
      {
        ...member("app-a", "/Users/dev/app-a", { scope: "", repositoryKey: "github.com/org/app-a" }),
        rootCommitSha: shaA,
      },
      {
        ...member("app-b", "/Users/dev/app-b", { scope: "", repositoryKey: "github.com/org/app-b" }),
        rootCommitSha: shaA,
      },
      {
        ...member("unkeyed-1", "/Users/dev/unkeyed-1", { scope: "" }),
        rootCommitSha: shaA,
      },
      {
        ...member("unkeyed-2", "/home/ubuntu/unkeyed-2", { scope: "node-lidge", machineName: "lidge" }),
        rootCommitSha: shaA,
      },
      {
        ...member("other-sha", "/Users/dev/other", { scope: "" }),
        rootCommitSha: shaB,
      },
    ];
    const summarize = (items: FolderMember[]) =>
      folderBucketsOf(items)
        .map((b) => ({ key: b.key, ids: b.threads.map((t) => t.id).sort() }))
        .sort((a, b) => a.key.localeCompare(b.key));
    const expected = [
      { key: "folder:repo:github.com/org/app-a", ids: ["app-a"] },
      { key: "folder:repo:github.com/org/app-b", ids: ["app-b"] },
      { key: `folder:root:${shaA}`, ids: ["unkeyed-1", "unkeyed-2"] },
      { key: `folder:root:${shaB}`, ids: ["other-sha"] },
    ];
    expect(summarize(baseItems)).toEqual(expected);
    expect(summarize([...baseItems].reverse())).toEqual(expected);
    expect(summarize([baseItems[2]!, baseItems[0]!, baseItems[4]!, baseItems[1]!, baseItems[3]!])).toEqual(expected);
    expect(summarize([baseItems[1]!, baseItems[3]!, baseItems[0]!, baseItems[2]!, baseItems[4]!])).toEqual(expected);

    // Conflicted SHA buckets must NEVER share `folder:root:<sha>` collapse aliases.
    const conflictedBuckets = folderBucketsOf(baseItems);
    const collapsedUnkeyed = new Set([`folder:root:${shaA}`]);
    for (const bucket of conflictedBuckets) {
      if (bucket.key === `folder:root:${shaA}`) {
        expect(bucketCollapsed(collapsedUnkeyed, bucket)).toBe(true);
      } else {
        expect(bucketCollapsed(collapsedUnkeyed, bucket)).toBe(false);
      }
    }

    // Per-card `separate` and `repository_path` overrides are strictly excluded from 2nd-tier Root SHA merges.
    const overrideExcluded = folderBucketsOf(
      [
        {
          ...member("local-1", "/Users/dev/scratch-a", { scope: "" }),
          cardFolder: "/Users/dev/scratch-a",
          physicalPaths: ["/Users/dev/scratch-a"],
          rootCommitSha: shaA,
        },
        {
          ...member("local-2", "/Users/dev/scratch-b", { scope: "" }),
          cardFolder: "/Users/dev/scratch-b",
          physicalPaths: ["/Users/dev/scratch-b"],
          rootCommitSha: shaA,
        },
      ],
      {
        grouping: {
          sidebarProjectGroupingMode: "repository",
          sidebarProjectGroupingOverrides: { "goat2-local:/Users/dev/scratch-b": "separate" },
        },
      },
    );
    expect(overrideExcluded.map((b) => b.key).sort()).toEqual([
      "folder:/Users/dev/scratch-b",
      `folder:root:${shaA}`,
    ]);
  });
});
