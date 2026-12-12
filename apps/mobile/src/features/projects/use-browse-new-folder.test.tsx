import { getFilesystemBrowsePath } from "@goat2/client-runtime/state/filesystem";
import { EnvironmentId } from "@goat2/contracts";
import * as Cause from "effect/Cause";
import { AsyncResult } from "effect/reactivity";
import { act, type ReactElement } from "react";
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
  scopes: new Set<string>(["filesystem:read", "filesystem:write"]),
  create: vi.fn(),
  sheet: null as SheetProps | null,
}));

vi.mock("../../state/newFolder", () => ({ createBrowsedFolderCommand: { label: "create folder" } }));
vi.mock("../../state/use-atom-command", () => ({ useAtomCommand: () => mocks.create }));
vi.mock("../../state/session", () => ({
  useEnvironmentScope: (_environmentId: string | null, scope: string) => mocks.scopes.has(scope),
  readEnvironmentScope: (_environmentId: string, scope: string) => mocks.scopes.has(scope),
}));
vi.mock("../../state/filesystem", () => ({
  filesystemEnvironment: { browse: (arg: unknown) => ({ kind: "browse", arg }) },
}));
vi.mock("../../state/use-atom-query-runner", () => ({
  useAtomQueryRunner: () => async () => AsyncResult.success({ parentPath: "/home/me", entries: [] }),
}));
vi.mock("../../state/use-remote-environment-registry", () => ({
  useRemoteEnvironmentRuntime: () => ({ connectionState: "connected" }),
}));
vi.mock("../../components/NewFolderSheet", () => ({
  NewFolderSheet: (props: SheetProps) => {
    mocks.sheet = props;
    return <div data-testid="new-folder-sheet" />;
  },
}));

import { useBrowseNewFolder } from "./use-browse-new-folder";
import { useBrowsePathInput } from "./use-browse-path-input";

const environmentId = EnvironmentId.make("env-1");
type HookInput = Parameters<typeof useBrowseNewFolder>[0];

const roots: Root[] = [];
let latest: ReturnType<typeof useBrowseNewFolder> | null = null;
let latestBrowse: ReturnType<typeof useBrowsePathInput> | null = null;

function render(element: ReactElement) {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const container = document.createElement("div");
  const root = createRoot(container);
  roots.push(root);
  act(() => root.render(element));
  return container;
}

function HookHarness(props: { readonly input: HookInput }) {
  latest = useBrowseNewFolder(props.input);
  return <>{latest.sheet}</>;
}

function mountHook(input: Partial<HookInput> = {}) {
  const navigateToBrowsePath = vi.fn(async () => true);
  const full: HookInput = {
    environmentId,
    browseDirectoryPath: "~/Developer/",
    typedName: "new-app",
    existingNames: ["src", "Docs"],
    caseInsensitive: false,
    enabled: true,
    navigateToBrowsePath,
    ...input,
  };
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const container = document.createElement("div");
  const root = createRoot(container);
  roots.push(root);
  act(() => root.render(<HookHarness input={full} />));
  const rerender = (change: Partial<HookInput>) =>
    act(() => root.render(<HookHarness input={{ ...full, ...change }} />));
  return { container, navigateToBrowsePath, rerender };
}

function openSheet() {
  const open = latest?.open;
  if (!open) throw new Error("New folder is not offered");
  act(() => open());
  if (!mocks.sheet) throw new Error("sheet missing");
  return mocks.sheet;
}

async function submit(sheet: SheetProps, name: string) {
  let failure: string | null = "not answered";
  await act(async () => {
    failure = await sheet.onSubmit(name);
  });
  return failure;
}

beforeEach(() => {
  mocks.scopes = new Set(["filesystem:read", "filesystem:write"]);
  mocks.create.mockReset();
  mocks.sheet = null;
  latest = null;
  latestBrowse = null;
});
afterEach(() => {
  for (const root of roots.splice(0)) act(() => root.unmount());
});

