import {
  EnvironmentId,
  ProjectReadFileError,
  type ProjectEntry,
  type ProjectReadFileResult,
  ThreadId,
} from "@goat2/contracts";
import { HeaderHeightContext } from "@react-navigation/elements";
import { act, type ReactNode } from "react";
import { IOS_NAV_BAR_HEIGHT } from "../../lib/layoutMetrics";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

const navMocks = vi.hoisted(() => ({
  dispatch: vi.fn(),
  navigate: vi.fn(),
  goBack: vi.fn(),
  canGoBack: vi.fn(() => true),
}));

const stateMocks = vi.hoisted(() => ({
  cwd: "/Users/jun/Developer/goat2",
  canReadFiles: true,
  os: "ios",
  safeTop: 0,
  metadataResult: {
    data: null as { kind: "file" | "directory" } | null,
    error: "Method projects.fileMetadata is not available.",
    cause: new Error("Method projects.fileMetadata is not available."),
    isPending: false,
    isSuccess: false,
    refresh: vi.fn(),
  },
  readFileResult: {
    data: null as ProjectReadFileResult | null,
    error: null as string | null,
    cause: null as unknown,
    isPending: false,
    isSuccess: false,
    refresh: vi.fn(),
  },
  treeCalls: [] as Array<Record<string, unknown>>,
  treeEntries: [] as ReadonlyArray<ProjectEntry>,
}));

