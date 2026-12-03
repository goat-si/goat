import { RegistryContext } from "@effect/atom-react";
import { scopedThreadKey } from "@goat/client-runtime/environment";
import {
  DEFAULT_CLIENT_SETTINGS,
  EnvironmentId,
  ProjectId,
  RunId,
  ThreadId,
  type ClientSettings,
  type ReviewDiffPreviewResult,
  type ScopedThreadRef,
  type VcsListRefsResult,
  type VcsStatusResult,
} from "@goat/contracts";
import * as DateTime from "effect/DateTime";
import * as Option from "effect/Option";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";
import { expect, it, vi } from "vite-plus/test";
import { page, userEvent } from "vite-plus/test/browser";

import "~/index.css";
import { render } from "../../test/render";
import { makeThreadFixture } from "~/test-fixtures";

type ResultAtom<A> = Atom.Atom<AsyncResult.AsyncResult<A, Error>>;

const state = vi.hoisted(() => ({
  thread: null as ReturnType<typeof makeThreadFixture> | null,
  threadRef: null as ScopedThreadRef | null,
  previews: new Map<string | null, ResultAtom<ReviewDiffPreviewResult>>(),
  config: null as unknown as Atom.Atom<null>,
  status: null as unknown as ResultAtom<VcsStatusResult>,
  localRefs: null as unknown as ResultAtom<VcsListRefsResult>,
  remoteRefs: null as unknown as ResultAtom<VcsListRefsResult>,
  checkpoints: [] as unknown[],
  checkpointDiff: null as { diff: string } | null,
}));

vi.mock("~/state/server", () => ({
  serverEnvironment: { configValueAtom: () => state.config },
}));
vi.mock("~/state/review", () => ({
  reviewEnvironment: {
    diffPreview: ({ input }: { input: { baseRef?: string } }) =>
      state.previews.get(input.baseRef ?? null)!,
    diffFilePatch: () => Atom.make(AsyncResult.success({ diff: "" })),
    diffFileContents: {},
  },
}));
vi.mock("~/state/vcs", () => ({
  vcsEnvironment: {
    status: () => state.status,
    listRefs: ({ input }: { input: { refKind: "local" | "remote" } }) =>
      input.refKind === "local" ? state.localRefs : state.remoteRefs,
  },
}));
vi.mock("~/state/entities", () => ({
  useQuietThreadShell: () => state.thread,
  readThreadShell: () => state.thread,
  useProject: () => ({ workspaceRoot: "/project", repositoryIdentity: null }),
  useThreadCheckpointSummaries: () => state.checkpoints,
  useQuietThreadVisibleTurnItems: () => [],
}));
vi.mock("~/state/filesystem", () => ({
  useFilesystemReadAccess: () => ({ canReadFiles: true, isPending: false, error: null }),
}));
vi.mock(import("~/hooks/useThreadRouteTarget"), async (original) => ({
  ...(await original()),
  useThreadRouteRef: () => state.threadRef,
}));
vi.mock("~/hooks/useSettings", () => ({
  useClientSettings: (select: (settings: ClientSettings) => unknown) =>
    select(DEFAULT_CLIENT_SETTINGS),
  updateClientSettings: async () => {},
  subscribeClientSettings: () => () => {},
}));
vi.mock(import("~/hooks/useTheme"), async (original) => ({
  ...(await original()),
  useRenderedAppearance: () => "dark",
}));
vi.mock("~/state/queries", () => ({
  useCheckpointDiff: () => ({ data: state.checkpointDiff, error: null, isPending: false }),
  useTurnItemDetail: () => ({ data: null, error: null, isPending: false }),
  useDebouncedValue: <A,>(value: A) => value,
}));
vi.mock("~/state/use-atom-command", () => ({ useAtomCommand: () => async () => {} }));
vi.mock("~/editorPreferences", () => ({ useOpenInPreferredEditor: () => async () => {} }));
vi.mock("~/fileContextMenu", () => ({ useFileContextMenuHandler: () => () => {} }));
vi.mock("~/browser/useOpenLink", () => ({ useOpenLink: () => async () => {} }));
vi.mock("./diffs/DiffFileTree", () => ({ DiffFileTree: () => null }));
vi.mock("./DiffFilePathCopyButton", () => ({ DiffFilePathCopyButton: () => null }));

import DiffPanel from "./DiffPanel";
import { useDiffPanelSessionStore, useDiffPanelStore } from "~/diffPanelStore";

