// @vitest-environment jsdom
import type { GoatBotRow } from "@goat2/client-runtime/goatBot";
import { EnvironmentId } from "@goat2/contracts";
import { act, forwardRef, useImperativeHandle, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

import type { RowBatch } from "../../../modules/goat-thread-feed/src/contract.ts";
import { applyRowBatch, emptyFeedState, type FeedState } from "../../../modules/goat-thread-feed/src/reducer.ts";
import defaultThemeVariables from "../../../generated-uniwind-default-theme-variables.json";
import type { GoatBotChatItem } from "./GoatBotUnreadMarker";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

/** The native feed, faked: it keeps the rows by the module's reference reducer and answers like the native view. */
const feed = vi.hoisted(() => ({
  props: null as null | Record<string, unknown>,
  state: null as unknown,
  batches: [] as unknown[],
  refuse: false,
}));
const calls = vi.hoisted(() => ({
  navigate: vi.fn(),
  alert: vi.fn(),
  openFile: vi.fn(async () => {}),
  openExternal: vi.fn(async () => true),
  copy: vi.fn(async () => true),
}));
const live = vi.hoisted(() => ({ text: new Map<string, string>() }));

vi.mock("../../../modules/goat-thread-feed/src/GoatThreadFeedView.tsx", async () => {
  const { applyRowBatch: apply, emptyFeedState: empty } = await import("../../../modules/goat-thread-feed/src/reducer.ts");
  return {
    GoatThreadFeedView: forwardRef(function FakeFeed(props: Record<string, unknown>, ref) {
      feed.props = props;
      useImperativeHandle(ref, () => ({
        applyRowBatch: async (batch: RowBatch) => {
          feed.batches.push(batch);
          const current = (feed.state ?? empty()) as FeedState;
          if (feed.refuse) return { accepted: false, revision: current.revision, reason: "invalid", opIndex: 0 };
          const { state, result } = apply(current, batch);
          feed.state = state;
          return result;
        },
        scrollToBottom: async () => {},
        evaluateInWebView: async () => false,
      }));
      return <div data-testid="native-feed" />;
    }),
  };
});
vi.mock("react-native", () => ({
  Alert: { alert: calls.alert },
  Platform: { OS: "ios" },
  View: ({ children, testID }: { children?: ReactNode; testID?: string }) => <div data-testid={testID}>{children}</div>,
}));
vi.mock("@react-navigation/native", () => ({ useNavigation: () => ({ navigate: calls.navigate }) }));
vi.mock("../../i18n/safeGT", () => ({ useSafeGT: () => (text: string) => text }));
vi.mock("../../state/workspace", () => ({
  useWorkspaceState: () => ({ environments: [{ environmentId: "env-1", environmentLabel: "mac-studio" }] }),
}));
vi.mock("../../state/atom-registry", () => ({ appAtomRegistry: { get: () => [] } }));
vi.mock("../../state/threads", () => ({ environmentThreadShells: { threadRefsAtom: {} } }));
vi.mock("../../lib/openExternalUrl", () => ({ tryOpenExternalUrl: calls.openExternal }));
vi.mock("../../lib/copyTextWithHaptic", () => ({ tryCopyTextWithHaptic: calls.copy }));
vi.mock("./goatBotFileLinks", () => ({ openGoatBotFileLink: calls.openFile }));
vi.mock("./useGoatBotReplyText", () => ({
  useGoatBotReplyText: (_env: unknown, _thread: unknown, _source: unknown, itemId: string) => live.text.get(itemId) ?? null,
}));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({
    themeVariables: (defaultThemeVariables as Record<string, Record<string, string>>).light,
    appearance: { baseFontSize: 16 },
  }),
}));
vi.mock("./GoatBotMessageParts", () => ({
  goatBotTime: () => "12:00",
  GoatBotQuestionCard: (props: { row: { options: string[] }; onPick: (answer: string) => void }) => (
    <div data-testid="question">
      {props.row.options.map((option) => (
        <button key={option} onClick={() => props.onPick(option)}>
          {option}
        </button>
      ))}
    </div>
  ),
  GoatBotPersonCaption: (props: { row: { delivery: { clientKey: string } }; onRetry: (key: string) => void }) => (
    <button data-testid="retry" onClick={() => props.onRetry(props.row.delivery.clientKey)}>
      Retry
    </button>
  ),
}));

import { GoatBotNativeFeed, type GoatBotNativeFeedProps } from "./GoatBotNativeFeed";

