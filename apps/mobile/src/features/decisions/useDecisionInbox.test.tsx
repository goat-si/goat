import "../../testing/decisionNativeHarness";
import { Box, InputHost, PressHost, TextHost } from "../../testing/decisionInboxHosts";
import type { HostProps } from "../../testing/decisionInboxHosts";
import { RegistryContext } from "@effect/atom-react";
import type { DecisionItem } from "@goat2/client-runtime/state/decision-inbox";
import type { AtomCommandResult } from "@goat2/client-runtime/state/runtime";
import type { ThreadUserInputQuestion } from "@goat2/client-runtime/state/thread-requests";
import type { EnvironmentProject, EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import {
  EnvironmentId,
  ProjectId,
  ProviderInstanceId,
  ThreadId,
  TurnItemId,
  RuntimeRequestId,
  type Handoff,
  type ScopedThreadRef,
} from "@goat2/contracts";
import * as Cause from "effect/Cause";
import * as DateTime from "effect/DateTime";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";
import { act, useLayoutEffect, useState, type ReactNode, type ComponentProps } from "react";
import { createRoot, type Root } from "react-dom/client";
import { useDerivedValue } from "react-native-reanimated";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
// Keep the inbox's bot roster out of the native connection runtime in the row harness.
vi.mock("../goat-bot", () => ({
  useMobileBotRoster: () => ({ listedBots: [] }),
  MobileBotProfileAvatar: () => null,
}));
vi.mock("react-native-svg", () => ({ default: () => null, Path: () => null }));
vi.mock("uniwind", () => ({ withUniwind: <T,>(component: T) => component }));

type Snapshot = {
  items: readonly DecisionItem[];
  authoritativeRefs: readonly ScopedThreadRef[];
  loadingRefs: readonly ScopedThreadRef[];
  errors: readonly { ref: ScopedThreadRef; message: string }[];
  isLoading: boolean;
  feedEnvironments?: readonly EnvironmentId[];
  catalogEnvironments?: readonly EnvironmentId[];
  unlistedApprovals?: number;
};
type Run = (...args: unknown[]) => Promise<AtomCommandResult<void, Error>>;
const fixture = vi.hoisted<{
  raw: Atom.Writable<Snapshot> | null;
  summary: Atom.Writable<{ count: number; refs: readonly ScopedThreadRef[] }> | null;
  items: Atom.Atom<Snapshot> | null;
  registry: AtomRegistry.AtomRegistry | null;
  evaluations: number;
  detailEvaluations: number;
  activeItems: number;
  activeDetails: number;
  focused: boolean;
  allowed: Set<EnvironmentId>;
  approval: ReturnType<typeof vi.fn<Run>>;
  userInput: ReturnType<typeof vi.fn<Run>>;
  producers: Map<string, Atom.Atom<number>>;
  producerEvaluations: Map<string, number>;
  os: string;
  threads: EnvironmentThreadShell[];
  projects: EnvironmentProject[];
  threadShell: Partial<EnvironmentThreadShell>;
  selectedEnvironmentId: EnvironmentId | null;
  selectedProjectKey: string | null;
  searchQuery: string;
  navigate: (name: string, ref?: ScopedThreadRef) => void;
  back: () => void;
  canGoBack: boolean;
}>(() => ({
  raw: null,
  summary: null,
  items: null,
  registry: null,
  evaluations: 0,
  detailEvaluations: 0,
  activeItems: 0,
  activeDetails: 0,
  focused: true,
  allowed: new Set(),
  approval: vi.fn(),
  userInput: vi.fn(),
  producers: new Map(),
  producerEvaluations: new Map(),
  os: "ios",
  threads: [],
  projects: [],
  threadShell: {},
  selectedEnvironmentId: null,
  selectedProjectKey: null,
  searchQuery: "",
  navigate: () => {},
  back: () => {},
  canGoBack: true,
}));
vi.mock("../../state/threads", async () => {
  const { Atom } = await import("effect/reactivity");
  fixture.raw = Atom.make<Snapshot>({
    items: [],
    authoritativeRefs: [],
    loadingRefs: [],
    errors: [],
    isLoading: false,
  }).pipe(Atom.keepAlive);
  fixture.summary = Atom.make<{ count: number; refs: readonly ScopedThreadRef[] }>({
    count: 0,
    refs: [],
  }).pipe(Atom.keepAlive);
  function stateAtom(environmentId: EnvironmentId, threadId: ThreadId) {
    const key = JSON.stringify([environmentId, threadId]);
    let atom = fixture.producers.get(key);
    if (!atom) {
      atom = Atom.make(() => {
        fixture.producerEvaluations.set(key, (fixture.producerEvaluations.get(key) ?? 0) + 1);
        return 0;
      }).pipe(Atom.setIdleTTL(0));
      fixture.producers.set(key, atom);
    }
    return atom;
  }
  const detail = Atom.make((get) => {
    fixture.detailEvaluations++;
    fixture.activeDetails++;
    get.addFinalizer(() => fixture.activeDetails--);
    const state = get(fixture.raw!);
    const refs = [
      ...state.items.map((item) => item.ref),
      ...state.loadingRefs,
      ...state.errors.map((entry) => entry.ref),
    ];
    for (const ref of refs) get(stateAtom(ref.environmentId, ref.threadId));
    return state;
  }).pipe(Atom.setIdleTTL(0));
  fixture.items = Atom.make((get) => {
    fixture.evaluations++;
    fixture.activeItems++;
    get.addFinalizer(() => fixture.activeItems--);
    return get(detail);
  }).pipe(Atom.setIdleTTL(0));
  const settledShelf = Atom.make(new Map());
  const emptyChildApprovals = Atom.make([]);
  return {
    olderSettledThreads: { shelfAtom: () => settledShelf },
    pendingDecisionFeedAtom: Atom.make(false),
    decisionInbox: { botQuestionsAtom: () => fixture.items, itemsAtom: fixture.items, summaryAtom: fixture.summary },
    threadEnvironment: { respondToApproval: "approval", respondToUserInput: "userInput" },
    environmentThreads: { stateAtom },
    childThreadApprovalsAtom: () => emptyChildApprovals,
    launchSubagentRowsAtom: Atom.make([]),
    environmentThreadShells: { quietThreadShellsAtom: Atom.make([]) },
    // The sidebar reads its roster through this atom; each test sets fixture.threads before rendering.
    steadyNavigationThreadShellsAtom: Atom.make(() => fixture.threads).pipe(Atom.setIdleTTL(0)),
  };
});
vi.mock("../../state/session", () => ({
  useEnvironmentScope: (id: EnvironmentId | null) => id !== null && fixture.allowed.has(id),
  readEnvironmentScope: (id: EnvironmentId) => fixture.allowed.has(id),
}));
vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: (command: string) =>
    command === "approval" ? fixture.approval : fixture.userInput,
}));
vi.mock("../../state/use-thread-selection", () => ({
  useThreadSelection: () => {
    throw new Error("Inbox must not read selection");
  },
}));
vi.mock("react-native", () => ({
  useWindowDimensions: () => ({ width: 390, height: 844, scale: 1, fontScale: 1 }),
  View: Box,
  Text: TextHost,
  Pressable: PressHost,
  ScrollView: Box,
  TextInput: InputHost,
  ActivityIndicator: () => null,
  Platform: {
    get OS() {
      return fixture.os;
    },
    isPad: true,
    select: (values: Record<string, unknown>) => values[fixture.os] ?? values.default,
  },
  StyleSheet: { create: <A,>(value: A) => value, hairlineWidth: 1, absoluteFillObject: {} },
}));
vi.mock("../../components/ProjectFavicon", () => ({
  ProjectFavicon: (props: { workspaceRoot: string }) => <span data-project={props.workspaceRoot} />,
}));
vi.mock("../../components/ui/AppText", () => ({ AppText: TextHost, AppTextInput: InputHost }));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../threads/HumanHandoffCard", () => ({
  HumanHandoffCard: (props: {
    readonly environmentId: EnvironmentId;
    readonly handoff: Handoff;
    readonly inherited: boolean;
    readonly offline?: boolean;
  }) => (
    <div
      data-testid="human-handoff-card"
      data-environment-id={String(props.environmentId)}
      data-handoff-id={props.handoff.handoffId}
      data-inherited={String(props.inherited)}
      data-offline={String(Boolean(props.offline))}
    >
      {props.handoff.title}
    </div>
  ),
}));
vi.mock("expo-haptics", () => ({
  notificationAsync: async () => {},
  NotificationFeedbackType: { Success: "success" },
}));
vi.mock("../showcase/mobilePreviewDemo", () => ({
  dismissMobileDemoInboxItem: vi.fn(),
  useMobilePreviewDemoState: () => ({
    enabled: false,
    empty: false,
    inbox: [],
    accountName: "G",
  }),
}));
vi.mock("../workspace/AccountMenuPopover", () => ({
  AccountAvatarButton: (props: { readonly label: string; readonly onPress: () => void }) => (
    <button type="button" aria-label="Account menu" onClick={props.onPress}>
      {props.label}
    </button>
  ),
}));
vi.mock("../workspace/WorkspaceBotGlyph", () => ({ WorkspaceBotGlyph: () => null }));
// This Inbox fixture has no paired Bot directory. Keep native profile reads out of the DOM.
vi.mock("../goat-bot/useMobileBotRoster", () => ({ useMobileBotRoster: () => ({ listedBots: [] }) }));
vi.mock("../goat-bot/GoatBotFace", () => ({ GoatBotFaceAvatar: () => null }));
// InboxTabScreen's machine filter renders the glass Chip (expo-glass-effect is native-only)
vi.mock("../../components/ui/Chip", () => ({ Chip: () => null }));
vi.mock("../workspace/WorkspaceMuseDock", () => ({ museDockBottomClearance: () => 88 }));
vi.mock("../../components/ui/AppBar", () => ({
  AppBar: (props: { title: string; onBack: () => void }) => (
    <header>
      <button onClick={props.onBack}>Back</button>
      {props.title}
    </header>
  ),
}));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, bottom: 0, left: 0, right: 0 }),
}));
vi.mock("react-native-keyboard-controller", () => ({ KeyboardAvoidingView: Box }));
vi.mock("@react-navigation/native", () => ({
  useIsFocused: () => fixture.focused,
  useNavigation: () => ({
    isFocused: () => fixture.focused,
    canGoBack: () => fixture.canGoBack,
    goBack: () => fixture.back(),
    navigate: (name: string, ref?: ScopedThreadRef) => fixture.navigate(name, ref),
  }),
  useFocusEffect: () => {},
}));
vi.mock("../workspace/useSelectWorkspaceDetail", () => ({
  useSelectWorkspaceDetail: () => (detail: { name: string; params?: ScopedThreadRef }) =>
    fixture.navigate(detail.name, detail.params),
}));
vi.mock("../../state/entities", () => ({
  useThreadShell: (ref: ScopedThreadRef | null) =>
    ref ? { title: `Thread ${ref.threadId}`, ...fixture.threadShell } : null,
  useNavigationThreadShells: () => fixture.threads,
  useProjects: () => fixture.projects,
  useProject: (ref: { projectId: ProjectId } | null) =>
    fixture.projects.find((project) => project.id === ref?.projectId) ?? null,
}));
vi.mock("../../state/use-remote-environment-registry", () => ({
  useSavedRemoteConnection: (id: EnvironmentId | null) =>
    id ? { environmentLabel: `Environment ${id}` } : null,
  useSavedRemoteConnections: () => ({ savedConnectionsById: {} }),
}));
vi.mock("../../components/ui/ControlPill", () => ({
  ControlPill: PressHost,
}));
vi.mock("../../components/ui/Menu", () => ({ Menu: Box }));
vi.mock("../../components/ui/GlassSurface", () => ({ GlassSurface: Box }));
vi.mock("../../native/SelectableMarkdownText", () => ({
  SelectableMarkdownText: (props: {
    readonly markdown: string;
    readonly onLinkPress?: (href: string) => void;
  }) => (
    <>
      <TextHost>{props.markdown}</TextHost>
      {[...props.markdown.matchAll(/\[([^\]]+)\]\(([^)]+)\)/g)].map(([, label, href]) => (
        <button key={href} type="button" onClick={() => props.onLinkPress?.(href!)}>
          {label}
        </button>
      ))}
    </>
  ),
}));
vi.mock("../../native/useOpenPullRequest", () => ({
  useOpenPullRequest: () => () => {},
  useNavigateToPullRequest: () => () => {},
}));
vi.mock("../files/FileMarkdownPreview", () => ({
  useMarkdownPreviewStyles: () => ({ nativeTextStyle: {} }),
}));
vi.mock("../threads/QuestionAttachments", () => ({
  QuestionAttachments: (props: HostProps & { question: ThreadUserInputQuestion }) => (
    <InputHost {...props} accessibilityLabel={props.question.question} />
  ),
}));
import { useDecisionInbox, useDecisionInboxSessionState } from "./useDecisionInbox";
import { RemoteInboxThreadRow } from "./RemoteInboxThreadRow";
import { DecisionsRouteScreen, MobileBotQuestions } from "./DecisionsRouteScreen";
import { InboxTabScreen } from "../workspace/InboxTabScreen";
import { ChildThreadApprovals } from "../threads/ChildThreadApprovals";
import { PendingUserInputBody } from "../threads/PendingUserInputBody";
import { NativeWorkspaceTabActivityContext } from "../../native/v5-workspace-context";
import {
  buildPendingUserInputAnswers,
  togglePendingUserInputOptionSelection,
} from "../../lib/threadActivity";
import { makeThreadShellFixture } from "../../test-fixtures";
import {
  approval,
  durable,
  envA,
  envB,
  question,
  requestId,
  userInput,
} from "./decisionInboxFixtures";
const a = approval();
const b = approval(envB, ThreadId.make("thread"), "2026-10-02T00:00:00.000Z");
let registry: AtomRegistry.AtomRegistry;
let root: Root;
let container: HTMLDivElement;
let latest: ReturnType<typeof useDecisionInbox> | undefined;
let session: ReturnType<typeof useDecisionInboxSessionState> | undefined;
function inbox() {
  if (!latest) throw new Error("Inbox not mounted");
  return latest;
}
function Child(props: { session: ReturnType<typeof useDecisionInboxSessionState>; body: boolean }) {
  const value = useDecisionInbox(props.session, () => fixture.focused);
  useLayoutEffect(() => {
    latest = value;
  });
  const request = value.current?.kind === "user_input" ? value.current.request : null;
  return props.body && request ? (
    <>
      <PendingUserInputBody
        pendingUserInput={request}
        drafts={value.drafts}
        respondingUserInputId={null}
        onSelectOption={value.onSelectOption}
        renderCustomAnswer={(q, draft, disabled) => (
          <InputHost
            accessibilityLabel={q.question}
            value={draft?.customAnswer}
            disabled={disabled}
            onChangeText={(text) => value.onChangeCustomAnswer(request.requestId, q.id, text)}
          />
        )}
      />
      <button onClick={() => void value.onSubmit()}>Submit</button>
    </>
  ) : null;
}
function Probe(props: { body?: boolean }) {
  const value = useDecisionInboxSessionState();
  useLayoutEffect(() => {
    session = value;
  });
  return fixture.focused ? <Child session={value} body={props.body ?? false} /> : null;
}
function write(items: readonly DecisionItem[], diagnostics: Partial<Omit<Snapshot, "items">> = {}) {
  const unresolved = [
    ...(diagnostics.loadingRefs ?? []),
    ...(diagnostics.errors ?? []).map(({ ref }) => ref),
  ];
  registry.set(fixture.raw!, {
    items,
    authoritativeRefs: [a.ref, b.ref, ...items.map((item) => item.ref)].filter(
      (ref) =>
        !unresolved.some(
          (other) => other.environmentId === ref.environmentId && other.threadId === ref.threadId,
        ),
    ),
    loadingRefs: [],
    errors: [],
    isLoading: false,
    ...diagnostics,
  });
}
async function render(node: ReactNode) {
  await act(async () =>
    root.render(<RegistryContext.Provider value={registry}>{node}</RegistryContext.Provider>),
  );
}
async function mount(items: readonly DecisionItem[] = [a, b], node: ReactNode = <Probe />) {
  write(items);
  await render(node);
}
function deferred() {
  let finish: (result: AtomCommandResult<void, Error>) => void = () => {
    throw new Error("Missing resolver");
  };
  let reject: (reason: Error) => void = () => {
    throw new Error("Missing rejector");
  };
  const promise = new Promise<AtomCommandResult<void, Error>>((resolve, rejectPromise) => {
    finish = resolve;
    reject = rejectPromise;
  });
  return { promise, finish, reject };
}
function button(label: string) {
  const value = [...container.querySelectorAll("button")].find(
    (element) => element.textContent === label || element.getAttribute("aria-label") === label,
  );
  if (!value) throw new Error(`Missing button: ${label}`);
  return value;
}
async function click(label: string) {
  await act(async () => button(label).click());
}
async function type(label: string, text: string) {
  const element = container.querySelector<HTMLInputElement>(`input[aria-label="${label}"]`);
  if (!element) throw new Error(`Missing input: ${label}`);
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  await act(async () => {
    setter?.call(element, text);
    element.dispatchEvent(new Event("input", { bubbles: true }));
  });
}
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  registry = AtomRegistry.make();
  fixture.registry = registry;
  fixture.focused = true;
  fixture.os = "ios";
  fixture.canGoBack = true;
  fixture.allowed.clear();
  fixture.allowed.add(envA);
  fixture.allowed.add(envB);
  fixture.approval.mockReset().mockResolvedValue(AsyncResult.success(undefined));
  fixture.userInput.mockReset().mockResolvedValue(AsyncResult.success(undefined));
  fixture.evaluations = 0;
  fixture.detailEvaluations = 0;
  fixture.activeItems = 0;
  fixture.activeDetails = 0;
  fixture.producers.clear();
  fixture.producerEvaluations.clear();
  fixture.threads = [];
  fixture.projects = [];
  fixture.threadShell = {};
  fixture.selectedEnvironmentId = null;
  fixture.selectedProjectKey = null;
  fixture.searchQuery = "";
  fixture.navigate = () => {};
  fixture.back = () => {};
  registry.set(fixture.summary!, { count: 0, refs: [] });
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(async () => {
  await act(async () => root.unmount());
  registry.dispose();
  container.remove();
  latest = undefined;
  session = undefined;
  vi.unstubAllGlobals();
});

