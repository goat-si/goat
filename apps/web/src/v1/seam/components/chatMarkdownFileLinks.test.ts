import { afterEach, describe, expect, it, vi } from "vitest";
import * as Cause from "effect/Cause";
import { AsyncResult } from "effect/reactivity";
import {
  EnvironmentId,
  ProjectId,
  type ProjectEntry,
  type ProjectSearchEntriesResult,
} from "@goat2/contracts";
import type { ProjectSearchEntriesInput } from "@goat2/contracts-rs";

import type { HostClient } from "../../../host/client.ts";
import { appAtomRegistry } from "../../rpc/atomRegistry";
import { threadKey } from "../../../host/threadIdentity.ts";
import { setGoat2FilesClient } from "../goat2/files/hostFiles.ts";
import { projectEnvironment } from "../state/projects.ts";
import {
  findChatFileLinkMatch,
  resolveCrossProjectLocalMediaCwd,
  type ChatFileLinkEntrySearcher,
} from "./chatMarkdownFileLinks.ts";

const ENV_ID = EnvironmentId.make("goat2-local");

function successResult(entries: ReadonlyArray<ProjectEntry>, truncated = false) {
  return AsyncResult.success<ProjectSearchEntriesResult, Error>({
    entries,
    truncated,
  });
}

function makeFakeHostClient(entries: ReadonlyArray<ProjectEntry>, truncated = false): {
  readonly client: HostClient;
  readonly workspaceSearchEntries: ReturnType<typeof vi.fn>;
} {
  const workspaceSearchEntries = vi.fn(async (_input: ProjectSearchEntriesInput) => ({
    ok: true,
    value: {
      workspaceSearchEntries: {
        entries: [...entries],
        truncated,
      },
    },
  }));
  return {
    client: { workspaceSearchEntries } as unknown as HostClient,
    workspaceSearchEntries,
  };
}

async function resolveSearchAtom(
  input: { readonly cwd: string; readonly query: string; readonly limit: number; readonly kind?: "file" | "directory" },
): Promise<AsyncResult.AsyncResult<ProjectSearchEntriesResult, Error>> {
  const atom = projectEnvironment.searchEntries({
    environmentId: ENV_ID,
    input,
  });
  return new Promise((resolve) => {
    const current = appAtomRegistry.get(atom);
    if (current._tag !== "Initial") {
      resolve(current);
      return;
    }
    const unsubscribe = appAtomRegistry.subscribe(atom, (next) => {
      if (next._tag !== "Initial") {
        unsubscribe();
        resolve(next);
      }
    });
  });
}

