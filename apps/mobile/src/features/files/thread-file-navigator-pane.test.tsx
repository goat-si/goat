import { EnvironmentId } from "@goat2/contracts";
import { act, type ReactNode, type Ref } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

const queries = vi.hoisted(() => [] as { cwd: string | null; searchQuery: string }[]);
const newFolder = vi.hoisted(() => ({
  open: null as null | (() => void),
  inputs: [] as Array<Record<string, unknown>>,
}));
const header = vi.hoisted(() => ({ items: [] as Array<Record<string, unknown>> }));
const tree = vi.hoisted(() => ({
  selectedPath: null as string | null,
  entries: [] as Array<{ path: string; kind: "file" | "directory" }>,
  browserSelection: undefined as string | null | undefined,
}));

// Babel inlines Platform.OS for iOS here, so the pane renders its native search bar.
vi.mock("react-native", () => ({
  Platform: { OS: "ios", Version: "26.0" },
  Pressable: ({ children }: { children?: ReactNode }) => children,
  View: ({ children }: { children?: ReactNode }) => children,
}));
vi.mock("react-native-screens", async () => {
  const { useImperativeHandle, useRef } = await import("react");
  const Children = ({ children }: { children?: ReactNode }) => children;
  return {
    Screen: Children,
    ScreenStack: Children,
    ScreenStackHeaderConfig: (props: {
      children?: ReactNode;
      headerRightBarButtonItems?: Array<Record<string, unknown>>;
    }) => {
      header.items = props.headerRightBarButtonItems ?? [];
      return props.children;
    },
    ScreenStackHeaderSearchBarView: Children,
    // Uncontrolled like the native bar: only setText changes what it shows.
    SearchBar: (props: {
      ref?: Ref<{ setText: (text: string) => void }>;
      onChangeText: (event: { nativeEvent: { text: string } }) => void;
    }) => {
      const input = useRef<HTMLInputElement>(null);
      useImperativeHandle(props.ref, () => ({
        setText: (text: string) => {
          if (input.current) input.current.value = text;
        },
      }));
      return (
        <input
          ref={input}
          onChange={(event) => props.onChangeText({ nativeEvent: { text: event.target.value } })}
        />
      );
    },
  };
});
vi.mock("@goat2/client-runtime/state/filesystem", () => ({
  resolveFilesystemReadAccess: () => ({ canReadFiles: true, isPending: false }),
}));
vi.mock("../../state/session", () => ({ environmentSession: { sessionStateAtom: () => null } }));
vi.mock("../../state/query", () => ({ useEnvironmentQuery: () => ({ data: null, error: null }) }));
vi.mock("../../state/presentation", () => ({
  useEnvironmentPresentation: () => ({ isReady: true, presentation: null }),
}));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({ themeAppearance: "dark" }),
}));
vi.mock("../../lib/useUniwindTheme", () => ({ useUniwindTheme: () => ({}) }));
vi.mock("../../native/StackHeader", () => ({ nativeHeaderScrollEdgeEffects: () => undefined }));
vi.mock("../../native/NativeInspectorContent", () => ({
  NativeInspectorContent: ({ children }: { children?: ReactNode }) => children,
}));
vi.mock("../layout/AdaptiveWorkspaceLayout", () => ({
  useAdaptiveWorkspaceLayout: () => ({ toggleAuxiliaryPane: () => {} }),
}));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../components/ui/AppText", () => ({ AppText: () => null, AppTextInput: () => null }));
vi.mock("../../components/ui/ScreenContent", () => ({
  ScreenContent: ({ children }: { children?: ReactNode }) => children,
}));
vi.mock("./FilesHeader", () => ({ FilesHeader: () => null }));
vi.mock("./preload-workspace-file", () => ({ preloadWorkspaceFileContents: () => {} }));
vi.mock("./FileTreeBrowser", () => ({
  FileTreeBrowser: (props: { selectedPath: string | null }) => {
    tree.browserSelection = props.selectedPath;
    return null;
  },
}));
vi.mock("./useFileTreeEntries", () => ({
  useFileTreeEntries: (input: { cwd: string | null; searchQuery: string }) => {
    queries.push({ cwd: input.cwd, searchQuery: input.searchQuery });
    return { refresh: () => {}, selectPath: () => {}, selectedPath: tree.selectedPath, entries: tree.entries };
  },
}));
vi.mock("./useWorkspaceNewFolder", () => ({
  useWorkspaceNewFolder: (input: Record<string, unknown>) => {
    newFolder.inputs.push(input);
    return { open: newFolder.open, sheet: newFolder.open ? <div data-testid="new-folder-sheet" /> : null };
  },
}));