const at = "2026-12-12T03:00:00.000Z";
const group = { firstInGroup: true, groupPosition: "single" } as const;
const bot = (id: string, text: string, extra: Record<string, unknown> = {}) =>
  ({ kind: "bot", id, text, createdAt: at, tone: "reply", proactive: false, replyTo: null, options: [], ...group, ...extra }) as GoatBotRow;
const user = (id: string, text: string, extra: Record<string, unknown> = {}) =>
  ({ kind: "user", id, sendKey: null, requestKey: null, text, createdAt: at, delivery: { state: "sent" }, showReceipt: false, ...group, ...extra }) as GoatBotRow;
const proposalEvent = {
  kind: "event",
  id: "e1",
  text: "Proposal",
  createdAt: at,
  ...group,
  botProposal: {
    proposalId: "a".repeat(64),
    expiresAt: "2099-01-01T00:00:00.000Z",
    status: "pending",
    fields: { name: "Scout", avatar: "🦊", purpose: "", why: "Because", instructions: "" },
  },
} as unknown as GoatBotRow;
const artifact = { kind: "artifact", id: "a1", createdAt: at, artifact: { artifactId: "art_1", title: "Report", version: 2 }, ...group } as GoatBotRow;

let root: ReturnType<typeof createRoot> | null = null;
const container = () => document.body;

function props(items: ReadonlyArray<GoatBotChatItem>, extra: Partial<GoatBotNativeFeedProps> = {}): GoatBotNativeFeedProps {
  return {
    fallback: <div data-testid="rn-feed" />,
    handleRef: sharedRef,
    items,
    environmentId: EnvironmentId.make("env-1"),
    threadId: "thr_bot",
    streaming: new Set(),
    streamingSources: new Map(),
    captions: new Map(),
    botName: "GOAT Bot",
    canSend: true,
    onAnswer: answer,
    onRetry: retry,
    onSelectThread: vi.fn(),
    onOpenEvent: () => undefined,
    resolveProposal: resolve,
    onShownChange: shown,
    onPinnedChange: pinned,
    header: null,
    footer: null,
    ...extra,
  };
}
const sharedRef = { current: null };
const answer = vi.fn(() => true);
const retry = vi.fn();
const resolve = vi.fn(async (): Promise<string | null> => null);
const shown = vi.fn();
const pinned = vi.fn();

async function show(next: GoatBotNativeFeedProps) {
  root ??= createRoot(container().appendChild(document.createElement("div")));
  await act(async () => root!.render(<GoatBotNativeFeed {...next} />));
  // Let queued batches reach the fake view.
  await act(async () => {
    for (let i = 0; i < 5; i += 1) await Promise.resolve();
  });
}
const byTestId = (id: string) => container().querySelector('[data-testid="' + id + '"]');
const rows = () => ((feed.state as FeedState | null) ?? emptyFeedState()).rows;
const nativeEvent = (name: string, payload: object) =>
  act(async () => (feed.props![name] as (event: { nativeEvent: object }) => void)({ nativeEvent: payload }));

beforeEach(() => {
  vi.stubGlobal("expo", { getViewConfig: (name: string) => (name === "GoatThreadFeed" ? {} : null) });
});
afterEach(async () => {
  await act(async () => root?.unmount());
  root = null;
  document.body.innerHTML = "";
  feed.props = null;
  feed.state = null;
  feed.batches = [];
  feed.refuse = false;
  live.text.clear();
  vi.unstubAllGlobals();
  vi.clearAllMocks();
});

it("keeps the RN feed when the native view is not linked into the build", async () => {
  vi.stubGlobal("expo", undefined);
  await show(props([user("u1", "hi"), bot("b1", "hello")]));
  expect(byTestId("rn-feed")).not.toBeNull();
  expect(byTestId("native-feed")).toBeNull();
  expect(feed.batches).toEqual([]);
  expect(shown).toHaveBeenLastCalledWith(false);
});