it("holds a synchronous double-tap lock through receipt until projection removal", async () => {
  const receipt = deferred();
  fixture.approval.mockReturnValueOnce(receipt.promise);
  await mount();
  let pending: Promise<unknown> | undefined;
  await act(async () => {
    pending = inbox().onRespond(requestId, "accept");
    void inbox().onRespond(requestId, "accept");
  });
  expect(fixture.approval).toHaveBeenCalledTimes(1);
  expect(inbox().responding).toBe(true);
  await act(async () => {
    receipt.finish(AsyncResult.success(undefined));
    await pending;
  });
  expect(inbox().current?.id).toBe(a.id);
  expect(inbox().responding).toBe(true);
  await act(async () => write([b]));
  expect(inbox().current?.id).toBe(b.id);
  expect(inbox().responding).toBe(false);
});

it("keeps distinct drafts and sends the full destination when request IDs collide", async () => {
  const qa = userInput();
  const qb = userInput(envB);
  const qc = {
    ...userInput(envB, [question], ThreadId.make("second")),
    createdAt: "2026-10-03T00:00:00.000Z",
  };
  await mount([qc, qb, qa]);
  expect(inbox().current?.id).toBe(qa.id);
  await act(async () => {
    inbox().onChangeCustomAnswer(requestId, "q", "A answer");
    inbox().skip();
  });
  await act(async () => inbox().onChangeCustomAnswer(requestId, "q", "B answer"));
  await act(async () => inbox().onSubmit());
  expect(fixture.userInput).toHaveBeenCalledWith({
    environmentId: envB,
    input: { threadId: qb.ref.threadId, requestId, answers: { q: "B answer" } },
  });
  expect(session?.draftsById[qa.id]?.q?.customAnswer).toBe("A answer");
  expect(session?.draftsById[qb.id]?.q?.customAnswer).toBe("B answer");
  expect(session?.draftsById[qc.id]).toBeUndefined();
});

it("waits for initial loading then corrects two flagged threads to three requests", async () => {
  write([], { loadingRefs: [a.ref, b.ref], isLoading: true });
  await render(<Probe />);
  expect(inbox().current).toBeNull();
  const third = approval(envA, ThreadId.make("second"));
  await act(async () => write([b, third, a]));
  expect(inbox().queue).toHaveLength(3);
  expect(inbox().position).toBe(1);
});