import { ThreadFileNavigatorPane } from "./thread-file-navigator-pane";

it("starts unfiltered when the mounted pane switches to another workspace", () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const container = document.body.appendChild(document.createElement("div"));
  const root = createRoot(container);
  const render = (cwd: string) =>
    act(() =>
      root.render(
        <ThreadFileNavigatorPane
          cwd={cwd}
          environmentId={EnvironmentId.make("env")}
          headerInset={0}
          projectName="Files"
          selectedPath={null}
          onSelectFile={() => {}}
        />,
      ),
    );
  try {
    render("/first");
    const input = container.querySelector("input")!;
    act(() => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(
        input,
        "alpha",
      );
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(queries.at(-1)).toEqual({ cwd: "/first", searchQuery: "alpha" });

    render("/second");
    expect(queries.at(-1)).toEqual({ cwd: "/second", searchQuery: "" });
    expect(container.querySelector("input")!.value).toBe("");
  } finally {
    act(() => root.unmount());
    container.remove();
  }
});

it("puts New folder in the native header when the thread's connection can make one (#5382)", () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const container = document.body.appendChild(document.createElement("div"));
  const root = createRoot(container);
  const render = (rootDirectoryPath?: string) =>
    act(() =>
      root.render(
        <ThreadFileNavigatorPane
          cwd="/repo"
          {...(rootDirectoryPath ? { rootDirectoryPath } : {})}
          threadId="thr-1"
          environmentId={EnvironmentId.make("env")}
          headerInset={0}
          projectName="goat2"
          selectedPath={null}
          onSelectFile={() => {}}
        />,
      ),
    );
  const newFolderItem = () =>
    header.items.find((item) => item.identifier === "thread-file-navigator-new-folder");
  try {
    newFolder.open = vi.fn();
    render();
    expect(newFolder.inputs.at(-1)).toMatchObject({ cwd: "/repo", threadId: "thr-1", location: "goat2" });
    expect(newFolderItem()).toMatchObject({ accessibilityLabel: "New folder", onPress: newFolder.open });
    expect(header.items.at(-1)).toMatchObject({ identifier: "thread-file-navigator-close" });
    expect(container.querySelector('[data-testid="new-folder-sheet"]')).not.toBeNull();

    // A folder opened on its own is not the thread's workspace tree.
    render("src");
    expect(newFolder.inputs.at(-1)).toMatchObject({ cwd: null });

    newFolder.open = null;
    render();
    expect(newFolderItem()).toBeUndefined();
  } finally {
    newFolder.open = null;
    act(() => root.unmount());
    container.remove();
  }
});

it("marks the folder New folder made instead of the open file, and starts the next one there", () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const container = document.body.appendChild(document.createElement("div"));
  const root = createRoot(container);
  const render = () =>
    act(() =>
      root.render(
        <ThreadFileNavigatorPane
          cwd="/repo"
          threadId="thr-1"
          environmentId={EnvironmentId.make("env")}
          headerInset={0}
          projectName="goat2"
          selectedPath="README.md"
          onSelectFile={() => {}}
        />,
      ),
    );
  try {
    tree.entries = [
      { path: "src", kind: "directory" },
      { path: "src/new", kind: "directory" },
      { path: "src/app.ts", kind: "file" },
    ];
    tree.selectedPath = "src/new";
    render();
    expect(tree.browserSelection).toBe("src/new");
    expect(newFolder.inputs.at(-1)).toMatchObject({ tree: { selectedPath: "src/new" } });

    // A file picked in the tree opens; the open file marks the tree again.
    tree.selectedPath = "src/app.ts";
    render();
    expect(tree.browserSelection).toBe("README.md");
    expect(newFolder.inputs.at(-1)).toMatchObject({ tree: { selectedPath: "README.md" } });
  } finally {
    tree.selectedPath = null;
    tree.entries = [];
    act(() => root.unmount());
    container.remove();
  }
});
