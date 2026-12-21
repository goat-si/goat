import { EnvironmentId, ProjectId } from "@goat2/contracts";
import type { EnvironmentProject } from "@goat2/client-runtime/state/shell";
import { describe, expect, it } from "vite-plus/test";

import { buildHomeProjectScopes } from "../home/homeThreadList";
import {
  buildProjectPickerRows,
  displayWorkspacePath,
  managedWorktreeSourceFolder,
} from "./new-task-project-picker";

function project(
  environmentId: string,
  workspaceRoot: string,
  repositoryKey?: string,
): EnvironmentProject {
  return {
    environmentId: EnvironmentId.make(environmentId),
    id: ProjectId.make("goat2-folder:" + workspaceRoot),
    title: workspaceRoot.split("/").pop() || workspaceRoot,
    workspaceRoot,
    repositoryIdentity: repositoryKey
      ? {
          canonicalKey: repositoryKey,
          locator: { source: "git-remote", remoteName: "origin", remoteUrl: repositoryKey },
        }
      : null,
    defaultModelSelection: null,
    scripts: [],
    createdAt: "2026-12-01T00:00:00.000Z",
    updatedAt: "2026-12-01T00:00:00.000Z",
  } as EnvironmentProject;
}

const LABELS = new Map([
  ["mac", "juns-macbook-pro"],
  ["lidge", "lidge"],
  ["a", "pen-cc-01"],
  ["b", "pen-cc-02"],
  ["c", "pen-cc-03"],
]);

function rows(projects: ReadonlyArray<EnvironmentProject>, threads: ReadonlyArray<never> = []) {
  return buildProjectPickerRows({
    scopes: buildHomeProjectScopes({
      projects,
      environmentId: null,
      projectGroupingMode: "repository",
    }),
    threads,
    environmentLabels: LABELS,
  }).map((row) => [row.title, row.subtitle, row.scope.projects.length]);
}

describe("buildProjectPickerRows", () => {
  it("keeps two different folders of one name on one machine apart, and drops a worktree it cannot place", () => {
    expect(
      rows([
        project("mac", "/Users/jun/a/app"),
        project("mac", "/Users/jun/b/app"),
        project("lidge", "/home/lidgeai/app"),
        project("mac", "/Users/jun/.goat2/worktrees/app/feature-0123456789abcdef"),
      ]),
    ).toEqual([
      ["app", "juns-macbook-pro · ~/a/app", 1],
      ["app", "juns-macbook-pro · ~/b/app", 1],
      ["app", "lidge · ~/app", 1],
    ]);
  });

  it("groups by repository identity first and never merges known repositories by name", () => {
    expect(
      rows([
        project("mac", "/Users/jun/Developer/goat2", "github.com/goat-si/goat"),
        project("lidge", "/home/lidgeai/src/goat2", "github.com/goat-si/goat"),
        project("a", "/home/ubuntu/goat2", "github.com/someone/goat2"),
        project("b", "/home/ubuntu/goat2"),
      ]),
    ).toEqual([
      ["goat2", "juns-macbook-pro, lidge", 2],
      ["goat2", "pen-cc-01 · ~/goat2", 1],
      ["goat2", "pen-cc-02 · ~/goat2", 1],
    ]);
  });

  it("reads a ~ cwd as the same folder and caps the machine list", () => {
    expect(
      rows([
        project("mac", "~/Developer/goat2_review"),
        project("mac", "/Users/jun/Developer/goat2_review"),
      ]),
    ).toEqual([["goat2_review", "juns-macbook-pro · ~/Developer/goat2_review", 2]]);
    expect(
      rows(
        ["mac", "lidge", "a", "b", "c"].map((environment) => project(environment, "/srv/goat2")),
      ),
    ).toEqual([["goat2", "juns-macbook-pro, lidge, pen-cc-01 +2", 5]]);
  });

  it("places a worktree its thread names even where its folder name is ambiguous", () => {
    const threads = [
      {
        environmentId: EnvironmentId.make("mac"),
        projectId: ProjectId.make("goat2-folder:/Users/jun/a/app"),
        worktreePath: "/Users/jun/.goat2/worktrees/app/feature-0123456789abcdef",
      },
    ] as never[];
    const scopes = buildHomeProjectScopes({
      projects: [
        project("mac", "/Users/jun/.goat2/worktrees/app/feature-0123456789abcdef"),
        project("mac", "/Users/jun/a/app"),
        project("mac", "/Users/jun/b/app"),
      ],
      environmentId: null,
      projectGroupingMode: "repository",
    });
    const result = buildProjectPickerRows({ scopes, threads, environmentLabels: LABELS });
    expect(result.map((row) => row.subtitle)).toEqual([
      "juns-macbook-pro · ~/a/app",
      "juns-macbook-pro · ~/b/app",
    ]);
    expect(result[0]!.scope.projectRefs.map((ref) => ref.projectId)).toEqual([
      "goat2-folder:/Users/jun/a/app",
      "goat2-folder:/Users/jun/.goat2/worktrees/app/feature-0123456789abcdef",
    ]);
  });

  it("recognizes GOAT data-folder worktrees and home folders", () => {
    expect(
      managedWorktreeSourceFolder("/home/lidgeai/.goat2/worktrees/goat2/x-a5eb898310ec7016"),
    ).toBe("goat2");
    expect(
      managedWorktreeSourceFolder(
        "/Users/jun/.goat/desktop-nightly/worktrees/goat/b-0123456789abcdef",
      ),
    ).toBe("goat");
    expect(
      managedWorktreeSourceFolder(
        "/home/ubuntu/.goat2/worktrees/goat--daba010135ed.git/lane-135dd0628862eb6b",
      ),
    ).toBe("goat");
    expect(
      managedWorktreeSourceFolder(
        "/home/ubuntu/.goat2/worktrees/goat--daba010135ed/fix-bare-repo-bootstrap-135dd0628862eb6b",
      ),
    ).toBe("goat");
    expect(managedWorktreeSourceFolder("/Users/jun/Developer/worktrees/app/feature")).toBeNull();
    expect(displayWorkspacePath("/Users/cpa")).toBe("~");
    expect(displayWorkspacePath("C:\\Users\\jun\\code\\app")).toBe("~/code/app");
    expect(displayWorkspacePath("/srv/app/")).toBe("/srv/app");
  });
});