it("waits for staggered initial responses and selects the oldest decision", async () => {
  write([b], { loadingRefs: [a.ref], isLoading: true });
  await render(<Probe />);
  expect(inbox().current).toBeNull();
  expect(session?.selected).toBeNull();
  await act(async () => write([b, a]));
  expect(inbox().current?.id).toBe(a.id);
  expect(inbox().position).toBe(1);
});

it("keeps drafts and skip positions through disconnect, other skips and reconnect", async () => {
  const qa = userInput();
  const qb = userInput(envB);
  const qc = {
    ...userInput(envB, [question], ThreadId.make("second")),
    createdAt: "2026-10-03T00:00:00.000Z",
  };
  await mount([qa, qb, qc]);
  await act(async () => {
    inbox().onChangeCustomAnswer(requestId, "q", "Keep across disconnect");
    inbox().skip();
  });
  await act(async () => write([qb, qc], { authoritativeRefs: [qb.ref, qc.ref] }));
  expect(session?.draftsById[qa.id]?.q?.customAnswer).toBe("Keep across disconnect");
  await act(async () => inbox().skip());
  await act(async () => write([qa, qb, qc]));
  expect(inbox().queue.map((entry) => entry.id)).toEqual([qc.id, qa.id, qb.id]);
  await act(async () => inbox().skip());
  expect(inbox().current?.id).toBe(qa.id);
  expect(inbox().drafts.q?.customAnswer).toBe("Keep across disconnect");
  await act(async () => write([qb, qc]));
  expect(session?.draftsById[qa.id]).toBeUndefined();
  expect(session?.skippedIds).not.toContain(qa.id);
});

it("keeps the receipt lock through disconnect and reconnect until live removal", async () => {
  await mount([a]);
  await act(async () => inbox().onRespond(requestId, "accept"));
  await act(async () => write([], { authoritativeRefs: [] }));
  expect(session?.busyById[a.id]).toBe(true);
  expect(session?.inFlight.current.has(a.id)).toBe(true);
  await act(async () => write([a]));
  expect(inbox().responding).toBe(true);
  await act(async () => inbox().onRespond(requestId, "accept"));
  expect(fixture.approval).toHaveBeenCalledTimes(1);
  await act(async () => write([]));
  expect(session?.busyById[a.id]).toBeUndefined();
  expect(session?.inFlight.current.has(a.id)).toBe(false);
});

it("pins the draft and disables replies through its own reload or error", async () => {
  const qa = userInput();
  await mount([qa, b]);
  await act(async () => inbox().onChangeCustomAnswer(requestId, "q", "Keep me"));
  await act(async () => write([b], { loadingRefs: [qa.ref], isLoading: true }));
  expect(inbox().current?.id).toBe(qa.id);
  expect(inbox().paused).toBe(true);
  await act(async () => inbox().onSubmit());
  expect(fixture.userInput).not.toHaveBeenCalled();
  await act(async () => write([b], { errors: [{ ref: qa.ref, message: "Disconnected" }] }));
  expect(inbox().drafts.q?.customAnswer).toBe("Keep me");
  await act(async () => write([qa, b]));
  expect(inbox().paused).toBe(false);
  expect(inbox().drafts.q?.customAnswer).toBe("Keep me");
});

it.each(["failure", "throw"])(
  "retains drafts after %s and retries until projection removal",
  async (mode) => {
    const qa = userInput();
    if (mode === "failure")
      fixture.userInput.mockResolvedValueOnce(
        AsyncResult.failure(Cause.fail(new Error("Offline"))),
      );
    else fixture.userInput.mockRejectedValueOnce(new Error("Offline"));
    await mount([qa, b]);
    await act(async () => inbox().onChangeCustomAnswer(requestId, "q", "Retained"));
    await act(async () => inbox().onSubmit());
    expect(inbox().error).toContain("Offline");
    expect(inbox().responding).toBe(false);
    expect(inbox().drafts.q?.customAnswer).toBe("Retained");
    await act(async () => inbox().onSubmit());
    expect(inbox().responding).toBe(true);
    expect(inbox().current?.id).toBe(qa.id);
    await act(async () => write([b]));
    expect(inbox().current?.id).toBe(b.id);
  },
);

it("ignores late failures after another device removed the submitting request", async () => {
  const receipt = deferred();
  fixture.approval.mockReturnValueOnce(receipt.promise);
  await mount();
  let pending: Promise<unknown> | undefined;
  await act(async () => {
    pending = inbox().onRespond(requestId, "accept");
  });
  await act(async () => write([b]));
  fixture.approval.mockResolvedValueOnce(AsyncResult.failure(Cause.fail(new Error("B failed"))));
  await act(async () => inbox().onRespond(requestId, "decline"));
  await act(async () => {
    receipt.finish(AsyncResult.failure(Cause.fail(new Error("Late A"))));
    await pending;
  });
  expect(inbox().current?.id).toBe(b.id);
  expect(inbox().error).toContain("B failed");
  expect(session?.errorsById[a.id]).toBeUndefined();
});

it("rechecks the destination grant immediately before a retained callback", async () => {
  await mount([b, a]);
  await act(async () => inbox().skip());
  const respond = inbox().onRespond;
  fixture.allowed.delete(envB);
  await act(async () => respond(requestId, "accept"));
  expect(fixture.approval).not.toHaveBeenCalled();
  expect(inbox().error).toContain("no longer available");
  await render(<Probe />);
  expect(inbox().canOperateThread).toBe(false);
  fixture.allowed.add(envB);
  await render(<Probe />);
  await act(async () => inbox().onRespond(requestId, "accept"));
  expect(fixture.approval.mock.calls[0]?.[0]).toMatchObject({ environmentId: envB });
});

it("rejects disconnected destinations, nonresumable requests and obsolete approval choices", async () => {
  await mount();
  const respond = inbox().onRespond;
  await act(async () => {
    write([b]);
    await respond(requestId, "accept");
  });
  expect(fixture.approval).not.toHaveBeenCalled();
  const unavailable: typeof a = {
    ...a,
    request: { ...a.request, responseCapability: "not_resumable" },
  };
  await act(async () => write([unavailable]));
  await act(async () => inbox().onRespond(requestId, "accept"));
  expect(fixture.approval).not.toHaveBeenCalled();
  const custom: typeof a = {
    ...a,
    request: { ...a.request, options: [{ decision: "acceptAlways", label: "Allow tool" }] },
  };
  await act(async () => write([custom]));
  await act(async () => inbox().onRespond(requestId, "decline"));
  expect(fixture.approval).not.toHaveBeenCalled();
  await act(async () => inbox().onRespond(requestId, "acceptAlways"));
  expect(fixture.approval.mock.calls[0]?.[0]).toMatchObject({
    input: { decision: "acceptAlways" },
  });
});

it("cycles skips locally, restores drafts and prunes removed skipped IDs", async () => {
  const qa = userInput();
  const qb = userInput(envB);
  await mount([qb, qa]);
  await act(async () => {
    inbox().onChangeCustomAnswer(requestId, "q", "Saved");
    inbox().skip();
  });
  expect(inbox().current?.id).toBe(qb.id);
  await act(async () => inbox().skip());
  expect(inbox().drafts.q?.customAnswer).toBe("Saved");
  await act(async () => inbox().skip());
  expect(inbox().current?.id).toBe(qb.id);
  await act(async () => write([qb]));
  await act(async () => inbox().skip());
  expect(inbox().current?.id).toBe(qb.id);
  expect(session?.skippedIds).toEqual([qb.id]);
  expect(fixture.userInput).not.toHaveBeenCalled();
  expect(fixture.approval).not.toHaveBeenCalled();
});

it("seeds once, preserves explicit clearing and builds multiselect/custom answers", async () => {
  const seeded = userInput(envA, [{ ...question, initialAnswer: "Initial" }]);
  await mount([seeded, b]);
  expect(inbox().drafts.q?.customAnswer).toBe("Initial");
  await act(async () => {
    inbox().onChangeCustomAnswer(requestId, "q", "");
    inbox().skip();
  });
  await act(async () => inbox().skip());
  expect(inbox().drafts.q?.customAnswer).toBe("");
  await act(async () => inbox().onSelectOption(requestId, question, "one"));
  await act(async () => inbox().onSelectOption(requestId, question, "two"));
  expect(inbox().answers).toEqual({ q: ["one", "two"] });
  await act(async () => inbox().onChangeCustomAnswer(requestId, "q", "Custom"));
  expect(inbox().answers).toEqual({ q: "Custom" });
});

it("rejects obsolete fields and does not submit incomplete answers", async () => {
  await mount([userInput()]);
  await act(async () => {
    inbox().onSelectOption(requestId, { ...question, id: "old" }, "one");
    inbox().onSelectOption(requestId, question, "obsolete");
    inbox().onChangeCustomAnswer(requestId, "old", "bad");
    await inbox().onSubmit();
  });
  expect(fixture.userInput).not.toHaveBeenCalled();
  expect(inbox().answers).toBeNull();
  expect(session?.draftsById).toEqual({});
});

it("reads no details on first hidden mount and rejects hidden response/retry callbacks", async () => {
  fixture.focused = false;
  write([userInput(), b]);
  await render(<Probe />);
  expect(fixture.evaluations).toBe(0);
  expect(fixture.detailEvaluations).toBe(0);
  expect(fixture.activeItems).toBe(0);
  expect(fixture.activeDetails).toBe(0);
  fixture.focused = true;
  await render(<Probe />);
  expect(fixture.activeItems).toBe(1);
  expect(fixture.activeDetails).toBe(1);
  await act(async () => inbox().onChangeCustomAnswer(requestId, "q", "Survives blur"));
  const stale = inbox();
  const get = vi.spyOn(registry, "get");
  fixture.focused = false;
  await render(<Probe />);
  get.mockClear();
  expect(fixture.activeItems).toBe(0);
  expect(fixture.activeDetails).toBe(0);
  const before = fixture.evaluations;
  await act(async () => {
    write([userInput(envB)]);
    await stale.onSubmit();
    stale.retry();
  });
  expect(get).not.toHaveBeenCalled();
  expect(fixture.userInput).not.toHaveBeenCalled();
  expect(fixture.evaluations).toBe(before);
  fixture.focused = true;
  await render(<Probe />);
  expect(inbox().current?.ref.environmentId).toBe(envB);
  expect(session?.draftsById[userInput().id]).toBeUndefined();
  get.mockRestore();
});