it("shows the chat natively and streams a reply as text appends only", async () => {
  const items = [user("u1", "Write a haiku"), bot("b9", "", { renderKey: "run-reply:r:0" })];
  const streamingProps = { streaming: new Set(["b9"]), streamingSources: new Map([["b9", "thr_session"]]) };
  live.text.set("b9", "Old");
  await show(props(items, streamingProps));
  expect(byTestId("native-feed")).not.toBeNull();
  expect(byTestId("rn-feed")).toBeNull();
  expect(shown).toHaveBeenLastCalledWith(true);
  for (const text of ["Old pond", "Old pond, a frog", "Old pond, a frog jumps in"]) {
    live.text.set("b9", text);
    await show(props(items, streamingProps));
  }
  const ops = (feed.batches as RowBatch[]).flatMap((batch) => batch.ops);
  expect(ops.filter((op) => op.op === "resetWindow")).toHaveLength(1);
  expect(ops.slice(1).every((op) => op.op === "appendText")).toBe(true);
  expect(rows().at(-1)).toMatchObject({ id: "run-reply:r:0", text: { value: "Old pond, a frog jumps in" }, streaming: true });
});

it("routes artifact, proposal, link and scroll events like the RN rows", async () => {
  await show(props([bot("b1", "See [app](/repo/app.ts)"), artifact, proposalEvent]));
  await nativeEvent("onOpenArtifact", { rowId: "a1", artifactId: "art_forged" });
  expect(calls.navigate).toHaveBeenCalledWith("ArtifactViewer", {
    environmentId: "env-1",
    machineLabel: "mac-studio",
    artifactId: "art_1",
    version: 2,
  });
  await nativeEvent("onOpenFileLink", { rowId: "b1", path: "/repo/app.ts" });
  expect(calls.openFile).toHaveBeenCalledWith(expect.objectContaining({ kind: "file", path: "/repo/app.ts", threadId: "thr_bot" }));
  await nativeEvent("onScrollPositionChange", { pinned: false, nearBottom: false });
  expect(pinned).toHaveBeenCalledWith(false);
  await nativeEvent("onApprovalDecision", { rowId: "e1", requestId: "x", decision: "accept" });
  await show(props([bot("b1", "See [app](/repo/app.ts)"), artifact, proposalEvent]));
  expect(resolve).toHaveBeenCalledWith({ proposalId: "a".repeat(64), accept: true });
  expect(rows().find((row) => row.id === "e1")).toMatchObject({ resolved: true });
});

it("reopens a proposal whose decision failed, with the RN card's alert", async () => {
  resolve.mockResolvedValueOnce("Proposal review is unavailable.");
  await show(props([proposalEvent]));
  await nativeEvent("onApprovalDecision", { rowId: "e1", requestId: "x", decision: "decline" });
  await show(props([proposalEvent]));
  expect(resolve).toHaveBeenCalledWith({ proposalId: "a".repeat(64), accept: false });
  expect(calls.alert).toHaveBeenCalledWith("Couldn't resolve proposal", "Proposal review is unavailable.");
  expect(rows().find((row) => row.id === "e1")).not.toHaveProperty("resolved");
});

it("docks an open question's answers and a failed send's Retry under the native list", async () => {
  await show(props([user("u1", "lost", { delivery: { state: "failed", clientKey: "k1" } }), bot("b1", "Which one?", { options: ["A", "B"] })]));
  expect(byTestId("native-feed")).not.toBeNull();
  await act(async () => (container().querySelector('[data-testid="question"] button') as HTMLButtonElement).click());
  expect(answer).toHaveBeenCalledWith("A", undefined, undefined);
  await act(async () => (byTestId("retry") as HTMLButtonElement).click());
  expect(retry).toHaveBeenCalledWith("k1");
});

it("goes back to the RN feed for good when a row only RN draws arrives", async () => {
  const chat = [user("u1", "numbers?")];
  await show(props(chat));
  expect(byTestId("native-feed")).not.toBeNull();
  await show(props([...chat, bot("b1", "| a | b |\n| - | - |\n| 1 | 2 |")]));
  expect(byTestId("rn-feed")).not.toBeNull();
  expect(shown).toHaveBeenLastCalledWith(false);
  await show(props(chat));
  expect(byTestId("rn-feed")).not.toBeNull();
});

it("goes back to the RN feed when the native view keeps refusing whole windows", async () => {
  feed.refuse = true;
  await show(props([user("u1", "hi")]));
  await show(props([user("u1", "hi"), bot("b1", "there")]));
  expect(byTestId("rn-feed")).not.toBeNull();
  expect((feed.batches as RowBatch[]).every((batch) => batch.ops[0]!.op === "resetWindow")).toBe(true);
});

it("waits for the first rows before choosing, showing the RN empty state meanwhile", async () => {
  await show(props([]));
  expect(byTestId("rn-feed")).not.toBeNull();
  await show(props([user("u1", "hi")]));
  expect(byTestId("native-feed")).not.toBeNull();
});
