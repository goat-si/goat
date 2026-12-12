import { EnvironmentId, type ProjectEntry } from "@goat2/contracts";
import * as Cause from "effect/Cause";
import { AsyncResult } from "effect/reactivity";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

type SheetProps = {
  readonly location: string;
  readonly initialName: string;
  readonly nested: boolean;
  readonly onSubmit: (name: string) => Promise<string | null>;
  readonly onClose: () => void;
};

const mocks = vi.hoisted(() => ({
  scopes: new Set<string>(["filesystem:write"]),
  create: vi.fn(),
  sheet: null as SheetProps | null,
}));

vi.mock("../../state/newFolder", () => ({ createWorkspaceFolderCommand: { label: "create workspace folder" } }));
vi.mock("../../state/use-atom-command", () => ({ useAtomCommand: () => mocks.create }));
vi.mock("../../state/session", () => ({
  useEnvironmentScope: (environmentId: string | null, scope: string) =>
    environmentId !== null && mocks.scopes.has(scope),
}));
vi.mock("../../components/NewFolderSheet", () => ({
  NewFolderSheet: (props: SheetProps) => {
    mocks.sheet = props;
    return <div data-testid="new-folder-sheet" />;
  },
}));

import { useWorkspaceNewFolder } from "./useWorkspaceNewFolder";

const entries: ReadonlyArray<ProjectEntry> = [
  { path: "src", kind: "directory" },
  { path: "src/app.ts", kind: "file" },
];

function makeTree(selectedPath: string | null = "src/app.ts") {
  let expanded: ReadonlySet<string> = new Set(["lib"]);
  const tree = {
    entries,
    selectedPath,
    refresh: vi.fn(async () => {}),
    setExpandedPaths: vi.fn((update: (current: ReadonlySet<string>) => ReadonlySet<string>) => {
      expanded = update(expanded);
    }),
    selectPath: vi.fn(),
  };
  return { tree, expanded: () => expanded };
}

type HookInput = Parameters<typeof useWorkspaceNewFolder>[0];
const roots: Root[] = [];
let latest: ReturnType<typeof useWorkspaceNewFolder> | null = null;

function Harness(props: { readonly input: HookInput }) {
  latest = useWorkspaceNewFolder(props.input);
  return <>{latest.sheet}</>;
}

function mount(input: Partial<HookInput> = {}, selectedPath: string | null = "src/app.ts") {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const { tree, expanded } = makeTree(selectedPath);
  const container = document.createElement("div");
  const root = createRoot(container);
  roots.push(root);
  const full: HookInput = {
    environmentId: EnvironmentId.make("env-1"),
    cwd: "/repo",
    threadId: "thr-1",
    location: "goat2",
    tree,
    ...input,
  };
  act(() => root.render(<Harness input={full} />));
  const rerender = (change: Partial<HookInput>) => act(() => root.render(<Harness input={{ ...full, ...change }} />));
  return { container, tree, expanded, rerender };
}

function openSheet() {
  const open = latest?.open;
  if (!open) throw new Error("New folder is not offered");
  act(() => open());
  if (!mocks.sheet) throw new Error("sheet missing");
  return mocks.sheet;
}

const refused = (reason: string) =>
  AsyncResult.failure(Cause.fail({ _tag: "Goat2CommandError", code: "invalid_argument", reason, message: "raw" }));

beforeEach(() => {
  mocks.scopes = new Set(["filesystem:write"]);
  mocks.create.mockReset();
  mocks.sheet = null;
  latest = null;
});
afterEach(() => {
  for (const root of roots.splice(0)) act(() => root.unmount());
});