it("commits explicit itemId approvals even when unfocused or after current moved to another row, while 2-arg onRespond still guards on focus", async () => {
  await mount([a, b]);
  expect(inbox().current?.id).toBe(a.id);

  // Move current to b via skip, then blur the inbox (e.g. tab switch while staged undo flushes).
  await act(async () => inbox().skip());
  expect(inbox().current?.id).toBe(b.id);
  const respond = inbox().onRespond;
  fixture.focused = false;
  await render(<Probe />);

  // Plain 2-arg onRespond still refuses when unfocused.
  await act(async () => {
    await respond(requestId, "accept");
  });
  expect(fixture.approval).not.toHaveBeenCalled();

  // Explicit itemId + allowUnfocused commits row A even though unfocused AND current was row B.
  await act(async () => {
    await respond(requestId, "accept", { itemId: a.id, allowUnfocused: true });
  });
  expect(fixture.approval).toHaveBeenCalledTimes(1);
  expect(fixture.approval).toHaveBeenLastCalledWith({
    environmentId: envA,
    input: { threadId: a.ref.threadId, requestId, decision: "accept" },
  });

  // Also commits row B independently with allowUnfocused.
  await act(async () => {
    await respond(requestId, "decline", { itemId: b.id, allowUnfocused: true });
  });
  expect(fixture.approval).toHaveBeenCalledTimes(2);
  expect(fixture.approval).toHaveBeenLastCalledWith({
    environmentId: envB,
    input: { threadId: b.ref.threadId, requestId, decision: "decline" },
  });
});

it("keeps the draft, skip order and in-flight guard when covering Thread blurs Decisions", async () => {
  const qa = userInput();
  const qb = userInput(envB);
  const receipt = deferred();
  fixture.userInput.mockReturnValueOnce(receipt.promise);
  await mount([qa, qb]);
  await act(async () => {
    inbox().onChangeCustomAnswer(requestId, "q", "A saved");
    inbox().skip();
  });
  await act(async () => inbox().onChangeCustomAnswer(requestId, "q", "B saved"));
  let pending: Promise<unknown> | undefined;
  await act(async () => {
    pending = inbox().onSubmit();
  });
  fixture.focused = false;
  await render(<Probe />);
  await act(async () => {
    receipt.finish(AsyncResult.success(undefined));
    await pending;
  });
  fixture.focused = true;
  await render(<Probe />);
  expect(inbox().current?.id).toBe(qb.id);
  expect(inbox().drafts.q?.customAnswer).toBe("B saved");
  expect(inbox().responding).toBe(true);
  expect(session?.skippedIds).toEqual([qa.id]);
});

it("refreshes each failed producer once and retains the pinned draft on retry", async () => {
  const qa = userInput();
  await mount([qa]);
  await act(async () => inbox().onChangeCustomAnswer(requestId, "q", "Draft"));
  await act(async () =>
    write([], {
      errors: [
        { ref: qa.ref, message: "Failed" },
        { ref: qa.ref, message: "Failed again" },
      ],
    }),
  );
  const key = JSON.stringify([qa.ref.environmentId, qa.ref.threadId]);
  const before = fixture.producerEvaluations.get(key) ?? 0;
  const refresh = vi.spyOn(registry, "refresh");
  await act(async () => inbox().retry());
  expect(refresh).toHaveBeenCalledTimes(1);
  expect(refresh.mock.calls[0]?.[0]).toBe(
    fixture.producers.get(JSON.stringify([qa.ref.environmentId, qa.ref.threadId])),
  );
  expect(fixture.producerEvaluations.get(key)).toBeGreaterThan(before);
  expect(inbox().drafts.q?.customAnswer).toBe("Draft");
  refresh.mockRestore();
});

it("answers through mounted body option and text interactions without selection", async () => {
  await mount([userInput()], <Probe body />);
  await click("OneFirst");
  await click("TwoSecond");
  expect(inbox().answers).toEqual({ q: ["one", "two"] });
  await type(question.question, "Typed reply");
  await click("Submit");
  expect(fixture.userInput.mock.calls[0]?.[0]).toMatchObject({
    input: { answers: { q: "Typed reply" } },
  });
});

it("sends a durable decision from the route screen and drops a choice the live decision no longer offers", async () => {
  const item = durable();
  write([item], { feedEnvironments: [envA] });
  await render(<DecisionsRouteScreen />);
  await click("Submit decision");
  expect(fixture.userInput).toHaveBeenCalledExactlyOnceWith({
    environmentId: envA,
    input: { id: "decision:1", optionId: "sqlite", reason: "Chose SQLite." },
  });
  await act(async () => write([{ ...item, id: "second" }], { feedEnvironments: [envA] }));
  await click("Postgres");
  const stale = button("Submit decision");
  const options = item.decision.options.filter((option) => option.id !== "pg");
  await act(async () => {
    write([{ ...item, id: "second", decision: { ...item.decision, options } }], {
      feedEnvironments: [envA],
    });
    stale.click();
  });
  expect(fixture.userInput).toHaveBeenCalledTimes(1);
});

it("opens a workspace file a Decisions question cites by absolute path at its workspace path", async () => {
  const projectId = ProjectId.make("project");
  fixture.threadShell = { environmentId: envA, projectId, worktreePath: null };
  fixture.projects = [
    {
      environmentId: envA,
      id: projectId,
      title: "Project",
      workspaceRoot: "/synthetic/repo",
      repositoryIdentity: null,
      defaultModelSelection: null,
      scripts: [],
      createdAt: a.createdAt,
      updatedAt: a.createdAt,
    },
  ];
  const navigate = vi.fn();
  fixture.navigate = navigate;
  const cited = { ...question, question: "Update [probe.md](/synthetic/repo/docs/probe.md:12)?" };
  await mount([userInput(envA, [cited])], <DecisionsRouteScreen />);
  await click("probe.md");
  expect(navigate).toHaveBeenCalledExactlyOnceWith("ThreadFile", {
    environmentId: envA,
    threadId: "thread",
    path: ["docs", "probe.md"],
    line: "12",
  });
});

it("renders recovery and honest empty states then allows a recovered answer", async () => {
  write([], { loadingRefs: [a.ref], isLoading: true });
  await render(<DecisionsRouteScreen />);
  expect(container.textContent).toContain("Loading decisions…");
  expect(container.textContent).not.toContain("No pending thread requests");
  await act(async () => write([], { errors: [{ ref: a.ref, message: "Detail failure" }] }));
  expect(container.textContent).toContain("Some decisions could not be loaded.");
  await click("Retry");
  await act(async () => write([userInput()]));
  await click("OneFirst");
  await click("Submit answers");
  expect(fixture.userInput).toHaveBeenCalledTimes(1);
  await act(async () => write([]));
  expect(container.textContent).toContain("No pending thread requests");
});

it("shows partial counts, failure text and disabled nonresumable actions", async () => {
  fixture.userInput.mockRejectedValueOnce(new Error("Send failed"));
  write([userInput()], { errors: [{ ref: b.ref, message: "B unavailable" }] });
  await render(<DecisionsRouteScreen />);
  expect(container.textContent).toContain("1 loaded");
  await click("OneFirst");
  await click("Submit answers");
  expect(container.textContent).toContain("Send failed");
  const unavailable: ReturnType<typeof userInput> = {
    ...userInput(),
    request: { ...userInput().request, responseCapability: "not_resumable" },
  };
  await act(async () => write([unavailable]));
  await click("Submit answers");
  expect(fixture.userInput).toHaveBeenCalledTimes(1);
  await act(async () =>
    write([{ ...a, request: { ...a.request, responseCapability: "not_resumable" } }]),
  );
  await click("Allow once");
  await click("Allow session");
  await click("Decline");
  expect(fixture.approval).not.toHaveBeenCalled();
});

it.each(["ios", "android"])(
  "keeps %s feed edits, collapse, submit and dismiss around the extracted body",
  async (os) => {
    fixture.os = os;
    vi.resetModules();
    const { PendingUserInputCard } = await import("../threads/PendingUserInputCard");
    const submitted = vi.fn();
    const dismissed = vi.fn();
    function Feed() {
      const [drafts, setDrafts] = useState<
        Record<string, { customAnswer?: string; selectedOptionValues?: readonly string[] }>
      >({});
      const [collapsed, setCollapsed] = useState(false);
      const maxHeight = useDerivedValue(() => 400);
      return (
        <PendingUserInputCard
          canOperateThread
          pendingUserInput={userInput().request}
          maxHeight={maxHeight}
          collapsed={collapsed}
          onToggleCollapsed={() => setCollapsed((value) => !value)}
          drafts={drafts}
          answers={buildPendingUserInputAnswers([question], drafts)}
          respondingUserInputId={null}
          onSelectOption={(_id, q, value) =>
            setDrafts((previous) => ({
              ...previous,
              [q.id]: togglePendingUserInputOptionSelection(q, previous[q.id], value),
            }))
          }
          onChangeCustomAnswer={(_id, q, value) => setDrafts({ [q]: { customAnswer: value } })}
          onSubmit={async () => {
            submitted(drafts);
          }}
          onDismiss={async () => {
            dismissed();
          }}
        />
      );
    }
    await render(<Feed />);
    await click("OneFirst");
    await click("TwoSecond");
    await click("Submit answers");
    expect(submitted).toHaveBeenCalledWith({
      q: { customAnswer: "", selectedOptionValues: ["one", "two"] },
    });
    await type("Choose an answer", "Feed answer");
    await click("Submit answers");
    expect(submitted).toHaveBeenCalledWith({ q: { customAnswer: "Feed answer" } });
    await click("Dismiss without answering");
    expect(dismissed).toHaveBeenCalledTimes(1);
    const toggle = container.querySelector<HTMLButtonElement>('button[aria-label*="Collapse"]');
    if (!toggle) throw new Error("Missing collapse control");
    await act(async () => toggle.click());
    await click("Expand user input, 1 question");
    await type("Choose an answer", "After expansion");
    await click("Submit answers");
    expect(submitted).toHaveBeenLastCalledWith({ q: { customAnswer: "After expansion" } });
  },
);

