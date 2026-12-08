// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

// What a person sees on a pull request served by a GOAT 2 host. Its adapter answers the overview but
// no activity or diff (packages/v1/client-runtime/src/goat2/prMethods.actionMap.test.ts), and its
// detail says capabilities.diff = false; every GOAT 1 provider says true.

type Query = { data: unknown; error: string | null; cause: unknown; isPending: boolean; refresh: () => void };
const mocks = vi.hoisted(() => ({
  queries: {} as Record<string, Query>,
  diff: {} as Record<string, unknown>,
}));
const Box = ({ children }: { children?: ReactNode }) => <div>{children}</div>;
vi.mock("react-native", () => ({ Platform: { OS: "ios" }, View: Box, ScrollView: Box }));
vi.mock("react-native-reanimated", () => ({ default: { View: Box } }));
vi.mock("react-native-keyboard-controller", () => ({
  KeyboardAvoidingView: Box,
  useKeyboardState: (select: (state: { isVisible: boolean }) => boolean) => select({ isVisible: false }),
}));
vi.mock("react-native-safe-area-context", () => ({ useSafeAreaInsets: () => ({ top: 0, bottom: 0 }) }));
vi.mock("@legendapp/list/reanimated", () => ({ AnimatedLegendList: () => null }));
vi.mock("@effect/atom-react", () => ({ useAtomRefresh: () => () => {} }));
vi.mock("@react-navigation/native", () => ({
  StackActions: {},
  useFocusEffect: () => {},
  useNavigation: () => ({ navigate: vi.fn(), goBack: vi.fn(), dispatch: vi.fn() }),
  useRoute: () => ({ key: "route" }),
}));
vi.mock("expo-image", () => ({ Image: () => null }));
vi.mock("uniwind", () => ({ useResolveClassNames: () => ({}) }));
vi.mock("@tabler/icons-react-native/IconAlertTriangle", () => ({ default: () => null }));
vi.mock("../../native/NativeScrollViewMarker", () => ({ NativeScrollView: Box, NativeScrollViewMarker: Box }));
vi.mock("../../native/StackHeader", () => ({ NativeStackScreenOptions: () => null }));
vi.mock("../../components/PierreEntryIcon", () => ({ PierreEntryIcon: () => null }));
vi.mock("../../components/ui/AppActivityIndicator", () => ({ AppActivityIndicator: () => <div>Loading…</div> }));
vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
  AppTextInput: () => null,
}));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../components/ui/AndroidScreenHeader", () => ({ AndroidScreenHeader: () => null }));
vi.mock("../../components/ui/Button", () => ({ Button: (props: { label: string }) => <button>{props.label}</button> }));
vi.mock("../../components/ui/EmptyState", () => ({
  EmptyState: (props: { title: string; detail: string }) => (
    <div>
      {props.title} / {props.detail}
    </div>
  ),
}));
vi.mock("../../components/ui/GlassSurface", () => ({ GlassSurface: Box }));
vi.mock("../../components/ui/IconButton", () => ({ IconButton: () => null }));
vi.mock("../../components/ui/Menu", () => ({ Menu: Box }));
vi.mock("../../components/ui/AndroidAnchoredMenu", () => ({ AndroidAnchoredMenu: () => null }));
vi.mock("../../components/ui/RowPressable", () => ({ RowPressable: Box }));
vi.mock("../../components/ui/ScreenContent", () => ({ ScreenContent: Box }));
vi.mock("../../components/ui/SheetHeader", () => ({ SheetHeader: () => null }));
vi.mock("../../components/ui/Toolbar", () => ({ Toolbar: Object.assign(Box, { Menu: Box, MenuAction: () => null, Button: () => null }) }));
vi.mock("../../state/pull-requests", () => ({
  composerPullRequests: {
    detail: () => "detail",
    activity: () => "activity",
    changeBreakdown: () => "changeBreakdown",
    replyToThread: "replyToThread",
    setThreadResolution: "setThreadResolution",
    threadComments: "threadComments",
  },
}));
vi.mock("../../state/query", () => ({ useEnvironmentQuery: (atom: string) => mocks.queries[atom] }));
vi.mock("../../state/use-atom-command", () => ({ useAtomCommand: () => vi.fn() }));
vi.mock("./pullRequestAnimations", () => ({}));
vi.mock("./PullRequestMarkdown", () => ({ PullRequestMarkdown: () => null, PullRequestMarkdownRepository: Box }));
vi.mock("./PullRequestReactions", () => ({ PullRequestCommentFooter: () => null }));
vi.mock("./PullRequestMentionSuggestions", () => ({ PullRequestCompletionSuggestions: () => null }));
vi.mock("./usePullRequestMentions", () => ({ usePullRequestCompletions: () => ({}) }));
vi.mock("./usePullRequestPermissions", () => ({
  usePullRequestPermissions: () => ({ canReply: false, canResolve: false }),
}));
vi.mock("./PullRequestTimeline", () => ({ pullRequestTimelineRows: () => [] }));
vi.mock("./usePullRequestDiff", () => ({
  pullRequestTarget: (params: { environmentId: string }) => ({ environmentId: params.environmentId, input: params }),
  usePullRequestDiff: () => mocks.diff,
}));
vi.mock("./usePullRequestFileFilter", () => ({
  usePullRequestFileFilter: (parsed: unknown) => ({ parsed, hiddenCount: 0, hideTestFiles: false, showAll() {} }),
}));
vi.mock("./usePullRequestFilesViewed", () => ({
  usePullRequestFilesViewed: () => ({ supported: false, isViewed: () => false, error: null }),
}));