describe("Files viewer New folder (#5382)", () => {
  it("makes a nested folder in the thread's workspace, then opens its parents and highlights it", async () => {
    const { container, tree, expanded } = mount();
    const sheet = openSheet();
    expect(sheet).toMatchObject({ location: "goat2", initialName: "src/", nested: true });
    mocks.create.mockResolvedValueOnce(AsyncResult.success({ relativePath: "src/a/b" }));

    let failure: string | null = "not answered";
    await act(async () => {
      failure = await sheet.onSubmit("src/a/b");
    });

    expect(failure).toBeNull();
    expect(mocks.create).toHaveBeenCalledWith({
      environmentId: "env-1",
      input: { cwd: "/repo", threadId: "thr-1", relativePath: "src/a/b" },
    });
    expect(tree.refresh).toHaveBeenCalledTimes(1);
    expect([...expanded()].sort()).toEqual(["lib", "src", "src/a"]);
    expect(tree.selectPath).toHaveBeenCalledWith("src/a/b");
    expect(tree.refresh.mock.invocationCallOrder[0]).toBeLessThan(
      tree.selectPath.mock.invocationCallOrder[0] ?? 0,
    );
    expect(container.querySelector('[data-testid="new-folder-sheet"]')).toBeNull();
  });

  it("follows the path the host reports (./x/ is x)", async () => {
    const { tree } = mount({}, null);
    const sheet = openSheet();
    expect(sheet.initialName).toBe("");
    mocks.create.mockResolvedValueOnce(AsyncResult.success({ relativePath: "x" }));
    await act(async () => {
      await sheet.onSubmit("./x/");
    });
    expect(tree.selectPath).toHaveBeenCalledWith("x");
  });

  it.each([
    ["invalid_name", "Use a plain folder name: no “..”, control characters or reserved names."],
    ["already_exists", "A file or folder with this name already exists."],
    ["workspace_path_outside_root", "The folder has to stay inside this workspace."],
  ])("keeps the sheet open with the %s refusal under the field", async (reason, sentence) => {
    const { container, tree } = mount();
    const sheet = openSheet();
    mocks.create.mockResolvedValueOnce(refused(reason));
    let failure: string | null = null;
    await act(async () => {
      failure = await sheet.onSubmit("src");
    });
    expect(failure).toBe(sentence);
    expect(tree.refresh).not.toHaveBeenCalled();
    expect(tree.selectPath).not.toHaveBeenCalled();
    expect(container.querySelector('[data-testid="new-folder-sheet"]')).not.toBeNull();
  });

  it("closes the sheet when it is dismissed", () => {
    const { container } = mount();
    const sheet = openSheet();
    act(() => sheet.onClose());
    expect(container.querySelector('[data-testid="new-folder-sheet"]')).toBeNull();
  });

  it("keeps an open sheet through a reconnect and makes the folder where it was opened", async () => {
    const { container, rerender } = mount();
    const sheet = openSheet();
    rerender({ cwd: null });
    expect(latest?.open).toBeNull();
    expect(container.querySelector('[data-testid="new-folder-sheet"]')).not.toBeNull();
    mocks.create.mockResolvedValueOnce(AsyncResult.success({ relativePath: "docs" }));
    await act(async () => {
      await (mocks.sheet ?? sheet).onSubmit("docs");
    });
    expect(mocks.create).toHaveBeenCalledWith({
      environmentId: "env-1",
      input: { cwd: "/repo", threadId: "thr-1", relativePath: "docs" },
    });
    rerender({});
    expect(container.querySelector('[data-testid="new-folder-sheet"]')).toBeNull();
  });

  it("leaves a reopened sheet open when the answer for a dismissed one arrives", async () => {
    const { container, tree } = mount();
    const first = openSheet();
    const answer = Promise.withResolvers<unknown>();
    mocks.create.mockReturnValueOnce(answer.promise);
    let pending: Promise<string | null> = Promise.resolve(null);
    act(() => {
      pending = first.onSubmit("docs");
    });
    act(() => first.onClose());
    openSheet();
    await act(async () => {
      answer.resolve(AsyncResult.success({ relativePath: "docs" }));
      await pending;
    });
    expect(container.querySelector('[data-testid="new-folder-sheet"]')).not.toBeNull();
    // The folder exists either way, so the tree still shows it.
    expect(tree.selectPath).toHaveBeenCalledWith("docs");
  });

  it.each([
    ["without filesystem:write", () => (mocks.scopes = new Set(["filesystem:read"])), {}],
    ["without a thread", () => {}, { threadId: null }],
    ["without a workspace", () => {}, { cwd: null }],
    ["without a machine", () => {}, { environmentId: null }],
  ] as const)("is not offered %s", (_label, arrange, input) => {
    arrange();
    mount(input);
    expect(latest?.open).toBeNull();
    expect(latest?.sheet).toBeNull();
  });
});