const cwd = "/project-worktree";
const errorMessage = "Could not find a common commit between 'origin/orphan' and HEAD.";

function preview(): ReviewDiffPreviewResult {
  return {
    cwd,
    generatedAt: DateTime.makeUnsafe("2026-10-30T00:00:00Z"),
    sources: [
      {
        id: "branch",
        kind: "branch-range",
        title: "Changes",
        baseRef: "main",
        headRef: "dev",
        diff: "",
        diffHash: "empty",
        truncated: false,
      },
    ],
  };
}

function setup(failedBaseRef: string | null) {
  const reset = () => {
    useDiffPanelStore.setState({
      byThreadKey: {},
      branchBaseRefByThreadKey: {},
    });
    useDiffPanelSessionStore.setState({ collapsedFileKeysByScopeKey: {} });
  };
  reset();
  state.checkpoints = [];
  state.checkpointDiff = null;
  state.threadRef = {
    environmentId: EnvironmentId.make("environment"),
    threadId: ThreadId.make("thread"),
  };
  state.thread = makeThreadFixture({
    ...state.threadRef,
    id: state.threadRef.threadId,
    projectId: ProjectId.make("project"),
    branch: "dev",
    worktreePath: cwd,
  });
  state.previews.clear();
  state.previews.set(null, Atom.make(AsyncResult.success(preview())));
  state.previews.set("main", Atom.make(AsyncResult.success(preview())));
  state.previews.set(failedBaseRef, Atom.make(AsyncResult.fail(new Error(errorMessage))));
  state.config = Atom.make(null);
  state.status = Atom.make(
    AsyncResult.success({
      isRepo: true,
      hasPrimaryRemote: true,
      isDefaultRef: false,
      refName: "dev",
      hasWorkingTreeChanges: false,
      workingTree: { rootPath: cwd, files: [], insertions: 0, deletions: 0 },
      hasUpstream: true,
      aheadCount: 0,
      behindCount: 0,
      pr: null,
    }),
  );
  const refs = (names: string[], isRemote: boolean): VcsListRefsResult => ({
    isRepo: true,
    hasPrimaryRemote: true,
    nextCursor: null,
    totalCount: names.length,
    refs: names.map((name) => ({
      name,
      isRemote,
      ...(isRemote ? { remoteName: "origin" } : {}),
      current: name === "dev",
      isDefault: name === "main",
      worktreePath: null,
    })),
  });
  state.localRefs = Atom.make(AsyncResult.success(refs(["dev", "main"], false)));
  state.remoteRefs = Atom.make(AsyncResult.success(refs(["origin/orphan"], true)));
  useDiffPanelStore.getState().selectBranchBaseRef(state.threadRef, failedBaseRef);
  const registry = AtomRegistry.make();
  return {
    registry,
    threadRef: state.threadRef,
    [Symbol.dispose]() {
      registry.dispose();
      reset();
    },
  };
}

it.each([
  {
    name: "a saved unrelated branch",
    failedBaseRef: "origin/orphan",
    recovery: "Automatic",
    baseRef: null,
  },
  {
    name: "an automatic base with unrelated history",
    failedBaseRef: null,
    recovery: "main",
    baseRef: "main",
  },
])(
  "recovers from $name without leaving the diff panel",
  async ({ failedBaseRef, recovery, baseRef }) => {
    using context = setup(failedBaseRef);
    await using screen = await render(
      <RegistryContext.Provider value={context.registry}>
        <DiffPanel composerDraftTarget={context.threadRef} workspaceMutationId={null} visible />
      </RegistryContext.Provider>,
    );
    await expect.element(screen.getByText(errorMessage, { exact: true })).toBeVisible();
    const selector = screen.getByRole("combobox", { name: /Change comparison target/ });
    await vi.waitFor(() => expect(selector.query()).not.toBeNull());
    await userEvent.click(selector);
    await expect.element(page.getByRole("option", { name: "main", exact: true })).toBeVisible();
    await userEvent.click(page.getByRole("option", { name: recovery, exact: true }));
    await expect.element(screen.getByText("No net changes in this selection.")).toBeVisible();
    await expect.element(screen.getByText(errorMessage, { exact: true })).not.toBeInTheDocument();
    const key = scopedThreadKey(context.threadRef);
    await vi.waitFor(() => {
      expect(useDiffPanelStore.getState().byThreadKey[key]).toEqual({ kind: "branch", baseRef });
      expect(useDiffPanelStore.getState().branchBaseRefByThreadKey[key]).toBe(baseRef);
    });
  },
);