// Keep actual Home/sidebar branch selection and shared list derivation. Only
// device chrome and runtime owners are adapted for the DOM harness.
vi.mock("@legendapp/list/react-native", () => ({
  LegendList: <A,>(props: {
    data: readonly A[];
    ListHeaderComponent?: ReactNode;
    ListEmptyComponent?: ReactNode;
    renderItem: (info: { item: A; index: number }) => ReactNode;
    keyExtractor: (item: A) => string;
  }) => (
    <section>
      {props.ListHeaderComponent}
      {props.data.length > 0
        ? props.data.map((item, index) => (
            <div key={props.keyExtractor(item)}>{props.renderItem({ item, index })}</div>
          ))
        : props.ListEmptyComponent}
    </section>
  ),
}));
vi.mock("@legendapp/list/reanimated", async () => ({
  AnimatedLegendList: (await import("@legendapp/list/react-native")).LegendList,
}));
vi.mock("../threads/threadListAnimations", () => ({ THREAD_SIDEBAR_ROW_LAYOUT: undefined }));
vi.mock("react-native-screens", () => ({ ScrollViewMarker: Box }));
vi.mock("react-native-gesture-handler", () => ({
  GestureDetector: Box,
  useNativeGesture: () => ({}),
}));
vi.mock("../../native/v5-workspace-context", async () => {
  const { createContext } = await import("react");
  return {
    NativePrimaryColumnContext: createContext(null),
    NativeWorkspaceTabActivityContext: createContext<{
      readonly active: boolean;
      readonly prewarming?: boolean;
      readonly isActive: () => boolean;
    } | null>(null),
  };
});
vi.mock("../../native/scrollEdgeEffects", () => ({ nativeHeaderScrollEdgeEffects: {} }));
vi.mock("../../native/native-layout-metrics", () => ({
  useNativeLayoutMetrics: () => null,
  useNativeColumnLayoutMetrics: () => null,
}));
vi.mock("../../native/native-glass", () => ({ NATIVE_LIQUID_GLASS_SUPPORTED: false }));
vi.mock("../../native/NativeWorkspaceColumns", () => ({
  useNativeWorkspaceColumnsSupported: () => false,
}));
vi.mock("../../native/StackHeader", () => ({ NativeStackScreenOptions: () => null }));
vi.mock("../../components/ui/useAndroidControlSizing", () => ({
  useAndroidControlSizing: () => ({ fabClearance: 80, smallIconSize: 16 }),
}));
vi.mock("../../components/ui/useToolbarLayout", () => ({
  useToolbarLayout: () => ({ height: 56, paddingTop: 0, paddingBottom: 0 }),
}));
vi.mock("../../components/ui/FloatingActionButton", () => ({
  FloatingActionButton: () => null,
}));
vi.mock("../../components/ui/AppActivityIndicator", () => ({ AppActivityIndicator: () => null }));
vi.mock("../../components/CompactBrandTitle", () => ({ CompactBrandTitle: () => null }));
vi.mock("../../state/queries", () => ({
  useThreadSearch: (_ids: unknown, query: string) => ({ matches: [], query, isPending: false }),
}));
vi.mock("../../state/thread-order", () => ({ usePendingThreadOrder: () => null }));
vi.mock("../threads/ThreadListBotsFold", () => ({ ThreadListBotsFold: () => null }));
vi.mock("../threads/goatBotThreadVisibility", async () => {
  const { Atom } = await import("effect/reactivity");
  return { hiddenGoatBotThreadKeysAtom: Atom.make(new Set<string>() as ReadonlySet<string>) };
});
vi.mock("../../state/use-thread-outbox", () => ({ useQueuedThreadKeys: () => new Set() }));
vi.mock("../../state/use-pending-new-tasks", () => import("../../testing/noPendingNewTasks"));
vi.mock("../../state/server", () => ({ serverEnvironment: { answerDecision: "answerDecision" } }));
vi.mock("../../state/presentation", () => import("../../testing/threadListEnvironments"));
vi.mock("../threads/thread-provider-instance", () => ({
  useThreadRowProviderInstanceResolver: () => () => null,
}));
vi.mock("../threads/use-thread-list-v2-shelf-preferences", () => ({
  useThreadListV2ShelfPreferences: () => ({
    loaded: true,
    settledShelfExpanded: false,
    snoozedShelfExpanded: false,
    workingShelfEnabled: false,
    workingShelfExpanded: false,
    toggleSettledShelf: () => {},
    toggleSnoozedShelf: () => {},
    toggleWorkingShelf: () => {},
  }),
}));
vi.mock("../threads/use-thread-list-v2-launch-groups", () => import("../../testing/launchGroups"));
vi.mock("../threads/thread-list-v2-items", () => ({
  ThreadListV2Row: (props: { thread: EnvironmentThreadShell }) => <p>{props.thread.title}</p>,
  ThreadListV2PendingRow: () => null,
  ThreadListV2SettledShelfHeader: () => <p>Settled</p>,
  ThreadListV2ShowMoreRow: () => null,
  ThreadListV2SnoozedShelfHeader: () => <p>Snoozed</p>,
  ThreadListV2WorkingShelfHeader: () => <p>Working</p>,
}));
vi.mock("../keyboard/threadKeyboardShortcuts", () => ({ useThreadJumpShortcuts: () => {} }));
vi.mock("../keyboard/hardwareKeyboardCommands", () => ({ useHardwareKeyboardCommand: () => {} }));
vi.mock("../home/thread-swipe-actions", () => ({
  SwipeableScrollGateProvider: Box,
  useSwipeableScrollGate: () => ({ swipeEnabled: false, scrollGateHandlers: {} }),
}));
vi.mock("../home/FabScrollContext", () => ({ useFabScroll: () => () => {} }));
vi.mock("../workspace/WorkspaceTabsContext", () => ({ useWorkspaceTabs: () => null }));
// Standalone Home has no phone launcher or native terminal subscriptions.
vi.mock("../workspace/ThreadsTerminalsView", () => ({}));
vi.mock("../home/ThreadListFilters", () => ({ ThreadListFilters: () => null }));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({ themeVariables: { "--color-drawer": "white" } }),
}));
vi.mock("../home/home-list-options", () => ({
  useHomeListOptions: () => ({
    options: {
      selectedEnvironmentId: fixture.selectedEnvironmentId,
      selectedProjectKey: fixture.selectedProjectKey,
      projectGroupingMode: "repository",
      projectSortOrder: "updated_at",
    },
    setSelectedEnvironmentId: () => {},
    setSelectedProjectKey: () => {},
  }),
}));
vi.mock("../home/usePendingTaskListActions", () => ({
  usePendingTaskListActions: () => ({
    openPendingTask: () => {},
    confirmDeletePendingTask: () => {},
  }),
}));
vi.mock("../home/useThreadListActions", () => ({
  useThreadListActions: () => ({
    archiveThread: () => {},
    confirmDeleteThread: () => {},
    settleThread: () => {},
    snoozeThread: () => {},
    unsnoozeThread: () => {},
    unsettleThread: () => {},
    pinThread: () => {},
    unpinThread: () => {},
    setThreadAutoSettle: () => {},
    moveThread: () => {},
    renameThread: () => {},
    regenerateThreadTitle: () => {},
  }),
}));
vi.mock("../home/WorkspaceConnectionTitle", () => ({
  getConnectionAwareBrandHeaderOptions: () => ({}),
  WorkspaceConnectionTitle: Box,
}));
vi.mock("../threads/sidebar-header-actions", () => ({ SidebarHeaderActions: () => null }));
vi.mock("../home/ThreadListToolbar", () => ({ ThreadListToolbar: () => null }));
vi.mock("../threads/sidebar-filter-button", () => ({ SidebarFilterButton: () => null }));
vi.mock("../threads/sidebar-native-header-items", () => ({ createSidebarHeaderItems: () => [] }));
vi.mock("../threads/sidebar-navigation-shell", () => ({ SidebarNavigationShell: Box }));
vi.mock("../../state/workspace", () => ({
  useWorkspaceState: () => ({ environments: [], state: catalogState }),
}));

import { HomeScreen } from "../home/HomeScreen";
import { buildHomeProjectScopes } from "../home/homeThreadList";
import { ThreadNavigationSidebar } from "../threads/ThreadNavigationSidebar";
import type { WorkspaceState } from "../../state/workspaceModel";

const catalogState: WorkspaceState = {
  isLoadingConnections: false,
  hasConnections: true,
  hasReadyEnvironment: true,
  hasConnectingEnvironment: false,
  hasSyncingConnectedEnvironment: false,
  connectingEnvironments: [],
  connectionState: "connected",
  connectionError: null,
  networkStatus: "online",
  hasLoadedShellSnapshot: true,
  hasPendingShellSnapshot: false,
  shellSnapshotError: null,
};
const noop = () => {};
const success = async () => true;
function homeProps(onOpenDecisions: () => void): ComponentProps<typeof HomeScreen> {
  return {
    projects: fixture.projects,
    threads: fixture.threads,
    pendingTasks: [],
    catalogState,
    savedConnectionsById: {},
    environments: [],
    searchQuery: fixture.searchQuery,
    selectedEnvironmentId: fixture.selectedEnvironmentId,
    selectedProjectKey: fixture.selectedProjectKey,
    projectSortOrder: "updated_at",
    projectGroupingMode: "repository",
    onSearchQueryChange: noop,
    onEnvironmentChange: noop,
    onProjectChange: noop,
    onAddConnection: noop,
    onOpenDecisions,
    onOpenSettings: noop,
    onStartNewTask: noop,
    onSelectThread: noop,
    onArchiveThread: noop,
    onDeleteThread: noop,
    onSettleThread: success,
    onSnoozeThread: success,
    onUnsnoozeThread: success,
    onUnsettleThread: noop,
    onPinThread: success,
    onUnpinThread: success,
    onSetThreadAutoSettle: success,
    onMoveThread: success,
    onRenameThread: noop,
    onRegenerateThreadTitle: success,
    onMarkThreadUnread: noop,
    onSelectPendingTask: noop,
    onDeletePendingTask: noop,
    onNewThreadOnBranch: noop,
    onNewThreadInProject: noop,
  };
}
function NavigationHarness(props: { surface: "home" | "sidebar" | "direct" }) {
  const [route, setRoute] = useState("Home");
  const [threadRef, setThreadRef] = useState<ScopedThreadRef | null>(null);
  useLayoutEffect(() => {
    fixture.navigate = (name, ref) => {
      setRoute(name);
      setThreadRef(ref ?? null);
    };
    fixture.back = () => setRoute("Home");
  });
  const open = () => setRoute("Decisions");
  if (route === "Thread")
    return (
      <>
        <p>{`Opened ${threadRef?.environmentId}/${threadRef?.threadId}`}</p>
        <button onClick={() => setRoute("Decisions")}>Back to decisions</button>
      </>
    );
  if (route === "Decisions" || props.surface === "direct") return <DecisionsRouteScreen />;
  return props.surface === "home" ? (
    <HomeScreen {...homeProps(open)} />
  ) : (
    <ThreadNavigationSidebar
      width={320}
      visible
      selectedThreadKey={null}
      onOpenDecisions={open}
      onOpenSettings={noop}
      onOpenEnvironmentSettings={noop}
      onOpenThreadPullRequests={noop}
      onOpenPendingTask={noop}
      onNewThreadOnBranch={noop}
      onNewThreadInProject={noop}
      onSearchQueryChange={noop}
      onSelectThread={noop}
      onRequestVisibility={noop}
      searchQuery={fixture.searchQuery}
    />
  );
}