const { usePullRequestFilesSection } = await import("./PullRequestFiles");
const { PullRequestDiscussionScreen } = await import("./PullRequestDiscussionScreen");
const { PullRequestReadStatus } = await import("./PullRequestPresentation");
const { usePullRequestActivityRows } = await import("./usePullRequestActivityRows");
Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const params = { environmentId: "machine", projectId: "proj-1", repository: "acme/app", number: 42 } as never;
const terminology = { singular: "pull request" } as never;
// The error a GOAT 2 session raises for a method its host lacks (goat2/session.ts).
function unsupported(method: string): Error {
  return Object.assign(new Error('SocketReadError: Method "' + method + '" is not supported by this host'), {
    reason: { cause: new Error("Unknown request tag: " + method) },
  });
}
const answered = (data: unknown): Query => ({ data, error: null, cause: null, isPending: false, refresh() {} });
const failed = (cause: Error): Query => ({ data: null, error: cause.message, cause, isPending: false, refresh() {} });
const detail = (diff: boolean) => answered({ provider: "github", url: "https://github.com/acme/app/pull/42", changedFiles: 3, capabilities: { diff } });
function diffState(state: { isPending: boolean; error: string | null }) {
  return { ...state, parsed: { kind: "empty" }, nextCursor: null, refresh() {}, retry() {}, loadMore() {} };
}

let root: ReturnType<typeof createRoot> | null = null;
function render(node: ReactNode): string {
  const host = document.createElement("div");
  root = createRoot(host);
  act(() => root!.render(node));
  return host.textContent ?? "";
}
afterEach(() => {
  act(() => root?.unmount());
  root = null;
});

function FilesSection() {
  const section = usePullRequestFilesSection(params);
  return (
    <>
      {section.header}
      {section.rows.map((row) => (
        <div key={row.key}>{row.content}</div>
      ))}
      {section.footer}
    </>
  );
}

// The Activity tab body as PullRequestRouteScreen renders it.
function ActivityTab() {
  const activity = usePullRequestActivityRows(params, {} as never);
  return (
    <PullRequestReadStatus
      pending={activity.pending}
      error={activity.error}
      unavailable={activity.unavailable}
      terminology={terminology}
    />
  );
}

describe("pull request screens on a GOAT 2 host", () => {
  it("says changed files aren't available instead of loading or failing", () => {
    mocks.queries = { detail: detail(false), changeBreakdown: answered(null) };
    mocks.diff = diffState({ isPending: false, error: "Request failed (404)" });
    expect(render(<FilesSection />)).toBe("Changed files aren't available on this host.");
    act(() => root?.unmount());
    mocks.diff = diffState({ isPending: true, error: null });
    expect(render(<FilesSection />)).toBe("Changed files aren't available on this host.");
  });

  it("still reports a failed diff read on a host that serves diffs", () => {
    mocks.queries = { detail: detail(true), changeBreakdown: answered(null) };
    mocks.diff = diffState({ isPending: false, error: "Network unavailable" });
    expect(render(<FilesSection />)).toContain("Couldn't load this pull request / Network unavailable");
  });

  it("says activity isn't available instead of a load error", () => {
    mocks.queries = { detail: detail(false), activity: failed(unsupported("pullRequests.activity")) };
    expect(render(<ActivityTab />)).toBe("Activity isn't available on this host.");
  });

  it("keeps other activity errors and other hosts' unknown methods visible", () => {
    mocks.queries = { detail: detail(true), activity: failed(new Error("Network unavailable")) };
    expect(render(<ActivityTab />)).toBe("Couldn't load this pull request / Network unavailable");
    act(() => root?.unmount());
    mocks.queries.activity = failed(unsupported("pullRequests.threadComments"));
    expect(render(<ActivityTab />)).toContain("Couldn't load this pull request");
  });

  it("opens a discussion link with an honest line instead of 'no longer available' and the raw error", () => {
    mocks.queries = { detail: detail(false), activity: failed(unsupported("pullRequests.activity")) };
    const route = { key: "d", name: "PullRequestDiscussion", params: { ...(params as object), discussionId: "t1" } };
    const text = render(<PullRequestDiscussionScreen route={route as never} />);
    expect(text).toContain("Activity isn't available on this host.");
    expect(text).not.toContain("no longer available");
    expect(text).not.toContain("SocketReadError");
  });

  it("keeps the discussion's own error on a host that serves activity", () => {
    mocks.queries = { detail: detail(true), activity: failed(new Error("Network unavailable")) };
    const route = { key: "d", name: "PullRequestDiscussion", params: { ...(params as object), discussionId: "t1" } };
    const text = render(<PullRequestDiscussionScreen route={route as never} />);
    expect(text).toContain("This discussion is no longer available.");
    expect(text).toContain("Network unavailable");
  });
});