it("does not claim there are no changes when an incomplete preview fails", async () => {
  using context = setup("origin/orphan");
  const incomplete = { ...preview(), incomplete: true };
  state.previews.set(
    "origin/orphan",
    Atom.make(
      AsyncResult.fail(new Error("Untracked discovery failed"), {
        previousSuccess: Option.some(AsyncResult.success(incomplete)),
      }),
    ),
  );
  await using screen = await render(
    <RegistryContext.Provider value={context.registry}>
      <DiffPanel composerDraftTarget={context.threadRef} workspaceMutationId={null} visible />
    </RegistryContext.Provider>,
  );
  await expect.element(screen.getByText("Could not load untracked changes.")).toBeVisible();
  await expect
    .element(screen.getByText("No net changes in this selection."))
    .not.toBeInTheDocument();
});

it("explains a branch diff whose only changes are hidden test files", async () => {
  using context = setup("origin/orphan");
  using _hideTestFiles = {
    [Symbol.dispose]() {
      window.localStorage.removeItem("goat.diffHideTestFiles");
    },
  };
  const path = "math.test.ts";
  const metadata = preview();
  const source = {
    ...metadata.sources[0]!,
    patchesDeferred: true,
    files: [{ path, previousPath: null, additions: 1, deletions: 0 }],
  };
  state.previews.set("main", Atom.make(AsyncResult.success({ ...metadata, sources: [source] })));
  useDiffPanelStore.getState().selectBranchBaseRef(context.threadRef, "main");
  await using screen = await render(
    <RegistryContext.Provider value={context.registry}>
      <div style={{ height: 600, display: "flex", flexDirection: "column" }}>
        <DiffPanel composerDraftTarget={context.threadRef} workspaceMutationId={null} visible />
      </div>
    </RegistryContext.Provider>,
  );
  await expect.element(screen.getByText(path, { exact: true })).toBeVisible();
  await userEvent.click(screen.getByRole("button", { name: "Hide test files", exact: true }));
  await expect.element(screen.getByText(path, { exact: true })).not.toBeInTheDocument();
  await expect.element(screen.getByText("1 test file hidden", { exact: true })).toBeVisible();
  await userEvent.click(screen.getByRole("button", { name: "Show test files", exact: true }));
  await expect.element(screen.getByText(path, { exact: true })).toBeVisible();
});

const TURN_PATCH =
  "diff --git a/first.txt b/first.txt\n--- a/first.txt\n+++ b/first.txt\n@@ -0,0 +1 @@\n+visible\n";
const SIZE_LIMIT_NOTICE = "This preview exceeds the size limit. Changes shown are incomplete.";

function selectTurnDiff(context: { threadRef: ScopedThreadRef }, diff: string) {
  state.checkpoints = [
    {
      runId: "run",
      checkpointTurnCount: 1,
      checkpointRef: "ref",
      status: "ready",
      files: [],
      assistantMessageId: null,
      completedAt: "2026-01-01T00:00:00Z",
    },
  ];
  state.checkpointDiff = { diff };
  useDiffPanelStore.getState().selectTurn(context.threadRef, RunId.make("run"));
}

// Servers of every release end a cut-off turn diff with this same marker.
it("says a turn diff cut off at the server's size limit is incomplete", async () => {
  using context = setup("origin/orphan");
  selectTurnDiff(context, `${TURN_PATCH}\n\n[truncated]`);
  await using screen = await render(
    <RegistryContext.Provider value={context.registry}>
      <DiffPanel composerDraftTarget={context.threadRef} workspaceMutationId={null} visible />
    </RegistryContext.Provider>,
  );
  await expect
    .element(screen.getByRole("group", { name: "1 additions, 0 deletions" }))
    .toBeVisible();
  await expect.element(screen.getByText(SIZE_LIMIT_NOTICE)).toBeVisible();
});

it("does not call a complete turn diff incomplete", async () => {
  using context = setup("origin/orphan");
  selectTurnDiff(context, TURN_PATCH);
  await using screen = await render(
    <RegistryContext.Provider value={context.registry}>
      <DiffPanel composerDraftTarget={context.threadRef} workspaceMutationId={null} visible />
    </RegistryContext.Provider>,
  );
  await expect
    .element(screen.getByRole("group", { name: "1 additions, 0 deletions" }))
    .toBeVisible();
  await expect.element(screen.getByText(SIZE_LIMIT_NOTICE)).not.toBeInTheDocument();
});