describe("Add project browser New folder (#5382)", () => {
  it("makes the folder in the browsed folder and moves into it", async () => {
    const { container, navigateToBrowsePath } = mountHook();
    const sheet = openSheet();
    expect(sheet).toMatchObject({ location: "~/Developer/", initialName: "new-app", nested: false });
    mocks.create.mockResolvedValueOnce(
      AsyncResult.success({ name: "new-app", fullPath: "/home/me/Developer/new-app" }),
    );

    expect(await submit(sheet, "new-app")).toBeNull();
    expect(mocks.create).toHaveBeenCalledWith({
      environmentId: "env-1",
      input: { parentPath: "~/Developer/", name: "new-app" },
    });
    expect(navigateToBrowsePath).toHaveBeenCalledWith({
      browseDirectoryPath: "~/Developer/",
      selectedDirectoryName: "new-app",
    });
    expect(container.querySelector('[data-testid="new-folder-sheet"]')).toBeNull();
  });

  it("starts empty when the typed name is already a folder there", () => {
    mountHook({ typedName: "src" });
    expect(openSheet().initialName).toBe("");
    mocks.sheet = null;
    mountHook({ typedName: "docs", caseInsensitive: true });
    expect(openSheet().initialName).toBe("");
    mocks.sheet = null;
    mountHook({ typedName: "docs" });
    expect(openSheet().initialName).toBe("docs");
  });

  it("keeps an open sheet while the listing reloads and makes the folder where it was opened", async () => {
    const { container, navigateToBrowsePath, rerender } = mountHook();
    openSheet();
    rerender({ enabled: false, browseDirectoryPath: "~/Other/" });
    expect(latest?.open).toBeNull();
    expect(container.querySelector('[data-testid="new-folder-sheet"]')).not.toBeNull();
    mocks.create.mockResolvedValueOnce(
      AsyncResult.success({ name: "new-app", fullPath: "/home/me/Developer/new-app" }),
    );
    expect(await submit(mocks.sheet as SheetProps, "new-app")).toBeNull();
    expect(mocks.create).toHaveBeenCalledWith({
      environmentId: "env-1",
      input: { parentPath: "~/Developer/", name: "new-app" },
    });
    expect(navigateToBrowsePath).toHaveBeenCalledWith({
      browseDirectoryPath: "~/Developer/",
      selectedDirectoryName: "new-app",
    });
    expect(container.querySelector('[data-testid="new-folder-sheet"]')).toBeNull();
  });

  it("leaves a reopened sheet open when the answer for a dismissed one arrives", async () => {
    const { container, navigateToBrowsePath } = mountHook();
    const first = openSheet();
    const answer = Promise.withResolvers<unknown>();
    mocks.create.mockReturnValueOnce(answer.promise);
    let pending: Promise<string | null> = Promise.resolve(null);
    act(() => {
      pending = first.onSubmit("new-app");
    });
    act(() => first.onClose());
    openSheet();
    await act(async () => {
      answer.resolve(AsyncResult.success({ name: "new-app", fullPath: "/home/me/Developer/new-app" }));
      await pending;
    });
    expect(container.querySelector('[data-testid="new-folder-sheet"]')).not.toBeNull();
    expect(navigateToBrowsePath).toHaveBeenCalledWith({
      browseDirectoryPath: "~/Developer/",
      selectedDirectoryName: "new-app",
    });
  });

  it.each([
    ["already_exists", "A file or folder with this name already exists."],
    ["invalid_name", "Use a plain folder name: no “..”, control characters or reserved names."],
    ["protected_location", "Folders cannot be created in this location."],
  ])("stays in the browsed folder on a %s refusal", async (reason, sentence) => {
    const { container, navigateToBrowsePath } = mountHook();
    const sheet = openSheet();
    mocks.create.mockResolvedValueOnce(
      AsyncResult.failure(Cause.fail({ _tag: "Goat2CommandError", code: "invalid_argument", reason, message: "raw" })),
    );
    expect(await submit(sheet, "new-app")).toBe(sentence);
    expect(navigateToBrowsePath).not.toHaveBeenCalled();
    expect(container.querySelector('[data-testid="new-folder-sheet"]')).not.toBeNull();
  });

  it.each([
    ["without filesystem:write", () => (mocks.scopes = new Set(["filesystem:read"])), {}],
    ["before the folder is listed", () => {}, { enabled: false }],
    ["without a browsed folder", () => {}, { browseDirectoryPath: "" }],
  ] as const)("is not offered %s", (_label, arrange, input) => {
    arrange();
    mountHook(input);
    expect(latest?.open).toBeNull();
    expect(latest?.sheet).toBeNull();
  });

  function BrowseHarness(props: { readonly pinned?: string }) {
    const browse = useBrowsePathInput(
      { environmentId, baseDirectory: "~/Developer", platform: "MacIntel" },
      props.pinned ?? "",
    );
    const path = getFilesystemBrowsePath(browse.pathInput, "MacIntel");
    latestBrowse = browse;
    latest = useBrowseNewFolder({
      environmentId,
      browseDirectoryPath: path.directoryPath,
      typedName: props.pinned ? "" : path.filterQuery,
      existingNames: [],
      caseInsensitive: false,
      enabled: path.isBrowsing,
      navigateToBrowsePath: browse.navigateToBrowsePath,
    });
    return <>{latest.sheet}</>;
  }

  it("leaves the Add project path in the new folder", async () => {
    render(<BrowseHarness />);
    act(() => latestBrowse?.setPathInput("~/Developer/new-app"));
    const sheet = openSheet();
    expect(sheet.initialName).toBe("new-app");
    mocks.create.mockResolvedValueOnce(
      AsyncResult.success({ name: "new-app", fullPath: "/home/me/Developer/new-app" }),
    );
    expect(await submit(sheet, "new-app")).toBeNull();
    expect(latestBrowse?.pathInput).toBe("~/Developer/new-app/");
  });

  it("keeps a clone's repository name under the new folder", async () => {
    render(<BrowseHarness pinned="repo" />);
    act(() => latestBrowse?.setPathInput("~/Developer/repo"));
    const sheet = openSheet();
    expect(sheet).toMatchObject({ location: "~/Developer/", initialName: "" });
    mocks.create.mockResolvedValueOnce(AsyncResult.success({ name: "work", fullPath: "/home/me/Developer/work" }));
    expect(await submit(sheet, "work")).toBeNull();
    expect(mocks.create).toHaveBeenCalledWith({
      environmentId: "env-1",
      input: { parentPath: "~/Developer/", name: "work" },
    });
    expect(latestBrowse?.pathInput).toBe("~/Developer/work/repo");
  });
});