vi.mock("@react-navigation/native", () => ({
  StackActions: {
    push: (name: string, params: unknown) => ({ type: "PUSH", name, params }),
    replace: (name: string, params?: unknown) => ({ type: "REPLACE", name, params }),
  },
  useNavigation: () => navMocks,
}));
vi.mock("@react-navigation/elements", async () => ({
  HeaderHeightContext: (await import("react")).createContext<number | undefined>(undefined),
}));
vi.mock("react-native", () => ({
  Platform: { get OS() { return stateMocks.os; }, Version: "18.0" },
  View: (props: { children?: ReactNode; style?: { paddingTop?: number } }) => (
    <div style={{ paddingTop: props.style?.paddingTop }}>{props.children}</div>
  ),
  Text: (props: { children?: ReactNode }) => <span>{props.children}</span>,
}));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: stateMocks.safeTop, bottom: 0, left: 0, right: 0 }),
}));
vi.mock("react-native-svg", () => ({
  default: () => null,
  Defs: () => null,
  LinearGradient: () => null,
  Rect: () => null,
  Stop: () => null,
}));
vi.mock("../../components/ui/ScreenContent", () => ({
  ScreenContent: (props: { children?: ReactNode }) => <div>{props.children}</div>,
}));
vi.mock("../../components/ui/EmptyState", () => ({
  EmptyState: (props: { title: string; detail?: string }) => (
    <div data-testid="empty-state">
      <h1>{props.title}</h1>
      <p>{props.detail}</p>
    </div>
  ),
}));
vi.mock("../../components/LoadingScreen", () => ({
  LoadingScreen: (props: { message?: string }) => <div data-testid="loading">{props.message}</div>,
}));
vi.mock("../../components/FilePreviewModal", () => ({
  FilePreviewModal: () => null,
}));
vi.mock("../../lib/copyTextWithHaptic", () => ({ copyTextWithHaptic: vi.fn() }));
vi.mock("../../lib/openExternalUrl", () => ({ tryOpenExternalUrl: vi.fn() }));
vi.mock("../../lib/useUniwindTheme", () => ({ useUniwindTheme: () => ({ "--color-icon": "#000", "--color-sheet": "#fff" }) }));
vi.mock("../../state/mediaActions", () => ({
  useMediaActions: () => ({ actions: [], sharing: false, share: vi.fn() }),
}));
vi.mock("../../state/use-thread-selection", () => ({
  useThreadSelection: () => ({
    selectedThread: { environmentId: EnvironmentId.make("env-1") },
    selectedThreadProject: { title: "goat2", workspaceRoot: stateMocks.cwd },
  }),
}));
vi.mock("../../state/use-selected-thread-worktree", () => ({
  useSelectedThreadWorktree: () => ({ selectedThreadCwd: stateMocks.cwd }),
}));
vi.mock("../../state/entities", () => ({ useProjects: () => [] }));
vi.mock("../../state/session", () => ({
  environmentSession: {
    sessionStateAtom: () => ({ _tag: "session" }),
  },
}));
vi.mock("../../state/presentation", () => ({
  useEnvironmentPresentation: () => ({ isReady: true, presentation: { connection: { phase: "connected", error: null } } }),
}));
vi.mock("@goat2/client-runtime/state/filesystem", () => ({
  resolveFilesystemReadAccess: () => ({
    canReadFiles: stateMocks.canReadFiles,
    isPending: false,
    error: stateMocks.canReadFiles ? null : "Missing filesystem:read permission.",
  }),
}));
vi.mock("../../state/projects", () => ({
  projectEnvironment: {
    fileMetadata: (arg: unknown) => ({ kind: "fileMetadata", arg }),
    readFile: (arg: unknown) => ({ kind: "readFile", arg }),
  },
}));
vi.mock("../../state/query", () => ({
  useEnvironmentQuery: (atom: { kind?: string; _tag?: string } | null) => {
    if (atom === null) {
      return { data: null, error: null, cause: null, isPending: false, isSuccess: false, refresh: vi.fn() };
    }
    if (atom._tag === "session") {
      return { data: {}, error: null, cause: null, isPending: false, isSuccess: true, refresh: vi.fn() };
    }
    if (atom.kind === "fileMetadata") return stateMocks.metadataResult;
    if (atom.kind === "readFile") return stateMocks.readFileResult;
    return { data: null, error: null, cause: null, isPending: false, isSuccess: false, refresh: vi.fn() };
  },
}));
vi.mock("../layout/AdaptiveWorkspaceLayout", () => ({
  useAdaptiveWorkspaceLayout: () => ({ fileInspector: { supported: false }, layout: { usesSplitView: false }, showAuxiliaryPane: false }),
  useAdaptiveWorkspacePaneRole: () => {},
  useRegisterWorkspaceInspector: () => {},
}));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({ appearance: { codeWordBreak: false }, setCodeWordBreak: vi.fn(), themeAppearance: "light" }),
}));
vi.mock("../threads/ThreadRouteScreen", () => ({ ThreadRouteScreen: () => null }));
vi.mock("./useWorkspaceNewFolder", () => ({ useWorkspaceNewFolder: () => ({ open: null, sheet: null }) }));
vi.mock("../threads/thread-inspector-content-stack", () => ({ ThreadInspectorContentStack: () => null }));
vi.mock("./FilePreviewFeedback", () => ({
  FilePreviewLoading: (props: { message: string }) => <div>{props.message}</div>,
  FilePreviewNotice: (props: { title: string; children?: ReactNode }) => <div>{props.title}{props.children}</div>,
}));
vi.mock("./FileMarkdownPreview", () => ({
  FileMarkdownPreview: (props: { markdown: string }) => <article data-testid="md-preview">{props.markdown}</article>,
}));
vi.mock("./FileSourceSurface", () => ({
  FileSourceSurface: (props: { contents: string; headerInsetTop?: number }) => (
    <pre data-testid="source-preview" data-header-inset={props.headerInsetTop}>{props.contents}</pre>
  ),
}));
vi.mock("./DelimitedFilePreview", () => ({ DelimitedFilePreview: () => null }));
vi.mock("./AudioFilePreview", () => ({ AudioFilePreview: () => null }));
vi.mock("./WorkspaceFileImagePreview", () => ({ WorkspaceFileImagePreview: () => null }));
vi.mock("./WorkspaceFilePreviewError", () => ({ WorkspaceFilePreviewError: () => null }));
vi.mock("./WorkspaceFileVideoPreview", () => ({ WorkspaceFileVideoPreview: () => null }));
vi.mock("./WorkspaceFileWebPreview", () => ({ WorkspaceFileWebPreview: () => null }));
vi.mock("./workspaceFileAssetUrl", () => ({
  useWorkspaceFileAssetUrlState: () => ({ _tag: "Idle", resource: null, refresh: vi.fn() }),
}));
vi.mock("./preload-workspace-file", () => ({ preloadWorkspaceFileContents: vi.fn() }));
vi.mock("./thread-file-navigator-pane", () => ({ ThreadFileNavigatorPane: () => null }));
vi.mock("../../native/native-layout-metrics", () => ({ useNativeColumnLayoutMetrics: () => null }));
vi.mock("../../components/ui/AppBar", () => ({
  AppBar: (props: { title: string; subtitle: string }) => props.title === "Files"
    ? <header data-testid="folder-header">{props.subtitle}</header>
    : <header data-testid="file-header">{props.title}</header>,
}));
vi.mock("../../components/ui/SegmentedControl", () => ({
  SegmentedControl: (props: import("../../components/ui/SegmentedControl.types").SegmentedControlProps<string>) => (
    <div role="tablist">
      {props.options.map(({ value, label }) => (
        <button key={value} role="tab" aria-selected={props.selected === value} onClick={() => props.onSelect(value)}>
          {label}
        </button>
      ))}
    </div>
  ),
}));
vi.mock("./FilesUnavailable", () => ({
  FilesUnavailable: (props: { title?: string; detail?: string }) => (
    <div data-testid="files-unavailable">{props.title}:{props.detail}</div>
  ),
}));
vi.mock("./useFileTreeEntries", () => ({
  useFileTreeEntries: (input: Record<string, unknown>) => {
    stateMocks.treeCalls.push(input);
    return {
      entries: stateMocks.treeEntries,
      expandedPaths: new Set<string>(),
      setExpandedPaths: vi.fn(),
      selectedPath: null,
      selectPath: vi.fn(),
      revealSelection: vi.fn(),
      searchResultPaths: null,
      isRefreshing: false,
      error: null,
      isPending: false,
      searchTruncated: false,
      loadedDirectories: new Set<string>(),
      loadingDirectories: new Set<string>(),
      loadDirectory: vi.fn(),
      refresh: vi.fn(),
    };
  },
}));
vi.mock("./FileTreeBrowser", () => ({
  FileTreeBrowser: (props: {
    entries: ReadonlyArray<ProjectEntry>;
    onSelectFile: (path: string) => void;
  }) => (
    <ul data-testid="folder-browser">
      {props.entries.map((entry) => (
        <li key={entry.path}>
          <button type="button" onClick={() => props.onSelectFile(entry.path)}>
            {entry.path}
          </button>
        </li>
      ))}
    </ul>
  ),
}));

