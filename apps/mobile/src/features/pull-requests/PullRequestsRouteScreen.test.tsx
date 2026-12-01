import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";
import type { EnvironmentId, ProjectId } from "@goat/contracts";
import { initialWorkspaceTabsState } from "../workspace/workspace-tabs-state";
import type { EnvironmentPullRequestListEntry } from "./pullRequestList";

const mocks = vi.hoisted(() => ({
  dispatch: vi.fn(),
  navigate: vi.fn(),
  selectDetail: vi.fn(),
  pushAction: vi.fn((name: string, params?: object) => ({
    type: "PUSH",
    payload: { name, params },
  })),
  entry: {
    environmentId: "env-1" as EnvironmentId,
    environmentLabel: "mac-studio",
    projectId: "proj-1" as ProjectId,
    provider: "github",
    host: "github.com",
    repository: "lidgeai/goat2",
    number: 42,
    title: "Mobile companion shell",
    state: "open",
    isDraft: false,
    url: "https://github.com/lidgeai/goat2/pull/42",
    updatedAt: "2026-12-01T12:00:00.000Z",
    createdAt: "2026-12-01T10:00:00.000Z",
    author: { login: "jun", name: "Jun", avatarUrl: null },
    headBranch: "goat2_neon_mobile",
    baseBranch: "goat2",
    reviewDecision: null,
    commentCount: 0,
    changedFiles: 4,
    additions: 120,
    deletions: 12,
    labels: [],
    requestedReviewers: [],
    ciStatus: null,
    mergeable: null,
    viewerIsAuthor: true,
    viewerIsRequestedReviewer: false,
    viewerHasReviewed: false,
  } as unknown as EnvironmentPullRequestListEntry,
}));

vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  Keyboard: { dismiss: vi.fn() },
  RefreshControl: () => null,
  ScrollView: (props: { children?: ReactNode }) => <div>{props.children}</div>,
  View: (props: { children?: ReactNode }) => <div>{props.children}</div>,
}));
vi.mock("@react-navigation/native", () => ({
  StackActions: { push: mocks.pushAction },
  useNavigation: () => ({
    dispatch: mocks.dispatch,
    navigate: mocks.navigate,
  }),
}));
vi.mock("@effect/atom-react", () => ({
  RegistryContext: {
    Provider: (props: { children?: ReactNode }) => props.children,
  },
  useAtomValue: () => new Map(),
}));
vi.mock("@legendapp/list/react-native", () => ({
  LegendList: (props: {
    data: readonly EnvironmentPullRequestListEntry[];
    renderItem: (info: { item: EnvironmentPullRequestListEntry }) => ReactNode;
  }) => (
    <div>
      {props.data.map((item) => (
        <div key={`${item.repository}#${item.number}`}>{props.renderItem({ item })}</div>
      ))}
    </div>
  ),
}));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 0, left: 0 }),
}));
vi.mock("../../components/ui/AppActivityIndicator", () => ({ AppActivityIndicator: () => null }));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode }) => <span>{props.children}</span>,
}));
vi.mock("../../components/ui/Button", () => ({ Button: () => null }));
vi.mock("../../components/ui/EmptyState", () => ({ EmptyState: () => null }));
vi.mock("../../native/NativeScrollViewMarker", () => ({
  NativeScrollViewMarker: (props: { children?: ReactNode }) => <div>{props.children}</div>,
}));
vi.mock("../../native/v5-workspace-context", async () => {
  const { createContext } = await import("react");
  return { NativePrimaryColumnContext: createContext(null) };
});
vi.mock("../../state/workspace", () => ({
  useWorkspaceState: () => ({ environments: [] }),
}));
vi.mock("../../state/entities", () => ({ useProjects: () => [] }));
vi.mock("../../state/server", () => ({ environmentServerConfigsAtom: Symbol("configs") }));
vi.mock("../../state/queries", () => ({ useDebouncedValue: <T,>(value: T) => value }));
vi.mock("../workspace/WorkspaceTabsContext", () => {
  const value = {
    settingsOpen: false,
    state: initialWorkspaceTabsState("bots"),
    dispatch: vi.fn(),
    bottomClearance: 0,
    bottomSafeArea: 0,
    getScrollOffset: () => 0,
    recordScrollOffset: vi.fn(),
    isTabActive: () => true,
  };
  return {
    useWorkspaceTabs: () => value,
    WorkspaceTabsProvider: (props: { children?: ReactNode }) => <>{props.children}</>,
  };
});
vi.mock("../workspace/useSearchScrollRestoration", () => ({
  useSearchScrollRestoration: () => {},
}));
vi.mock("../workspace/useSelectWorkspaceDetail", () => ({
  useSelectWorkspaceDetail: () => mocks.selectDetail,
}));
vi.mock("./PullRequestControls", () => ({ PullRequestCardRow: () => null }));
vi.mock("./PullRequestListFilters", () => ({ PullRequestListFilters: () => null }));
vi.mock("./PullRequestSavedViewsMenu", () => ({ PullRequestSavedViewsMenu: () => null }));
vi.mock("./usePullRequestListControls", () => ({
  usePullRequestListControls: () => ({
    environmentId: null,
    setEnvironmentId: vi.fn(),
    controlsFor: () => ({
      state: "open",
      involvement: "all",
      sort: "updated",
      filters: {},
      projectId: null,
      projectEnvironmentId: null,
    }),
    setControls: vi.fn(),
    applyView: vi.fn(),
  }),
}));
vi.mock("./usePullRequestList", () => ({
  usePullRequestList: () => ({
    entries: [mocks.entry],
    data: { viewers: {}, localSearchHosts: new Set(), errors: [] },
    isPending: false,
    error: null,
    refreshing: false,
    continued: false,
    hasMore: false,
    loadingMore: false,
    loadMoreError: null,
    loadMore: vi.fn(),
    onRefresh: vi.fn(),
    onViewableItemsChanged: vi.fn(),
    updateEntry: vi.fn(),
  }),
}));
vi.mock("./usePullRequestListActions", () => ({
  usePullRequestListActions: (
    _environmentIds: readonly EnvironmentId[],
    _onChanged: unknown,
    options?: { readonly pushed?: boolean },
  ) => ({
    actions: () => [],
    select: (entry: EnvironmentPullRequestListEntry, action: string) => {
      if (action === "open" && options?.pushed) {
        mocks.dispatch(mocks.pushAction("PullRequest", { number: entry.number }));
      }
    },
    busyKey: null,
  }),
}));
vi.mock("./PullRequestListRow", () => ({
  PullRequestListRow: (props: {
    item: EnvironmentPullRequestListEntry;
    onSelect: (item: EnvironmentPullRequestListEntry) => void;
    onAction: (item: EnvironmentPullRequestListEntry, action: string) => void;
  }) => (
    <div>
      <button
        type="button"
        data-testid="pr-row"
        onClick={() => props.onSelect(props.item)}
      >
        {props.item.title}
      </button>
      <button
        type="button"
        data-testid="pr-open-action"
        onClick={() => props.onAction(props.item, "open")}
      >
        Open
      </button>
    </div>
  ),
}));

const { PullRequestsRouteScreen } = await import("./PullRequestsRouteScreen");
Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

describe("PullRequestsRouteScreen", () => {
  beforeEach(() => {
    mocks.dispatch.mockReset();
    mocks.navigate.mockReset();
    mocks.selectDetail.mockReset();
    mocks.pushAction.mockClear();
  });

  it("pushes PullRequest on top of the pushed PullRequests list instead of resetting via selectDetail", () => {
    const host = document.createElement("div");
    const root = createRoot(host);
    act(() => {
      root.render(<PullRequestsRouteScreen />);
    });

    const row = host.querySelector('[data-testid="pr-row"]') as HTMLButtonElement | null;
    expect(row).not.toBeNull();
    act(() => {
      row?.click();
    });

    expect(mocks.selectDetail).not.toHaveBeenCalled();
    expect(mocks.pushAction).toHaveBeenCalledWith(
      "PullRequest",
      expect.objectContaining({
        environmentId: "env-1",
        projectId: "proj-1",
        repository: "lidgeai/goat2",
        number: 42,
        host: "github.com",
      }),
    );
    expect(mocks.dispatch).toHaveBeenCalledTimes(1);

    const openAction = host.querySelector(
      '[data-testid="pr-open-action"]',
    ) as HTMLButtonElement | null;
    act(() => {
      openAction?.click();
    });
    expect(mocks.dispatch).toHaveBeenCalledTimes(2);
    expect(mocks.selectDetail).not.toHaveBeenCalled();

    act(() => {
      root.unmount();
    });
  });
});