it.each([
  ["home", "ios", "populated"],
  ["home", "android", "populated"],
  ["home", "ios", "empty"],
  ["home", "android", "empty"],
  ["home", "ios", "filtered"],
  ["home", "android", "filtered"],
  ["sidebar", "ios", "populated"],
  ["sidebar", "android", "populated"],
  ["sidebar", "ios", "empty"],
  ["sidebar", "android", "empty"],
  ["sidebar", "ios", "filtered"],
  ["sidebar", "android", "filtered"],
  ["home", "ios", "project"],
  ["home", "android", "project"],
  ["sidebar", "ios", "project"],
  ["sidebar", "android", "project"],
  ["home", "ios", "environment"],
  ["home", "android", "environment"],
  ["sidebar", "ios", "environment"],
  ["sidebar", "android", "environment"],
])(
  "keeps %s %s %s Decisions above the roster and navigates to the scoped thread",
  async (surface, os, roster) => {
    if (surface !== "home" && surface !== "sidebar") throw new Error("Invalid test surface");
    fixture.os = os;
    fixture.threads =
      roster === "empty"
        ? []
        : [makeThreadShellFixture({ title: "Navigation thread", environmentId: envA })];
    fixture.searchQuery = roster === "filtered" ? "unmatched query" : "";
    if (roster === "project") {
      fixture.projects = [
        {
          environmentId: envA,
          id: ProjectId.make("other-project"),
          title: "Other project",
          workspaceRoot: "/synthetic/other-project",
          repositoryIdentity: null,
          defaultModelSelection: null,
          scripts: [],
          createdAt: a.createdAt,
          updatedAt: a.createdAt,
        },
      ];
      fixture.selectedProjectKey = buildHomeProjectScopes({
        projects: fixture.projects,
        environmentId: null,
        projectGroupingMode: "repository",
      })[0]!.key;
    }
    if (roster === "environment") fixture.selectedEnvironmentId = envB;
    registry.set(fixture.summary!, { count: 2, refs: [a.ref, b.ref] });
    write([userInput(envB)]);
    await render(<NavigationHarness surface={surface} />);
    const row = button("2 decisions waiting");
    expect(
      [...container.querySelectorAll("button")].filter(
        (element) => element.textContent === "2 decisions waiting",
      ),
    ).toHaveLength(1);
    const rosterText = [...container.querySelectorAll("p")].find(
      (element) => element.textContent === "Navigation thread",
    );
    if (roster === "populated") {
      expect(rosterText).toBeDefined();
      if (rosterText)
        expect(
          row.compareDocumentPosition(rosterText) & Node.DOCUMENT_POSITION_FOLLOWING,
        ).toBeTruthy();
    } else expect(rosterText).toBeUndefined();
    expect(fixture.detailEvaluations).toBe(0);
    await click("2 decisions waiting");
    expect(container.textContent).toContain("Choose an answer");
    await click("Go to thread");
    expect(container.textContent).toContain("Opened B/thread");
    await click("Back to decisions");
    await click("Back");
    expect(container.textContent).toContain("2 decisions waiting");
    await act(async () => registry.set(fixture.summary!, { count: 0, refs: [] }));
    expect(container.textContent).not.toContain("decisions waiting");
  },
);

it("supports a direct empty route and Home fallback", async () => {
  fixture.canGoBack = false;
  write([]);
  const navigate = vi.fn();
  fixture.navigate = navigate;
  await render(<DecisionsRouteScreen />);
  expect(container.textContent).toContain("No pending thread requests");
  await click("Back");
  expect(navigate).toHaveBeenCalledWith("Home", undefined);
});

it("leads remote inbox metadata with the scoped project and preserves machine actions", async () => {
  const ref = { environmentId: envA, threadId: ThreadId.make("goat2-remote:peer-1:thread") };
  const projectId = ProjectId.make("goat2-remote:peer-1:project");
  fixture.threadShell = {
    environmentId: envA, projectId, title: "Remote task",
    source: { remoteMachine: { nodeId: "peer-1", name: "Studio" } } as EnvironmentThreadShell["source"],
  };
  fixture.projects = [{
    environmentId: envA, id: projectId, title: "Project", workspaceRoot: "/remote/repo",
    repositoryIdentity: null, defaultModelSelection: null, scripts: [],
    createdAt: a.createdAt, updatedAt: a.createdAt,
  }];
  const onOpen = vi.fn();
  await render(<RemoteInboxThreadRow threadRef={ref} onOpen={onOpen} />);
  const icon = container.querySelector('[data-project="/remote/repo"]');
  expect(icon).not.toBeNull();
  expect(icon?.parentElement?.firstElementChild).toBe(icon);
  expect(icon?.nextElementSibling?.textContent).toBe("Project");
  expect(container.textContent).toContain("Remote taskProject· Studio");
  await click("Open thread");
  expect(onOpen).toHaveBeenCalledTimes(1);
  fixture.projects = [];
  await render(<RemoteInboxThreadRow threadRef={ref} />);
  expect(container.querySelector("[data-project]")).toBeNull();
  expect(container.textContent).toContain("Update GOAT 2 on Studio");
});

it("names the remote Mac and answers its approval using the scoped thread", async () => {
  const threadId = ThreadId.make("goat2-remote:peer-1:thread");
  fixture.threadShell = { source: { remoteMachine: { nodeId: "peer-1", name: "Mac Studio" } } as EnvironmentThreadShell["source"] };
  await mount([approval(envA, threadId)], <DecisionsRouteScreen />);
  expect(container.textContent).toContain("Mac Studio");
  await click("Allow once");
  expect(fixture.approval).toHaveBeenCalledWith({ environmentId: envA, input: { threadId, requestId, decision: "accept" } });
});

it("submits a remote question using the scoped thread", async () => {
  const threadId = ThreadId.make("goat2-remote:peer-1:thread");
  await mount([userInput(envA, [question], threadId)], <DecisionsRouteScreen />);
  await click("OneFirst");
  await click("Submit answers");
  expect(fixture.userInput).toHaveBeenCalledWith(expect.objectContaining({ environmentId: envA, input: expect.objectContaining({ threadId, requestId }) }));
});

it("rejects retained question callbacks after its advertised fields change", async () => {
  const qa = userInput();
  await mount([qa]);
  const stale = inbox();
  const replacement = userInput(envA, [{ ...question, id: "new-question", options: [] }]);
  await act(async () => {
    write([replacement]);
    stale.onSelectOption(requestId, question, "one");
    stale.onChangeCustomAnswer(requestId, "q", "Old field");
    stale.onChangeCustomAnswer(RuntimeRequestId.make("old-request"), "new-question", "Old request");
    await stale.onSubmit();
  });
  expect(fixture.userInput).not.toHaveBeenCalled();
  expect(inbox().answers).toBeNull();
  const unavailable: ReturnType<typeof userInput> = {
    ...replacement,
    request: { ...replacement.request, responseCapability: "not_resumable" },
  };
  await act(async () => write([unavailable]));
  await act(async () => {
    inbox().onChangeCustomAnswer(requestId, "new-question", "Not allowed");
    await inbox().onSubmit();
  });
  expect(fixture.userInput).not.toHaveBeenCalled();
});

it("blocks a destination without operate scope while another environment has it", async () => {
  fixture.allowed.delete(envB);
  await mount([userInput(envB)], <DecisionsRouteScreen />);
  await type(question.question, "Unauthorized");
  await click("OneFirst");
  await click("Submit answers");
  expect(fixture.userInput).not.toHaveBeenCalled();
  expect(container.textContent).toContain("This connection cannot submit answers.");
  const navigate = vi.fn();
  fixture.navigate = navigate;
  await click("Go to thread");
  expect(navigate).toHaveBeenCalledWith("Thread", b.ref);
});

it("mounts the real screen hidden without reading details, then shows a fresh corrected count", async () => {
  fixture.focused = false;
  const third = approval(envB, ThreadId.make("second"), "2026-10-03T00:00:00.000Z");
  await mount([a, b, third], <DecisionsRouteScreen />);
  expect(fixture.evaluations).toBe(0);
  expect(fixture.detailEvaluations).toBe(0);
  fixture.focused = true;
  await render(<DecisionsRouteScreen />);
  expect(container.textContent).toContain("3 decisions waiting");
  expect(fixture.activeItems).toBe(1);
  expect(fixture.activeDetails).toBe(1);
  fixture.focused = false;
  await render(<DecisionsRouteScreen />);
  expect(fixture.activeItems).toBe(0);
  expect(fixture.activeDetails).toBe(0);
});

it("uses the failed entry's scope for recovery navigation", async () => {
  write([], { errors: [{ ref: b.ref, message: "Failed B" }] });
  const navigate = vi.fn();
  fixture.navigate = navigate;
  await render(<DecisionsRouteScreen />);
  await click("Go to thread");
  expect(navigate).toHaveBeenCalledWith("Thread", b.ref);
});

function makeHandoffItem(
  environmentId = envA,
  threadId = ThreadId.make("thread"),
): Extract<DecisionItem, { kind: "handoff" }> {
  const createdAt = "2026-10-01T00:00:00.000Z";
  return {
    id: JSON.stringify(["handoff", environmentId, "handoff:1"]),
    ref: { environmentId, threadId },
    createdAt,
    routing: { routedTo: "person", threadTitle: "Deploy handoff" },
    kind: "handoff",
    handoff: {
      handoffId: TurnItemId.make("handoff:1"),
      kind: "approval",
      title: "Approve SSH trust",
      reason: "Verify remote host fingerprint",
      state: "pending",
      requestedBy: {
        threadId,
        providerInstanceId: ProviderInstanceId.make("codex"),
        path: "ssh.host_add",
      },
      target: { environmentId, path: "ssh.host_add" },
      dedupeKey: "ssh.host_add:machine",
      expiresAt: null,
      createdAt: DateTime.makeUnsafe(createdAt),
      actor: { type: "agent", threadId },
    },
  };
}