it("keeps an open diff search while expanding and collapsing files", async () => {
  using context = setup("origin/orphan");
  selectTurnDiff(context, TURN_PATCH);
  const container = document.createElement("div");
  container.style.cssText = "width: 800px; height: 600px; display: flex";
  await using screen = await render(
    <RegistryContext.Provider value={context.registry}>
      <DiffPanel composerDraftTarget={context.threadRef} workspaceMutationId={null} visible />
    </RegistryContext.Provider>,
    { container },
  );
  await expect.element(screen.getByRole("button", { name: "Expand all files" })).toBeVisible();
  await expect.element(screen.getByRole("button", { name: "Expand first.txt" })).toBeVisible();
  const viewer = container.querySelector<HTMLElement>(".diff-render-surface");
  viewer!.focus();
  viewer!.dispatchEvent(
    new KeyboardEvent("keydown", {
      key: "f",
      metaKey: /mac/i.test(navigator.platform),
      ctrlKey: !/mac/i.test(navigator.platform),
      bubbles: true,
      cancelable: true,
    }),
  );
  const search = () =>
    viewer!.querySelector("[data-search-panel]")?.shadowRoot?.querySelector("input");
  await vi.waitFor(() => expect(search()).not.toBeNull());
  await userEvent.type(page.elementLocator(search()!), "visible");
  await userEvent.click(screen.getByRole("button", { name: "Collapse all files" }));
  await userEvent.click(screen.getByRole("button", { name: "Expand all files" }));
  await vi.waitFor(() => expect(search()?.value).toBe("visible"));
});

it("filters base-ref dropdown rows against the search query", async () => {
  using context = setup("origin/orphan");
  useDiffPanelStore.getState().selectBranchBaseRef(context.threadRef, "main");
  await using screen = await render(
    <RegistryContext.Provider value={context.registry}>
      <DiffPanel composerDraftTarget={context.threadRef} workspaceMutationId={null} visible />
    </RegistryContext.Provider>,
  );
  await userEvent.click(screen.getByRole("combobox", { name: /Change comparison target/ }));
  const searchInput = page.getByPlaceholder("Search refs...");
  const automaticOption = page.getByRole("option", { name: "Automatic", exact: true });
  const mainOption = page.getByRole("option", { name: "main", exact: true });
  const remoteOption = page.getByRole("option", { name: /origin\/orphan/ });

  await expect.element(automaticOption).toBeVisible();
  await expect.element(mainOption).toBeVisible();
  await expect.element(remoteOption).toBeVisible();

  await userEvent.fill(searchInput, "zzz-no-match");
  await expect.element(page.getByText("No matching refs.", { exact: true })).toBeVisible();
  await expect.element(automaticOption).not.toBeInTheDocument();
  await expect.element(mainOption).not.toBeInTheDocument();
  await expect.element(remoteOption).not.toBeInTheDocument();

  await userEvent.fill(searchInput, "main");
  await expect.element(mainOption).toBeVisible();
  await expect.element(automaticOption).not.toBeInTheDocument();
  await expect.element(remoteOption).not.toBeInTheDocument();

  await userEvent.clear(searchInput);
  await expect.element(automaticOption).toBeVisible();
  await expect.element(mainOption).toBeVisible();
  await expect.element(remoteOption).toBeVisible();
});

it("selects the first matching base ref on Enter after searching", async () => {
  using context = setup("origin/orphan");
  useDiffPanelStore.getState().selectBranchBaseRef(context.threadRef, "main");
  await using screen = await render(
    <RegistryContext.Provider value={context.registry}>
      <DiffPanel composerDraftTarget={context.threadRef} workspaceMutationId={null} visible />
    </RegistryContext.Provider>,
  );
  await userEvent.click(screen.getByRole("combobox", { name: /Change comparison target/ }));
  const searchInput = page.getByPlaceholder("Search refs...");
  await userEvent.type(searchInput, "orphan");
  await expect.element(page.getByRole("option", { name: /origin\/orphan/ })).toBeVisible();
  await userEvent.keyboard("{Enter}");
  await expect.element(searchInput).not.toBeInTheDocument();
  const key = scopedThreadKey(context.threadRef);
  await vi.waitFor(() => {
    expect(useDiffPanelStore.getState().byThreadKey[key]).toEqual({
      kind: "branch",
      baseRef: "origin/orphan",
    });
    expect(useDiffPanelStore.getState().branchBaseRefByThreadKey[key]).toBe("origin/orphan");
  });
});