describe("projectEnvironment.searchEntries + findChatFileLinkMatch", () => {
  afterEach(() => {
    setGoat2FilesClient(null);
  });

  it("resolves projectEnvironment.searchEntries through hostFiles.ts", async () => {
    const { client, workspaceSearchEntries } = makeFakeHostClient([
      { path: "src/App.tsx", kind: "file" },
      { path: "src/main.tsx", kind: "file" },
    ]);
    setGoat2FilesClient(client);

    const result = await resolveSearchAtom({
      cwd: "/repo/search-atom-test",
      query: "App.tsx",
      limit: 20,
      kind: "file",
    });

    expect(workspaceSearchEntries).toHaveBeenCalledWith({
      cwd: "/repo/search-atom-test",
      query: "App.tsx",
      limit: 20,
      kind: "file",
    });
    expect(result._tag).toBe("Success");
    if (result._tag === "Success") {
      expect(result.value.entries).toEqual([
        { path: "src/App.tsx", kind: "file" },
        { path: "src/main.tsx", kind: "file" },
      ]);
      expect(result.value.truncated).toBe(false);
    }
  });

  it("resolves a unique normalized path match and returns null when root and nested suffixes are both present", async () => {
    const searchProjectEntries: ChatFileLinkEntrySearcher = vi.fn(async () =>
      successResult([
        { path: "src/App.tsx", kind: "file" },
        { path: "src/main.tsx", kind: "file" },
      ]),
    );

    const match = await findChatFileLinkMatch({
      workspaceRelativePath: "./src\\App.tsx",
      cwd: "/repo",
      environmentId: ENV_ID,
      searchProjectEntries,
    });

    expect(match).toBe("src/App.tsx");
    expect(searchProjectEntries).toHaveBeenCalledTimes(1);
    expect(searchProjectEntries).toHaveBeenCalledWith({
      environmentId: ENV_ID,
      input: { cwd: "/repo", query: "src/App.tsx", limit: 25, kind: "file" },
    });

    const ambiguousRootAndNested = await findChatFileLinkMatch({
      workspaceRelativePath: "src/App.tsx",
      cwd: "/repo",
      environmentId: ENV_ID,
      searchProjectEntries: async () =>
        successResult([
          { path: "apps/web/src/App.tsx", kind: "file" },
          { path: "src/App.tsx", kind: "file" },
        ]),
    });
    expect(ambiguousRootAndNested).toBeNull();
  });

  it("resolves unique suffix and bare basename matches, and rejects ambiguous multi-segment or unrelated paths", async () => {
    // Unique suffix match
    const uniqueSuffix = await findChatFileLinkMatch({
      workspaceRelativePath: "components/Button.tsx",
      cwd: "/repo",
      environmentId: ENV_ID,
      searchProjectEntries: async () =>
        successResult([
          { path: "apps/web/src/components/Button.tsx", kind: "file" },
          { path: "apps/web/src/components/IconButton.tsx", kind: "file" },
        ]),
    });
    expect(uniqueSuffix).toBe("apps/web/src/components/Button.tsx");

    // Multiple suffix matches on a multi-segment path -> null (matches v1 pickWorkspaceLinkMatch)
    const multiSegmentSuffix = await findChatFileLinkMatch({
      workspaceRelativePath: "components/Button.tsx",
      cwd: "/repo",
      environmentId: ENV_ID,
      searchProjectEntries: async () =>
        successResult([
          { path: "apps/web/src/components/Button.tsx", kind: "file" },
          { path: "apps/admin/src/components/Button.tsx", kind: "file" },
        ]),
    });
    expect(multiSegmentSuffix).toBeNull();

    // Unambiguous bare basename match
    const uniqueBasename = await findChatFileLinkMatch({
      workspaceRelativePath: "UniqueWidget.tsx",
      cwd: "/repo",
      environmentId: ENV_ID,
      searchProjectEntries: async () =>
        successResult([{ path: "apps/web/src/UniqueWidget.tsx", kind: "file" }]),
    });
    expect(uniqueBasename).toBe("apps/web/src/UniqueWidget.tsx");

    // Unrelated substring path -> null (must not match MyApp.tsx for App.tsx)
    const unrelated = await findChatFileLinkMatch({
      workspaceRelativePath: "App.tsx",
      cwd: "/repo",
      environmentId: ENV_ID,
      searchProjectEntries: async () =>
        successResult([{ path: "src/MyApp.tsx", kind: "file" }]),
    });
    expect(unrelated).toBeNull();
  });

  it("does not fall back to an unrelated basename when a qualified path is missing", async () => {
    const searchProjectEntries = vi.fn(async () =>
      successResult([{ path: "packages/shared/SpecialHelper.ts", kind: "file" }]),
    ) as ChatFileLinkEntrySearcher;

    const match = await findChatFileLinkMatch({
      workspaceRelativePath: "old/dir/SpecialHelper.ts",
      cwd: "/repo",
      environmentId: ENV_ID,
      searchProjectEntries,
    });

    expect(match).toBeNull();
    expect(searchProjectEntries).toHaveBeenCalledTimes(1);
  });

  it("strips repeated subfolder project prefixes when matching workspace paths", async () => {
    const searchProjectEntries = vi.fn(async () =>
      successResult([{ path: "src/App.tsx", kind: "file" }]),
    ) as ChatFileLinkEntrySearcher;

    const match = await findChatFileLinkMatch({
      workspaceRelativePath: "web/src/App.tsx",
      cwd: "/repo/apps/web",
      environmentId: ENV_ID,
      searchProjectEntries,
    });

    expect(match).toBe("src/App.tsx");
    expect(searchProjectEntries).toHaveBeenCalledWith({
      environmentId: ENV_ID,
      input: { cwd: "/repo/apps/web", query: "src/App.tsx", limit: 25, kind: "file" },
    });
  });

  it("falls back to hostFiles when searchProjectEntries is omitted, and uses thread project root if cwd is empty", async () => {
    const { client, workspaceSearchEntries } = makeFakeHostClient([
      { path: "src/utils/date.ts", kind: "file" },
    ]);
    setGoat2FilesClient(client);

    const match = await findChatFileLinkMatch({
      workspaceRelativePath: "date.ts",
      cwd: "",
      environmentId: ENV_ID,
      threadProjectId: ProjectId.make("proj-1"),
      projects: [
        {
          id: ProjectId.make("proj-1"),
          environmentId: ENV_ID,
          workspaceRoot: "/repo/from-project",
        },
      ],
    });

    expect(match).toBe("src/utils/date.ts");
    expect(workspaceSearchEntries).toHaveBeenCalledWith({
      cwd: "/repo/from-project",
      query: "date.ts",
      limit: 25,
      kind: "file",
    });
  });

  it("returns null gracefully without double-querying hostFiles when searchProjectEntries fails or throws", async () => {
    const { client, workspaceSearchEntries } = makeFakeHostClient([
      { path: "src/App.tsx", kind: "file" },
    ]);
    setGoat2FilesClient(client);

    const failingRunner: ChatFileLinkEntrySearcher = async () =>
      AsyncResult.failure<ProjectSearchEntriesResult, Error>(
        Cause.fail(new Error("Host refused search.")),
      );
    expect(
      await findChatFileLinkMatch({
        workspaceRelativePath: "src/App.tsx",
        cwd: "/repo",
        environmentId: ENV_ID,
        searchProjectEntries: failingRunner,
      }),
    ).toBeNull();

    const throwingRunner: ChatFileLinkEntrySearcher = async () => {
      throw new Error("Unexpected network crash");
    };
    expect(
      await findChatFileLinkMatch({
        workspaceRelativePath: "src/App.tsx",
        cwd: "/repo",
        environmentId: ENV_ID,
        searchProjectEntries: throwingRunner,
      }),
    ).toBeNull();
    expect(workspaceSearchEntries).not.toHaveBeenCalled();
  });

  it("BD-217: resolveCrossProjectLocalMediaCwd validates containment, rejects traversal, and gates to local-exec same-environment projects", () => {
    const OTHER_ENV = EnvironmentId.make("remote-ssh");
    const projects = [
      { environmentId: ENV_ID, workspaceRoot: "/workspace-a" },
      { environmentId: ENV_ID, workspaceRoot: "/workspace-b" },
      { environmentId: OTHER_ENV, workspaceRoot: "/workspace-remote" },
    ];

    // Valid local cross-project file under local-exec resolves to matching project root.
    expect(
      resolveCrossProjectLocalMediaCwd({
        resolvedFilePath: "/workspace-b/captures/shot.png",
        cwd: "/workspace-a",
        mode: "local-exec",
        environmentId: ENV_ID,
        projects,
      }),
    ).toBe("/workspace-b");

    // Path traversal escaping /workspace-b MUST be rejected (never matches /workspace-b).
    expect(
      resolveCrossProjectLocalMediaCwd({
        resolvedFilePath: "/workspace-b/../../etc/passwd",
        cwd: "/workspace-a",
        mode: "local-exec",
        environmentId: ENV_ID,
        projects,
      }),
    ).toBe("/workspace-a");

    // Non-local-exec (remote) mode MUST NOT scan local registered projects.
    expect(
      resolveCrossProjectLocalMediaCwd({
        resolvedFilePath: "/workspace-b/captures/shot.png",
        cwd: "/workspace-a",
        mode: "remote",
        environmentId: ENV_ID,
        projects,
      }),
    ).toBe("/workspace-a");

    // Projects on another environment MUST NOT match.
    expect(
      resolveCrossProjectLocalMediaCwd({
        resolvedFilePath: "/workspace-remote/captures/shot.png",
        cwd: "/workspace-a",
        mode: "local-exec",
        environmentId: ENV_ID,
        projects,
      }),
    ).toBe("/workspace-a");
  });

  it("F-3: routes remote thread file-link lookups through searchWorkspaceEntries with threadId", async () => {
    const { client, workspaceSearchEntries } = makeFakeHostClient([
      { path: "src/remote.ts", kind: "file" },
    ]);
    setGoat2FilesClient(client);
    const localSearch = vi.fn(async () => successResult([{ path: "src/local.ts", kind: "file" }]));

    const remoteThreadKey = threadKey("thr_remote_1", { nodeId: "node-studio" });
    const match = await findChatFileLinkMatch({
      workspaceRelativePath: "src/remote.ts",
      cwd: "/srv/repo",
      environmentId: ENV_ID,
      threadId: remoteThreadKey,
      searchProjectEntries: localSearch,
    });

    expect(match).toBe("src/remote.ts");
    expect(localSearch).not.toHaveBeenCalled();
    expect(workspaceSearchEntries).toHaveBeenCalledWith(
      { cwd: "/srv/repo", query: "src/remote.ts", limit: 25, kind: "file" },
      { threadId: remoteThreadKey },
    );
  });
});