import { ThreadFileScreen } from "./ThreadFilesRouteScreen";
import { fileRoutePathSegments } from "./filePath";

describe("ThreadFileScreen outside-repo files, folders, and clear error mapping (IMG_3236)", () => {
  let container: HTMLDivElement;
  let root: ReturnType<typeof createRoot>;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    navMocks.dispatch.mockReset();
    navMocks.navigate.mockReset();
    stateMocks.cwd = "/Users/jun/Developer/goat2";
    stateMocks.canReadFiles = true;
    stateMocks.os = "ios";
    stateMocks.safeTop = 0;
    stateMocks.treeCalls = [];
    stateMocks.treeEntries = [];
    stateMocks.metadataResult = {
      data: null,
      error: "Method projects.fileMetadata is not available.",
      cause: new Error("Method projects.fileMetadata is not available."),
      isPending: false,
      isSuccess: false,
      refresh: vi.fn(),
    };
    stateMocks.readFileResult = {
      data: null,
      error: null,
      cause: null,
      isPending: false,
      isSuccess: false,
      refresh: vi.fn(),
    };
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
  });

  it("opens an outside-repo file directly in the viewer", () => {
    stateMocks.readFileResult = {
      data: {
        relativePath: "/Users/jun/.codex/skills/aside-jun/SKILL.md",
        contents: "# Aside Skill",
        byteLength: 13,
        truncated: false,
      },
      error: null,
      cause: null,
      isPending: false,
      isSuccess: true,
      refresh: vi.fn(),
    };
    act(() => {
      root.render(
        <ThreadFileScreen
          route={{
            params: {
              environmentId: "env-1",
              threadId: "t-local",
              path: fileRoutePathSegments("/Users/jun/.codex/skills/aside-jun/SKILL.md"),
            },
          }}
        />,
      );
    });
    expect(container.querySelector('[data-testid="md-preview"]')?.textContent).toBe("# Aside Skill");
    const [preview, source] = container.querySelectorAll<HTMLButtonElement>('[role="tab"]');
    expect([preview?.textContent, source?.textContent]).toEqual(["Preview", "Source"]);
    expect(preview?.getAttribute("aria-selected")).toBe("true");
    act(() => source!.click());
    expect(source?.getAttribute("aria-selected")).toBe("true");
    expect(container.querySelector('[data-testid="md-preview"]')).toBeNull();
    expect(container.querySelector('[data-testid="source-preview"]')?.textContent).toBe("# Aside Skill");
    act(() => preview!.click());
    expect(container.querySelector('[data-testid="md-preview"]')?.textContent).toBe("# Aside Skill");
    expect(container.querySelector('[data-testid="source-preview"]')).toBeNull();
  });

  it("previews MDX, honors line links and leaves ordinary code in source", () => {
    const open = (name: string, line?: string) => {
      stateMocks.readFileResult.data = { relativePath: name, contents: "# Heading\nBody", byteLength: 14, truncated: false };
      act(() => root.render(
        <ThreadFileScreen route={{ params: { environmentId: "env-1", threadId: "t-local", path: [name], ...(line ? { line } : {}) } }} />,
      ));
    };
    open("README.MDX");
    expect(container.querySelector("article")?.textContent).toBe("# Heading\nBody");
    open("README.MDX", "2");
    expect(container.querySelector("pre")?.textContent).toBe("# Heading\nBody");
    const preview = container.querySelector<HTMLButtonElement>('[role="tab"]');
    expect(preview?.textContent).toBe("Preview");
    act(() => preview!.click());
    expect(container.querySelector("article")).not.toBeNull();
    open("app.ts");
    expect(container.querySelector("pre")).not.toBeNull();
    expect(container.querySelector('[role="tablist"]')).toBeNull();
  });

  it("offers both modes for a partial Markdown file and keeps the warning", () => {
    stateMocks.readFileResult.data = { relativePath: "notes.md", contents: "partial", byteLength: 7, truncated: true };
    act(() => root.render(
      <ThreadFileScreen route={{ params: { environmentId: "env-1", threadId: "t-local", path: ["notes.md"] } }} />,
    ));
    const tabs = container.querySelectorAll<HTMLButtonElement>('[role="tab"]');
    expect(Array.from(tabs, (tab) => tab.textContent)).toEqual(["Preview", "Source"]);
    expect(container.textContent).toContain("Partial file");
    act(() => tabs[1]!.click());
    expect(container.querySelector("pre")?.textContent).toBe("partial");
    expect(container.textContent).toContain("Partial file");
  });

  it.each([false, true])("clears the iOS file header once in Preview and Source (partial=%s)", (truncated) => {
    stateMocks.safeTop = 59;
    stateMocks.readFileResult.data = { relativePath: "README.md", contents: "# Notes", byteLength: 7, truncated };
    const show = (height: number | undefined) => act(() => root.render(
      <HeaderHeightContext value={height}>
        <ThreadFileScreen route={{ params: { environmentId: "env-1", threadId: "t-local", path: ["README.md"] } }} />
      </HeaderHeightContext>,
    ));
    // The iOS AppBar contributes no in-flow height. Count the actual layout
    // reservation above the segmented control, not its decorative margins.
    const switchTop = () => container.querySelector('[role="tablist"]')?.parentElement?.style.paddingTop || "0px";
    show(118);
    expect(switchTop()).toBe("118px");
    expect(container.querySelector("article")?.parentElement?.style.paddingTop).toBe("0px");
    act(() => container.querySelectorAll<HTMLButtonElement>('[role="tab"]')[1]!.click());
    expect(switchTop()).toBe("118px");
    expect(container.querySelector("pre")?.parentElement?.style.paddingTop).toBe("0px");
    expect(container.querySelector("pre")?.dataset.headerInset).toBe("0");
    show(82);
    expect(switchTop()).toBe("82px");
    show(0);
    expect(switchTop()).toBe("0px");
    show(undefined);
    expect(switchTop()).toBe(`${stateMocks.safeTop + IOS_NAV_BAR_HEIGHT}px`);
    stateMocks.os = "android";
    show(118);
    expect(switchTop()).toBe("0px");
  });

  it("opens a folder browser when an outside-repo folder returns path_not_file and opens child files in the viewer", () => {
    const folder = "/Users/jun/.codex/skills/aside-jun";
    const err = new ProjectReadFileError({
      cwd: stateMocks.cwd,
      relativePath: folder,
      failure: "path_not_file",
    });
    stateMocks.readFileResult = {
      data: null,
      error: err.message,
      cause: err,
      isPending: false,
      isSuccess: false,
      refresh: vi.fn(),
    };
    stateMocks.treeEntries = [{ path: "SKILL.md", kind: "file" }];

    act(() => {
      root.render(
        <ThreadFileScreen
          route={{
            params: {
              environmentId: "env-1",
              threadId: "t-local",
              path: fileRoutePathSegments(folder),
            },
          }}
        />,
      );
    });

    expect(container.querySelector('[data-testid="folder-header"]')?.textContent).toBe(folder);
    expect(container.querySelector('[data-testid="folder-browser"]')).not.toBeNull();
    // Local outside-repo folder omits threadId so local worktree threads are not rejected by check_thread_read_cwd.
    expect(stateMocks.treeCalls.at(-1)).toMatchObject({
      cwd: folder,
      rootDirectoryPath: "",
      threadId: null,
    });

    const button = container.querySelector("button");
    expect(button?.textContent).toBe("SKILL.md");
    act(() => {
      button?.click();
    });
    expect(navMocks.dispatch).toHaveBeenCalledWith(
      expect.objectContaining({
        type: "PUSH",
        name: "ThreadFile",
        params: expect.objectContaining({
          environmentId: "env-1",
          threadId: "t-local",
          path: fileRoutePathSegments(`${folder}/SKILL.md`),
        }),
      }),
    );
  });

  it("routes a remote thread's outside-repo folder listing to the owning machine with workspace cwd + rootDirectoryPath", () => {
    const remoteThread = ThreadId.make("goat2-remote:studio:t-9");
    const folder = "/Users/studio/.codex/skills/aside-jun";
    const err = new ProjectReadFileError({
      cwd: "/Users/studio/repo",
      relativePath: folder,
      failure: "path_not_file",
    });
    stateMocks.cwd = "/Users/studio/repo";
    stateMocks.readFileResult = {
      data: null,
      error: err.message,
      cause: err,
      isPending: false,
      isSuccess: false,
      refresh: vi.fn(),
    };
    stateMocks.treeEntries = [{ path: "SKILL.md", kind: "file" }];

    act(() => {
      root.render(
        <ThreadFileScreen
          route={{
            params: {
              environmentId: "env-1",
              threadId: String(remoteThread),
              path: fileRoutePathSegments(folder),
            },
          }}
        />,
      );
    });

    expect(container.querySelector('[data-testid="folder-browser"]')).not.toBeNull();
    expect(stateMocks.treeCalls.at(-1)).toMatchObject({
      cwd: "/Users/studio/repo",
      rootDirectoryPath: folder,
      threadId: remoteThread,
    });
  });

  it("maps failure tags to clear messages (never raw tags or generic Failed to read workspace file) and keeps filesystem:read guard", () => {
    const missing = new ProjectReadFileError({
      cwd: stateMocks.cwd,
      relativePath: "/Users/jun/nope.txt",
      failure: "deleted_on_disk",
    });
    stateMocks.readFileResult = {
      data: null,
      error: missing.message,
      cause: missing,
      isPending: false,
      isSuccess: false,
      refresh: vi.fn(),
    };
    act(() => {
      root.render(
        <ThreadFileScreen
          route={{
            params: {
              environmentId: "env-1",
              threadId: "t-local",
              path: fileRoutePathSegments("/Users/jun/nope.txt"),
            },
          }}
        />,
      );
    });
    const detail = container.querySelector('[data-testid="empty-state"] p')?.textContent ?? "";
    expect(detail).toBe("This file does not exist on this computer.");
    expect(detail).not.toContain("Failed to read workspace file");
    expect(detail).not.toContain("deleted_on_disk");

    // filesystem:read scope guard stays enforced.
    stateMocks.canReadFiles = false;
    act(() => {
      root.render(
        <ThreadFileScreen
          route={{
            params: {
              environmentId: "env-1",
              threadId: "t-local",
              path: fileRoutePathSegments("/Users/jun/.codex/skills/aside-jun/SKILL.md"),
            },
          }}
        />,
      );
    });
    expect(container.querySelector('[data-testid="files-unavailable"]')?.textContent).toContain(
      "Missing filesystem:read permission.",
    );
  });
});