describe("InboxTabScreen", () => {
  it("renders the empty state with no badge when nothing is pending, and hides empty state while loading or with unlisted approvals", async () => {
    write([]);
    await render(<InboxTabScreen onOpenAccountMenu={noop} />);
    expect(container.textContent).toContain("Nothing needs you");
    expect(container.querySelector('[data-testid="inbox-header-badge"]')).toBeNull();

    await act(async () => write([], { loadingRefs: [a.ref], isLoading: true }));
    expect(container.textContent).toContain("Loading requests…");
    expect(container.textContent).not.toContain("Nothing needs you");

    await act(async () => {
      registry.set(fixture.summary!, { count: 1, refs: [] });
      write([], { unlistedApprovals: 1 });
    });
    expect(container.textContent).not.toContain("Nothing needs you");
    expect(container.textContent).toContain("1 older approval is not listed here");
    expect(container.querySelector('[data-testid="inbox-header-badge"]')?.textContent).toBe("1");
  });

  it("renders real DecisionDurableCard, answers with optimistic waiting state, and fails closed on dispatch error", async () => {
    const item = durable();
    const receipt = deferred();
    fixture.userInput
      .mockResolvedValueOnce(AsyncResult.failure(Cause.fail(new Error("Host rejected decision"))))
      .mockReturnValueOnce(receipt.promise);
    registry.set(fixture.summary!, { count: 1, refs: [item.ref] });
    write([item], { feedEnvironments: [envA], catalogEnvironments: [envA] });
    await render(<InboxTabScreen onOpenAccountMenu={noop} />);

    expect(container.querySelector('[data-testid="inbox-header-badge"]')?.textContent).toBe("1");
    expect(container.textContent).toContain("1 need you");
    expect(container.textContent).toContain("Which database?");

    await click("Focus");
    // Select Postgres and submit -> fail-closed on host error (never pretends answered).
    await click("Postgres");
    await click("Submit decision");
    expect(fixture.userInput).toHaveBeenCalledWith({
      environmentId: envA,
      input: { id: "decision:1", optionId: "pg", reason: "Chose Postgres." },
    });
    expect(container.textContent).toContain("Host rejected decision");
    expect(container.textContent).toContain("Which database?");
    expect(button("Submit decision").disabled).toBe(false);

    // Retry succeeds -> shows optimistic waiting state until host projection removes the item.
    await click("Submit decision");
    expect(container.textContent).toContain("Waiting for the decision to update…");
    expect(button("Waiting for the decision to update…").disabled).toBe(true);
    await act(async () => {
      receipt.finish(AsyncResult.success(undefined));
      await Promise.resolve();
    });
    expect(container.textContent).toContain("Waiting for the decision to update…");

    // Host projection removes item and drops badge count to 0 -> empty state.
    await act(async () => {
      registry.set(fixture.summary!, { count: 0, refs: [] });
      write([], { feedEnvironments: [envA], catalogEnvironments: [envA] });
    });
    expect(container.textContent).toContain("Nothing needs you");
    expect(container.querySelector('[data-testid="inbox-header-badge"]')).toBeNull();
  });

  it("renders real PendingApprovalCard for accept and decline with optimistic state and fail-closed retry", async () => {
    const acceptReceipt = deferred();
    fixture.approval
      .mockResolvedValueOnce(
        AsyncResult.failure(
          Cause.fail(
            Object.assign(new Error("offline"), {
              _tag: "Goat2ResultUnknownError",
              code: 1006,
              reason: "offline",
            }),
          ),
        ),
      )
      .mockReturnValueOnce(acceptReceipt.promise)
      .mockResolvedValueOnce(AsyncResult.success(undefined));
    registry.set(fixture.summary!, { count: 2, refs: [a.ref, b.ref] });
    write([a, b]);
    await render(<InboxTabScreen onOpenAccountMenu={noop} />);

    expect(container.querySelector('[data-testid="inbox-header-badge"]')?.textContent).toBe("2");
    expect(container.textContent).toContain("2 need you");
    await click("Focus");
    expect(container.textContent).toContain("1 of 2");

    // First attempt fails closed with connection-lost message; card stays pending and re-enables.
    await click("Allow once");
    expect(container.textContent).toContain(
      "Connection lost while sending answer. Check the thread before trying again.",
    );
    expect(button("Allow once").disabled).toBe(false);

    // Retry accept -> buttons disable and optimistic waiting indicator renders; double-tap blocked.
    await click("Allow once");
    expect(button("Allow once").disabled).toBe(true);
    expect(button("Decline").disabled).toBe(true);
    expect(container.textContent).toContain("Waiting for thread update…");
    expect(fixture.approval).toHaveBeenCalledTimes(2);
    expect(fixture.approval).toHaveBeenLastCalledWith({
      environmentId: envA,
      input: { threadId: a.ref.threadId, requestId, decision: "accept" },
    });

    await act(async () => {
      acceptReceipt.finish(AsyncResult.success(undefined));
      await Promise.resolve();
    });

    // Projection resolves item A -> badge drops to 1 and advances to item B.
    await act(async () => {
      registry.set(fixture.summary!, { count: 1, refs: [b.ref] });
      write([b]);
    });
    expect(container.querySelector('[data-testid="inbox-header-badge"]')?.textContent).toBe("1");
    expect(container.textContent).toContain("1 need you");

    // Decline item B -> dispatches decline and clears once host removes it.
    await click("Decline");
    expect(fixture.approval).toHaveBeenLastCalledWith({
      environmentId: envB,
      input: { threadId: b.ref.threadId, requestId, decision: "decline" },
    });
    await act(async () => {
      registry.set(fixture.summary!, { count: 0, refs: [] });
      write([]);
    });
    expect(container.textContent).toContain("Nothing needs you");
  });

  it("renders real PendingUserInputBody, submits answers, and retains drafts on failure", async () => {
    const qa = userInput();
    fixture.userInput
      .mockRejectedValueOnce(new Error("Dispatch failed"))
      .mockResolvedValueOnce(AsyncResult.success(undefined));
    registry.set(fixture.summary!, { count: 1, refs: [qa.ref] });
    write([qa]);
    await render(<InboxTabScreen onOpenAccountMenu={noop} />);

    await click("Focus");
    expect(container.textContent).toContain("Answer to continue");
    expect(button("Submit answers").disabled).toBe(true);

    await click("OneFirst");
    await type(question.question, "Use eu-west-1");
    expect(button("Submit answers").disabled).toBe(false);

    // Dispatch error fails closed and keeps draft for retry.
    await click("Submit answers");
    expect(container.textContent).toContain("Dispatch failed");
    const inputEl = container.querySelector<HTMLInputElement>(
      `input[aria-label="${question.question}"]`,
    );
    expect(inputEl?.value).toBe("Use eu-west-1");

    // Retry submits exact answer and waits until host removes the request.
    await click("Submit answers");
    expect(fixture.userInput).toHaveBeenLastCalledWith({
      environmentId: envA,
      input: { threadId: qa.ref.threadId, requestId, answers: { q: "Use eu-west-1" } },
    });
    expect(container.textContent).toContain("Waiting for thread update…");
  });

  it("answers Pen approval, question and resend while a same-id local request remains visible", async () => {
    const remoteId = ThreadId.make("goat2-remote:peer-1:thread");
    const local = approval();
    const remoteApproval = approval(envA, remoteId);
    const baseQuestion = userInput(envA, [question], remoteId);
    const remoteQuestion = { ...baseQuestion, id: JSON.stringify([envA, remoteId, "remote-question"]), request: { ...baseQuestion.request, requestId: RuntimeRequestId.make("remote-question") } };
    const resendQuestion: ThreadUserInputQuestion = {
      id: "goat2:resend", header: "Delivery", question: "Resend the message?",
      multiSelect: false, allowCustomAnswer: false,
      options: [{ value: "resend", label: "Resend", description: "Send again" }, { value: "dropped", label: "Drop", description: "Discard" }],
    };
    const baseResend = userInput(envA, [resendQuestion], remoteId);
    const resend = { ...baseResend, id: JSON.stringify([envA, remoteId, "resend:run"]), request: { ...baseResend.request, requestId: RuntimeRequestId.make("resend:run") } };
    registry.set(fixture.summary!, { count: 2, refs: [remoteApproval.ref, local.ref] });
    write([remoteApproval, local]);
    await render(<InboxTabScreen onOpenAccountMenu={noop} />);
    await click("Focus");
    await click("Allow once");
    expect(fixture.approval).toHaveBeenLastCalledWith({ environmentId: envA, input: { threadId: remoteId, requestId, decision: "accept" } });
    await act(async () => { write([remoteQuestion, local]); });
    await click("OneFirst");
    await click("Submit answers");
    expect(fixture.userInput).toHaveBeenLastCalledWith({ environmentId: envA, input: { threadId: remoteId, requestId: remoteQuestion.request.requestId, answers: { q: ["one"] } } });
    await act(async () => { write([resend, local]); });
    await click("ResendSend again");
    await click("Submit answers");
    expect(fixture.userInput).toHaveBeenLastCalledWith({ environmentId: envA, input: { threadId: remoteId, requestId: resend.request.requestId, answers: { "goat2:resend": "resend" } } });
    await act(async () => {
      registry.set(fixture.summary!, { count: 1, refs: [local.ref] });
      write([local]);
    });
    expect(container.textContent).toContain("1 need you");
    expect(container.textContent).not.toContain("Resend the message?");
    await click("Allow once");
    expect(fixture.approval).toHaveBeenLastCalledWith({ environmentId: envA, input: { threadId: local.ref.threadId, requestId, decision: "accept" } });
    await act(async () => { registry.set(fixture.summary!, { count: 0, refs: [] }); write([]); });
    expect(container.textContent).toContain("Nothing needs you");
  });

  it("renders HumanHandoffCard with offline status and allows skipping a paused item when one answerable item remains", async () => {
    const handoff = makeHandoffItem(envA);
    registry.set(fixture.summary!, { count: 2, refs: [handoff.ref, b.ref] });
    write([handoff, b], {
      feedEnvironments: [envB],
      catalogEnvironments: [envA, envB],
    });
    await render(<InboxTabScreen onOpenAccountMenu={noop} />);

    await click("Focus");
    const card = container.querySelector('[data-testid="human-handoff-card"]');
    expect(card).not.toBeNull();
    expect(card?.getAttribute("data-handoff-id")).toBe("handoff:1");
    expect(card?.getAttribute("data-offline")).toBe("true");
    expect(container.textContent).toContain("Checking this decision before you answer.");

    // Drop the away item from the live queue while it remains pinned as selected -> Next still reaches item B.
    await act(async () =>
      write([b], {
        feedEnvironments: [envB],
        catalogEnvironments: [envA, envB],
      }),
    );
    expect(container.textContent).toContain("Checking…");
    await click("Next");
    expect(container.textContent).toContain("Allow once");
  });

  it("mounts zero detail subscriptions while unfocused and updates badge count live", async () => {
    fixture.focused = false;
    registry.set(fixture.summary!, { count: 3, refs: [a.ref, b.ref] });
    write([a, b]);
    await render(<InboxTabScreen onOpenAccountMenu={noop} />);

    expect(container.querySelector('[data-testid="inbox-header-badge"]')?.textContent).toBe("3");
    expect(fixture.evaluations).toBe(0);
    expect(fixture.detailEvaluations).toBe(0);
    expect(fixture.activeItems).toBe(0);
    expect(fixture.activeDetails).toBe(0);

    fixture.focused = true;
    await render(<InboxTabScreen onOpenAccountMenu={noop} />);
    expect(fixture.activeItems).toBe(1);
    expect(fixture.activeDetails).toBe(1);
    expect(container.textContent).toContain("3 need you");

    fixture.focused = false;
    await render(<InboxTabScreen onOpenAccountMenu={noop} />);
    expect(fixture.activeItems).toBe(0);
    expect(fixture.activeDetails).toBe(0);
  });

  it("drops detail subscriptions when retained iOS workspace tab is inactive even while route stays focused", async () => {
    fixture.focused = true;
    registry.set(fixture.summary!, { count: 2, refs: [a.ref, b.ref] });
    write([a, b]);

    await render(
      <NativeWorkspaceTabActivityContext.Provider
        value={{ active: false, isActive: () => false }}
      >
        <InboxTabScreen onOpenAccountMenu={noop} />
      </NativeWorkspaceTabActivityContext.Provider>,
    );
    expect(container.querySelector('[data-testid="inbox-header-badge"]')?.textContent).toBe("2");
    expect(fixture.evaluations).toBe(0);
    expect(fixture.detailEvaluations).toBe(0);
    expect(fixture.activeItems).toBe(0);
    expect(fixture.activeDetails).toBe(0);

    // Visiting the Inbox tab mounts detail subscriptions.
    await render(
      <NativeWorkspaceTabActivityContext.Provider value={{ active: true, isActive: () => true }}>
        <InboxTabScreen onOpenAccountMenu={noop} />
      </NativeWorkspaceTabActivityContext.Provider>,
    );
    expect(fixture.activeItems).toBe(1);
    expect(fixture.activeDetails).toBe(1);
    expect(container.textContent).toContain("2 need you");

    // Switching away to another retained iOS tab unmounts details while keeping the header badge.
    await render(
      <NativeWorkspaceTabActivityContext.Provider
        value={{ active: false, isActive: () => false }}
      >
        <InboxTabScreen onOpenAccountMenu={noop} />
      </NativeWorkspaceTabActivityContext.Provider>,
    );
    expect(fixture.activeItems).toBe(0);
    expect(fixture.activeDetails).toBe(0);
    expect(container.querySelector('[data-testid="inbox-header-badge"]')?.textContent).toBe("2");
  });

  it("renders machine error recovery with Retry and Open thread actions", async () => {
    const navigate = vi.fn();
    fixture.navigate = navigate;
    write([], { errors: [{ ref: b.ref, message: "Machine B offline" }] });
    await render(<InboxTabScreen onOpenAccountMenu={noop} />);

    expect(container.textContent).toContain("Some machines could not be reached.");
    expect(container.textContent).toContain("Machine B offline");
    await click("Open thread");
    expect(navigate).toHaveBeenCalledWith("Thread", b.ref);
  });

  it("flushes staged grouped inline approvals for multiple rows through real useDecisionInbox when switching tabs", async () => {
    vi.useFakeTimers();
    try {
      fixture.focused = true;
      registry.set(fixture.summary!, { count: 2, refs: [a.ref, b.ref] });
      write([a, b]);

      await render(
        <NativeWorkspaceTabActivityContext.Provider value={{ active: true, isActive: () => true }}>
          <InboxTabScreen onOpenAccountMenu={noop} />
        </NativeWorkspaceTabActivityContext.Provider>,
      );

      // Expand row A and approve inline -> staged with 3.5s undo window (not yet dispatched).
      const groupA = container.querySelector('[data-testid="inbox-group-A"]');
      const rowA = groupA?.querySelector<HTMLButtonElement>("button");
      expect(rowA).not.toBeNull();
      await act(async () => rowA?.click());
      await click("Allow once");
      expect(fixture.approval).not.toHaveBeenCalled();

      // Expand row B and decline inline -> both rows staged independently.
      const groupB = container.querySelector('[data-testid="inbox-group-B"]');
      const rowB = groupB?.querySelector<HTMLButtonElement>("button");
      expect(rowB).not.toBeNull();
      await act(async () => rowB?.click());
      await click("Decline");
      expect(fixture.approval).not.toHaveBeenCalled();

      // Switch away to another iOS tab (active=false, isActive=() => false) before timers expire.
      await render(
        <NativeWorkspaceTabActivityContext.Provider
          value={{ active: false, isActive: () => false }}
        >
          <InboxTabScreen onOpenAccountMenu={noop} />
        </NativeWorkspaceTabActivityContext.Provider>,
      );

      // Both staged approvals flush immediately through real useDecisionInbox without being dropped!
      expect(fixture.approval).toHaveBeenCalledTimes(2);
      expect(fixture.approval).toHaveBeenNthCalledWith(1, {
        environmentId: envA,
        input: { threadId: a.ref.threadId, requestId, decision: "accept" },
      });
      expect(fixture.approval).toHaveBeenNthCalledWith(2, {
        environmentId: envB,
        input: { threadId: b.ref.threadId, requestId, decision: "decline" },
      });

      // Advancing timers after tab switch produces zero double-dispatch.
      await act(async () => {
        vi.advanceTimersByTime(10_000);
      });
      expect(fixture.approval).toHaveBeenCalledTimes(2);
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("ChildThreadApprovals", () => {
  it("guards double-taps synchronously and recovers fail-closed when dispatch throws or fails", async () => {
    const receipt = deferred();
    fixture.approval
      .mockReturnValueOnce(receipt.promise)
      .mockRejectedValueOnce(new Error("Child approval transport error"));

    const entry = {
      thread: a.ref,
      title: "Worker subagent",
      approval: a.request,
    };
    await render(<ChildThreadApprovals approvals={[entry]} />);

    // Double-tap while first dispatch is in-flight only sends once and shows waiting state.
    await act(async () => {
      button("Allow once").click();
      button("Allow once").click();
    });
    expect(fixture.approval).toHaveBeenCalledTimes(1);
    expect(container.textContent).toContain("Waiting for thread update…");

    await act(async () => {
      receipt.finish(AsyncResult.failure(Cause.fail(new Error("Denied by host"))));
      await Promise.resolve();
    });
    expect(container.textContent).toContain("Denied by host");
    expect(button("Allow once").disabled).toBe(false);

    // Thrown promise also clears responding lock and displays the failure message.
    await click("Decline");
    expect(container.textContent).toContain("Child approval transport error");
    expect(button("Decline").disabled).toBe(false);

    // On Success, buttons remain disabled with waiting status until projection removes the entry.
    fixture.approval.mockResolvedValueOnce(AsyncResult.success(undefined));
    await click("Allow once");
    expect(button("Allow once").disabled).toBe(true);
    expect(button("Decline").disabled).toBe(true);
    expect(container.textContent).toContain("Waiting for thread update…");
  });
});

it.each(["bot", "inbox"])("closes the same question in both views after answering via %s", async (surface) => {
  const item = userInput();
  registry.set(fixture.summary!, { count: 1, refs: [item.ref] });
  await mount([item], <>
    <section id="inbox"><InboxTabScreen onOpenAccountMenu={() => {}} /></section>
    <section id="bot"><MobileBotQuestions {...item.ref} /></section>
  </>);
  await click("Focus");
  const buttons = (label: string) => [...container.querySelectorAll<HTMLButtonElement>("button")]
    .filter((el) => el.textContent === label);
  expect(buttons("OneFirst")).toHaveLength(2);
  if (surface === "bot") {
    await act(async () => buttons("OneFirst").find((el) => el.closest("#bot"))!.click());
  } else {
    await type(question.question, "Typed reply");
  }
  await act(async () => buttons("Submit answers").find((el) => el.closest("#" + surface))!.click());
  expect(fixture.userInput).toHaveBeenCalledExactlyOnceWith({
    environmentId: envA,
    input: { threadId: item.ref.threadId, requestId, answers: { q: surface === "bot" ? ["one"] : "Typed reply" } },
  });
  await act(async () => write([]));
  expect(container.textContent).not.toContain("Choose an answer");
  expect(container.textContent).not.toContain("Submit answers");
});

it("answers a durable choice from the bot composer", async () => {
  const item = durable();
  write([item], { feedEnvironments: [envA] });
  await render(<MobileBotQuestions {...item.ref} />);
  await click("Postgres");
  await click("Submit decision");
  expect(fixture.userInput).toHaveBeenCalledExactlyOnceWith({
    environmentId: envA, input: { id: "decision:1", optionId: "pg", reason: "Chose Postgres." },
  });
  await act(async () => write([], { feedEnvironments: [envA] }));
  expect(container.textContent).not.toContain("Which database?");
});

it("keeps a typed bot answer on failure and locks a retry until the live close", async () => {
  const item = userInput();
  await mount([item], <MobileBotQuestions {...item.ref} />);
  fixture.userInput.mockRejectedValueOnce(new Error("Connection lost"));
  await type(question.question, "Keep it on one line");
  await click("Submit answers");
  expect(container.textContent).toContain("Connection lost");
  const submit = button("Submit answers");
  await act(async () => { submit.click(); submit.click(); });
  expect(fixture.userInput).toHaveBeenCalledTimes(2);
  expect(fixture.userInput).toHaveBeenLastCalledWith({
    environmentId: envA,
    input: { threadId: item.ref.threadId, requestId, answers: { q: "Keep it on one line" } },
  });
  await act(async () => write([]));
  expect(container.textContent).not.toContain("Choose an answer");
});
