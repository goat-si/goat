// @vitest-environment jsdom
import type { GoatBotRow } from "@goat2/client-runtime/goatBot";
import { EnvironmentId } from "@goat2/contracts";
import { Activity, act, Profiler, forwardRef, StrictMode, useImperativeHandle, type ReactNode } from "react";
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
  ack: null as Promise<void> | null,
  measure: null as null | ((event: unknown) => void),
  prepare: vi.fn(async (): Promise<{ rowId: string; top: number } | null> => ({ rowId: "b1", top: 21 })),
  refuse: false,
  /** Calls that throw, as applyRowBatch does before the native view is attached. */
  throwsLeft: 0,
  /** Calls that apply the batch and then throw (the answer is lost on the way back). */
  throwAfterApplyLeft: 0,
  /** Calls the view never answers. */
  hangLeft: 0,
  /** Simulates ERR_FEED_BACKEND_UNAVAILABLE rejection from native applyRowBatch. */
  backendUnavailable: false,
  applyCalls: 0,
}));
const calls = vi.hoisted(() => ({
  navigate: vi.fn(),
  alert: vi.fn(),
  openFile: vi.fn(async () => {}),
  openExternal: vi.fn(async () => true),
  copy: vi.fn(async () => true),
  viewable: vi.fn(),
  backgroundTap: vi.fn(),
}));
const live = vi.hoisted(() => ({ listeners: new Set<() => void>(), text: new Map<string, string>() }));

vi.mock("../../../modules/goat-thread-feed/src/GoatThreadFeedView.tsx", async () => {
  const { applyRowBatch: apply, emptyFeedState: empty } = await import("../../../modules/goat-thread-feed/src/reducer.ts");
  return {
    GoatThreadFeedView: forwardRef(function FakeFeed(props: Record<string, unknown>, ref) {
      feed.props = props;
      useImperativeHandle(ref, () => ({
        prepareForHistory: feed.prepare,
        applyRowBatch: async (batch: RowBatch) => {
          feed.applyCalls += 1;
          if (feed.backendUnavailable) {
            const err = Object.assign(new Error("GoatThreadFeed reduce failed: unavailable"), {
              code: "ERR_FEED_BACKEND_UNAVAILABLE",
            });
            throw err;
          }
          if (feed.hangLeft > 0) {
            feed.hangLeft -= 1;
            return new Promise(() => {});
          }
          if (feed.throwsLeft > 0) {
            feed.throwsLeft -= 1;
            throw new Error("GoatThreadFeed is not mounted");
          }
          if (feed.ack) await feed.ack;
          feed.batches.push(batch);
          const current = (feed.state ?? empty()) as FeedState;
          if (feed.refuse) return { accepted: false, revision: current.revision, reason: "invalid", opIndex: 0 };
          const { state, result } = apply(current, batch);
          feed.state = state;
          if (feed.throwAfterApplyLeft > 0) {
            feed.throwAfterApplyLeft -= 1;
            throw new Error("lost answer");
          }
          return result;
        },
        scrollToBottom: async () => {},
        evaluateInWebView: async () => false,
      }), []);
      return <div data-testid="native-feed" />;
    }),
  };
});
vi.mock("@react-navigation/native", () => ({ useNavigation: () => ({ navigate: calls.navigate }) }));
const i18n = vi.hoisted(() => ({ table: new Map<string, string>() }));
vi.mock("../../i18n/safeGT", () => ({ useSafeGT: () => (text: string) => i18n.table.get(text) ?? text }));
vi.mock("../../state/workspace", () => ({
  useWorkspaceState: () => ({ environments: [{ environmentId: "env-1", environmentLabel: "mac-studio" }] }),
}));
vi.mock("../../state/atom-registry", () => ({ appAtomRegistry: { get: () => [] } }));
vi.mock("../../state/threads", () => ({ environmentThreadShells: { threadRefsAtom: {} } }));
vi.mock("../../lib/openExternalUrl", () => ({ tryOpenExternalUrl: calls.openExternal }));
vi.mock("../../lib/copyTextWithHaptic", () => ({ tryCopyTextWithHaptic: calls.copy }));
vi.mock("./goatBotFileLinks", () => ({ openGoatBotFileLink: calls.openFile }));
vi.mock("./useGoatBotReplyText", async () => {
  const { useSyncExternalStore } = await import("react");
  return {
    useGoatBotReplyText: (_env: unknown, _thread: unknown, _source: unknown, itemId: string) =>
      useSyncExternalStore((notify) => {
        live.listeners.add(notify);
        return () => { live.listeners.delete(notify); };
      }, () => live.text.get(itemId) ?? null),
  };
});
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({
    themeVariables: (defaultThemeVariables as Record<string, Record<string, string>>).light,
    appearance: { baseFontSize: 16 },
    mathRenderingEnabled: false,
  }),
}));
vi.mock("./GoatBotMessageParts", () => ({ goatBotTime: () => "12:00" }));
vi.mock("react-native", () => ({
  Alert: { alert: calls.alert },
  Platform: { OS: "ios" },
  View: ({ children, testID, onLayout, accessibilityElementsHidden }: {
    children?: ReactNode; testID?: string; onLayout?: (event: unknown) => void; accessibilityElementsHidden?: boolean;
  }) => {
    if (onLayout) feed.measure = onLayout;
    return <div data-testid={testID} aria-hidden={accessibilityElementsHidden}>{children}</div>;
  },
  ScrollView: ({ children, testID }: { children?: ReactNode; testID?: string }) => <div data-testid={testID}>{children}</div>,
}));

vi.mock("../../components/ui/AppActivityIndicator", () => ({ AppActivityIndicator: () => null }));
vi.mock("./goatBotReplyParts", { spy: true });
import { splitGoatBotReply } from "./goatBotReplyParts";
import { goatBotChatRows } from "./goatBotChatRows";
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
    fallback: () => <div data-testid="rn-feed" />,
    handleRef: sharedRef,
    contentInsetTop: 118,
    items,
    environmentId: EnvironmentId.make("env-1"),
    threadId: "thr_bot",
    streaming: new Set(),
    streamingSources: new Map(),
    captions: new Map(),
    renderDocked: (item) => <div data-testid={"docked-" + item.id}>{item.kind === "bot" ? item.text : ""}</div>,
    onSelectThread: vi.fn(),
    onOpenEvent: () => undefined,
    resolveProposal: resolve,
    released: false,
    onShownChange: shown,
    onPinnedChange: pinned,
    canPage: true,
    renderEarlier: (load) => <button onClick={load}>Earlier</button>,
    footer: null,
    ...extra,
  };
}
const sharedRef = { current: null };
const resolve = vi.fn(async (): Promise<string | null> => null);
const shown = vi.fn();
const pinned = vi.fn();

const commits = vi.fn();
async function show(next: GoatBotNativeFeedProps) {
  root ??= createRoot(container().appendChild(document.createElement("div")));
  await act(async () => {
    live.listeners.forEach((notify) => notify());
    root!.render(<Profiler id="bot" onRender={commits}><GoatBotNativeFeed {...next} /></Profiler>);
  });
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
  feed.ack = null;
  feed.measure = null;
  feed.batches = [];
  feed.refuse = false;
  feed.throwsLeft = 0;
  feed.throwAfterApplyLeft = 0;
  feed.hangLeft = 0;
  feed.backendUnavailable = false;
  feed.applyCalls = 0;
  live.text.clear();
  i18n.table = new Map();
  vi.useRealTimers();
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

it("carries the math opt-out in the theme and only appends the closing delimiter", async () => {
  const items = [bot("b9", "")];
  const streaming = { streaming: new Set(["b9"]), streamingSources: new Map([["b9", "thr_session"]]) };
  live.text.set("b9", "$1/B");
  await show(props(items, streaming));
  live.text.set("b9", "$1/B$");
  await show(props(items, streaming));
  expect(feed.props?.theme).toMatchObject({ mathRenderingEnabled: false });
  expect(feed.batches.at(-1)).toMatchObject({ ops: [{ op: "appendText", text: "$" }] });
  expect(rows().at(-1)).toMatchObject({ text: { value: "$1/B$" } });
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
  expect(feed.props?.contentInsetTop).toBe(118);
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

it("draws open questions and failed sends with their own RN rows under the native list, not in it", async () => {
  await show(props([user("u0", "hi"), user("u1", "lost", { delivery: { state: "failed", clientKey: "k1" } }), bot("b1", "Which one?", { options: ["A", "B"] })]));
  expect(byTestId("native-feed")).not.toBeNull();
  const dock = byTestId("goat-bot-native-dock")!;
  expect(dock.querySelector('[data-testid="docked-u1"]')).not.toBeNull();
  expect(dock.querySelector('[data-testid="docked-b1"]')!.textContent).toBe("Which one?");
  expect(rows().map((row) => row.id)).toEqual(["u0"]);
});

it("goes back to the RN list for good when the screen releases it", async () => {
  await show(props([user("u1", "hi")]));
  expect(byTestId("native-feed")).not.toBeNull();
  await show(props([user("u1", "hi")], { released: true }));
  expect(byTestId("rn-feed")).not.toBeNull();
  expect(shown).toHaveBeenLastCalledWith(false);
  await show(props([user("u1", "hi")]));
  expect(byTestId("rn-feed")).not.toBeNull();
});

it("opens a chat an alert asked for on the RN list", async () => {
  await show(props([user("u1", "hi")], { released: true }));
  expect(byTestId("rn-feed")).not.toBeNull();
  expect(feed.batches).toEqual([]);
});

it("takes one decision per proposal, however fast the taps", async () => {
  let finish: (value: string | null) => void = () => {};
  resolve.mockImplementationOnce(() => new Promise((done) => (finish = done)));
  await show(props([proposalEvent]));
  await act(async () => {
    const decide = feed.props!.onApprovalDecision as (event: { nativeEvent: object }) => void;
    decide({ nativeEvent: { rowId: "e1", requestId: "x", decision: "accept" } });
    decide({ nativeEvent: { rowId: "e1", requestId: "x", decision: "decline" } });
  });
  await act(async () => finish(null));
  expect(resolve).toHaveBeenCalledTimes(1);
  expect(resolve).toHaveBeenCalledWith({ proposalId: "a".repeat(64), accept: true });
});

it("takes no decision on a card that expired after it was drawn", async () => {
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(new Date("2026-12-12T03:00:00.000Z"));
  const soon = { ...proposalEvent, botProposal: { ...(proposalEvent as { botProposal: object }).botProposal, expiresAt: "2026-12-12T03:00:01.000Z" } } as unknown as GoatBotRow;
  await show(props([soon]));
  expect(rows().find((row) => row.id === "e1")).not.toHaveProperty("resolved");
  vi.setSystemTime(new Date("2026-12-12T03:00:02.000Z"));
  await nativeEvent("onApprovalDecision", { rowId: "e1", requestId: "x", decision: "accept" });
  expect(resolve).not.toHaveBeenCalled();
});

it("reopens a proposal whose decision threw", async () => {
  resolve.mockRejectedValueOnce(new Error("offline"));
  await show(props([proposalEvent]));
  await nativeEvent("onApprovalDecision", { rowId: "e1", requestId: "x", decision: "accept" });
  await show(props([proposalEvent]));
  expect(calls.alert).toHaveBeenCalledWith("Couldn't resolve proposal", "offline");
  expect(rows().find((row) => row.id === "e1")).not.toHaveProperty("resolved");
});

it("shows the committed reply once its stream ends, never the old live text", async () => {
  const streamingRow = bot("b9", "", { renderKey: "run-reply:r:0" });
  live.text.set("b9", "Almost do");
  await show(props([streamingRow], { streaming: new Set(["b9"]), streamingSources: new Map([["b9", "thr_session"]]) }));
  expect(rows()[0]).toMatchObject({ text: { value: "Almost do" } });
  const sent = feed.batches.length;
  // The run ends: the committed bubble takes the reply's key and the source is gone, in one render.
  await show(props([bot("user-notified:3", "Almost done, here it is.", { renderKey: "run-reply:r:0" })]));
  expect(rows()).toHaveLength(1);
  expect(rows()[0]).toMatchObject({ id: "run-reply:r:0", text: { value: "Almost done, here it is." } });
  expect(rows()[0]).not.toHaveProperty("streaming");
  const ops = (feed.batches as RowBatch[]).slice(sent).flatMap((batch) => batch.ops.map((op) => op.op));
  expect(ops).toEqual(["updateItem", "appendText"]);
});

it("settles a view that applied a batch but lost its answer", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  await show(props([user("u1", "hi")]));
  feed.throwAfterApplyLeft = 1;
  await show(props([user("u1", "hi"), bot("b1", "there")]));
  await act(async () => {
    await vi.advanceTimersByTimeAsync(100);
  });
  await show(props([user("u1", "hi"), bot("b1", "there"), bot("b2", "again")]));
  expect(rows().map((row) => row.id)).toEqual(["u1", "b1", "b2"]);
  expect(byTestId("native-feed")).not.toBeNull();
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
  expect(byTestId("rn-feed")).not.toBeNull();
  expect(shown).toHaveBeenLastCalledWith(false);
  // Exactly two whole windows (GOAT_BOT_NATIVE_REFUSAL_LIMIT), then nothing more is sent.
  expect((feed.batches as RowBatch[]).map((batch) => batch.ops[0]!.op)).toEqual(["resetWindow", "resetWindow"]);
  await show(props([user("u1", "hi"), bot("b1", "there")]));
  expect(feed.batches).toHaveLength(2);
});

it("shows the RN empty state while a native chat is empty, and its rows again after", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  await show(props([user("u1", "hi")]));
  expect(byTestId("native-feed")).not.toBeNull();
  await show(props([]));
  expect(byTestId("rn-feed")).not.toBeNull();
  expect(shown).toHaveBeenLastCalledWith(false);
  // The native view went away with its rows; the next one starts empty at revision 0.
  feed.state = null;
  // Empty for a while: nothing is sent to a view that is not there, so nothing gives up.
  await act(async () => {
    await vi.advanceTimersByTimeAsync(2_000);
  });
  await show(props([user("u2", "fresh start")]));
  await act(async () => {
    await vi.advanceTimersByTimeAsync(50);
  });
  expect(byTestId("native-feed")).not.toBeNull();
  expect(rows().map((row) => row.id)).toEqual(["u2"]);
});

it("waits for the first rows before choosing, showing the RN empty state meanwhile", async () => {
  await show(props([]));
  expect(byTestId("rn-feed")).not.toBeNull();
  await show(props([user("u1", "hi")]));
  expect(byTestId("native-feed")).not.toBeNull();
});

it("resends to a view that was not attached yet, though the chat sends nothing new", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  feed.throwsLeft = 2;
  await show(props([user("u1", "hi"), bot("b1", "there")]));
  expect(rows()).toEqual([]);
  await act(async () => {
    await vi.advanceTimersByTimeAsync(100);
  });
  expect(rows().map((row) => row.id)).toEqual(["u1", "b1"]);
  expect(feed.batches).toHaveLength(1);
  expect((feed.batches[0] as RowBatch).ops[0]!.op).toBe("resetWindow");
});

it("keeps a chat that opens with a New line on the RN feed, whose list marks it seen", async () => {
  await show(props([user("u1", "hi"), { kind: "unread", id: "unread-divider", count: 1 }, bot("b1", "news")]));
  expect(byTestId("rn-feed")).not.toBeNull();
  expect(feed.batches).toEqual([]);
});

it("still sends after StrictMode runs the effects twice", async () => {
  root ??= createRoot(container().appendChild(document.createElement("div")));
  await act(async () =>
    root!.render(
      <StrictMode>
        <GoatBotNativeFeed {...props([user("u1", "hi"), bot("b1", "there")])} />
      </StrictMode>,
    ),
  );
  await act(async () => {
    for (let i = 0; i < 5; i += 1) await Promise.resolve();
  });
  expect(byTestId("native-feed")).not.toBeNull();
  expect(rows().map((row) => row.id)).toEqual(["u1", "b1"]);
});

it("resends when the view never answers a batch", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  feed.hangLeft = 1;
  await show(props([user("u1", "hi")]));
  expect(rows()).toEqual([]);
  await act(async () => {
    await vi.advanceTimersByTimeAsync(5_100);
  });
  expect(rows().map((row) => row.id)).toEqual(["u1"]);
});

it("leaves the stable history alone while a single reply streams and releases on rich text", async () => {
  let reads = 0;
  const past = { ...bot("past", "Earlier reply"), get id() { reads += 1; return "past"; } };
  const items = [past, user("u", "Go"), bot("tail", "", { renderKey: "reply:0" })];
  const frame = props(items, {
    streaming: new Set(["tail"]),
    streamingSources: new Map([["tail", "source"]]),
  });
  live.text.set("tail", "One");
  await show(frame);
  expect(rows().at(-1)?.text?.value).toBe("One");
  reads = 0;
  live.text.set("tail", "One more");
  await show(frame);
  expect(rows().at(-1)).toMatchObject({ id: "reply:0", text: { value: "One more" } });
  expect(reads).toBe(0);
  const relabeled = { ...frame, captions: new Map([["tail", "Model B"], ["past", "Model A"]]) };
  await show(relabeled);
  expect(rows()[0]).toMatchObject({ model: "Model A" });
  expect(rows().at(-1)).toMatchObject({ model: "Model B" });
  live.text.set("tail", "| A | B |\n| --- | --- |\n| 1 | 2 |");
  await show(relabeled);
  expect(byTestId("rn-feed")).not.toBeNull();
});

it("checks only new text for rich content across streaming and task updates", async () => {
  const history = Array.from({ length: 110 }, (_, i) => [
    user("u" + i, "Question " + i), bot("b" + i, "Completed **reply** " + i),
  ]).flat();
  const active = bot("tail", "");
  const streaming = { streaming: new Set(["tail"]), streamingSources: new Map([["tail", "source"]]) };
  const project = (i: number) => goatBotChatRows([
    ...history, { ...active, kind: "task", id: "work-" + i } as GoatBotRow, active,
  ], (row) => row.kind === "task");
  const oldParses = () => vi.mocked(splitGoatBotReply).mock.calls.filter(([text]) => text.startsWith("Completed")).length;
  await show(props(project(0), streaming));
  expect(oldParses()).toBeGreaterThanOrEqual(110);
  vi.mocked(splitGoatBotReply).mockClear();
  commits.mockClear();
  for (let i = 1; i <= 15; i++) {
    live.text.set("tail", "x".repeat(i));
    await show(props(project(i), streaming));
  }
  expect(rows().at(-1)?.text?.value).toBe("x".repeat(15));
  expect(commits.mock.calls.length).toBeGreaterThanOrEqual(15);
  expect(feed.batches).toHaveLength(16);
  expect(oldParses()).toBe(0);
  live.text.set("tail", "| A | B |\n| --- | --- |\n| 1 | 2 |");
  await show(props(project(16), streaming));
  expect(byTestId("rn-feed")).not.toBeNull();
});

it("does no row work when a long chat renders again with nothing its rows read", async () => {
  let reads = 0;
  const watched = { ...bot("past", "Earlier reply"), get id() { reads += 1; return "past"; } };
  const earlier = Array.from({ length: 1500 }, (_, i) => [user("u" + i, "Question " + i), bot("b" + i, "Done " + i)]).flat();
  const onOpenEvent = () => undefined;
  const streaming = new Set(["tail"]);
  const idle = new Set<string>();
  const captions = new Map<string, string>();
  // As GoatBotScreen renders it: a new paging object, source map and inline callbacks each time, same contents.
  const frame = (items: ReadonlyArray<GoatBotChatItem>, live: boolean) => props(items, {
    onOpenEvent,
    captions,
    history: { hasMoreHistory: true, loading: false, error: null, cursor: "c1", onLoadEarlier: vi.fn(), onLoadThrough: vi.fn(async () => true) },
    streaming: live ? streaming : idle,
    streamingSources: live ? new Map([["tail", "source"]]) : new Map(),
  });
  const tailParses = () => vi.mocked(splitGoatBotReply).mock.calls.filter(([text]) => text.startsWith("Tail |")).length;

  const items = [watched, ...earlier, bot("tail", "")];
  live.text.set("tail", "Tail | one");
  await show(frame(items, true));
  expect(rows()).toHaveLength(items.length);
  const sent = feed.batches.length;
  vi.mocked(splitGoatBotReply).mockClear();
  commits.mockClear();
  reads = 0;
  for (let i = 0; i < 3; i += 1) await show(frame(items, true));
  expect(commits.mock.calls.length).toBeGreaterThanOrEqual(3);
  expect(tailParses()).toBe(0);
  expect(reads).toBe(0);
  expect(feed.batches).toHaveLength(sent);

  live.text.set("tail", "Tail | one two");
  await show(frame(items, true));
  expect(tailParses()).toBe(1);
  expect(feed.batches.slice(sent).flatMap((batch) => (batch as RowBatch).ops)).toEqual([
    { op: "appendText", id: "tail", lane: "text", offset: "Tail | one".length, text: " two", base: 0 },
  ]);

  const done = [watched, ...earlier, bot("tail", "Tail | one two")];
  await show(frame(done, false));
  expect(rows().at(-1)).toMatchObject({ id: "tail", text: { value: "Tail | one two" } });
  expect(rows().at(-1)).not.toHaveProperty("streaming");
  const settled = feed.batches.length;
  reads = 0;
  for (let i = 0; i < 3; i += 1) await show(frame(done, false));
  expect(reads).toBe(0);
  expect(feed.batches).toHaveLength(settled);
  expect(byTestId("native-feed")).not.toBeNull();
});

it("redraws kept rows in a new language without remapping them again on the next token", async () => {
  const items = [
    user("u", "Hello"),
    { kind: "event", id: "session_cleared:1", text: "cleared", createdAt: at, ...group } as GoatBotRow,
    { kind: "artifact", id: "a1", createdAt: at, artifact: { artifactId: "art_1", title: null, version: 1 }, ...group } as GoatBotRow,
    bot("tail", ""),
  ];
  const onOpenEvent = () => undefined;
  const captions = new Map<string, string>();
  const streaming = new Set(["tail"]);
  const frame = () => props(items, { onOpenEvent, captions, streaming, streamingSources: new Map([["tail", "source"]]) });
  live.text.set("tail", "Hi");
  await show(frame());
  expect(rows().slice(1, 3)).toMatchObject([{ label: "Context cleared" }, { title: "Artifact" }]);
  i18n.table = new Map([["Context cleared", "컨텍스트 지움"], ["Artifact", "결과물"]]);
  await show(frame());
  expect(rows().slice(1, 3)).toMatchObject([{ label: "컨텍스트 지움" }, { title: "결과물" }]);
  const sent = feed.batches.length;
  live.text.set("tail", "Hi there");
  await show(frame());
  expect(feed.batches.slice(sent).flatMap((batch) => (batch as RowBatch).ops)).toEqual([
    { op: "appendText", id: "tail", lane: "text", offset: 2, text: " there", base: 0 },
  ]);
  expect(rows().slice(1, 3)).toMatchObject([{ label: "컨텍스트 지움" }, { title: "결과물" }]);
});

it("prepares before paging, guards loading and retry, and refreshes only after the last prepend", async () => {
  const earlier = vi.fn();
  const refresh = vi.fn();
  const history = { cursor: "page", hasMoreHistory: true, loading: false, error: null,
    onLoadEarlier: earlier, onLoadThrough: async () => true };
  const first = bot("b1", "One");
  const controls = { history, canPage: true, pullRefresh: { refreshing: false, onRefresh: refresh } };
  const edge = (action: string) => nativeEvent("onHistoryEdge", { atStart: true, rowId: "b1", top: 21, action });
  await show(props([first], controls));
  expect(feed.props?.historyMode).toBe("earlier");
  await act(async () => feed.measure!({ nativeEvent: { layout: { height: 54 } } }));
  expect(feed.props?.contentInsetTop).toBe(172);
  expect(container().querySelector("button")?.parentElement?.getAttribute("aria-hidden")).toBe("true");
  await edge("position");
  expect(container().querySelector("button")?.parentElement?.getAttribute("aria-hidden")).toBe("false");
  await edge("refresh");
  expect(refresh).not.toHaveBeenCalled();
  expect(earlier).not.toHaveBeenCalled();
  await edge("earlier");
  expect(feed.prepare).toHaveBeenCalledOnce();
  expect(earlier).toHaveBeenCalledOnce();
  await show(props([first], { ...controls, history: { ...history, loading: true } }));
  await edge("earlier");
  await show(props([first], { ...controls, history: { ...history, error: "offline" } }));
  await edge("earlier");
  expect(earlier).toHaveBeenCalledOnce();
  await act(async () => container().querySelector("button")!.click());
  expect(earlier).toHaveBeenCalledTimes(2);
  const accepted = Promise.withResolvers<void>();
  feed.ack = accepted.promise;
  await show(props([user("u0", "Hello"), first], { ...controls, history: undefined }));
  expect(feed.props?.contentInsetTop).toBe(172);
  expect(feed.props?.historyMode).toBe("none");
  await act(async () => accepted.resolve());
  expect(feed.props?.contentInsetTop).toBe(118);
  expect(rows().map((row) => row.id)).toEqual(["u0", "b1"]);
  expect(feed.props?.historyMode).toBe("refresh");
  await edge("refresh");
  expect(refresh).toHaveBeenCalledOnce();
});

it.each(["renumber", "stamp", "answer", "files"] as const)(
  "hands a mixed or unstable prepend to RN at the original item (%s)", async (kind) => {
    const old = bot("committed", "Current", { renderKey: "run-reply:r:0", answer: "Yes" });
    const stamp = { kind: "day", id: "day:old", at } as const;
    const file = user("file", "Document", { attachments: [{ id: "f", type: "file", name: "a.txt" }] });
    const before = [stamp, old, file];
    const history = { cursor: "page", hasMoreHistory: true, loading: false, error: null,
      onLoadEarlier: vi.fn(), onLoadThrough: async () => true };
    const fallback = vi.fn(() => <div data-testid="rn-feed" />);
    const rowId = {
      stamp: stamp.id, renumber: "run-reply:r:0", answer: "goat-bot-native/answer/run-reply:r:0",
      files: "goat-bot-native/files/file",
    }[kind];
    feed.prepare.mockResolvedValueOnce({ rowId, top: 29 });
    await show(props(before, { history, fallback }));
    expect(rows().some((row) => row.id === rowId)).toBe(true);
    await nativeEvent("onHistoryEdge", { atStart: true, rowId, top: 29, action: "earlier" });
    expect(history.onLoadEarlier).toHaveBeenCalledOnce();
    const next = kind === "renumber"
      ? [bot("older", "Older", { renderKey: "run-reply:r:0" }), stamp,
          bot("committed", "Current", { renderKey: "run-reply:r:1" }), file]
      : kind === "stamp" ? [bot("older", "Older"), old, file]
      : [bot("rich", "| a | b |\n| --- | --- |\n| 1 | 2 |"), ...before];
    await show(props(next, { fallback }));
    expect(fallback).toHaveBeenLastCalledWith({ index: next.findIndex((row) =>
      row.id === (kind === "files" ? "file" : "committed")), viewOffset: 29 });
    expect(feed.batches).toHaveLength(1);
  },
);

it("ignores duplicate edges and stale native prepares across a cursor change", async () => {
  const pending = Promise.withResolvers<{ rowId: string; top: number }>();
  feed.prepare.mockReturnValueOnce(pending.promise);
  const history = { cursor: "old", hasMoreHistory: true, loading: false, error: null,
    onLoadEarlier: vi.fn(), onLoadThrough: async () => true };
  const items = [bot("b1", "Current")];
  await show(props(items, { history }));
  const edge = { atStart: true, rowId: "b1", top: 39, action: "earlier" };
  await nativeEvent("onHistoryEdge", edge);
  await nativeEvent("onHistoryEdge", edge);
  expect(feed.prepare).toHaveBeenCalledOnce();
  await show(props(items, { history: { ...history, cursor: "new" } }));
  await act(async () => pending.resolve(edge));
  expect(history.onLoadEarlier).not.toHaveBeenCalled();
  feed.prepare.mockRejectedValueOnce(new Error("view unavailable"));
  await nativeEvent("onHistoryEdge", edge);
  expect(byTestId("rn-feed")).not.toBeNull();
  expect(history.onLoadEarlier).not.toHaveBeenCalled();
});

it("stays native and permits retry when layout has no visible history anchor yet", async () => {
  const history = { cursor: "p", hasMoreHistory: true, loading: false, error: null,
    onLoadEarlier: vi.fn(), onLoadThrough: async () => true };
  await show(props([bot("b1", "Current")], { history }));
  feed.prepare.mockResolvedValueOnce(null);
  await nativeEvent("onHistoryEdge", { atStart: true, rowId: "b1", top: 21, action: "earlier" });
  expect(history.onLoadEarlier).not.toHaveBeenCalled();
  expect(byTestId("native-feed")).not.toBeNull();
  await act(async () => container().querySelector("button")!.click());
  expect(history.onLoadEarlier).toHaveBeenCalledOnce();
});

it("falls back to RN on frame 0 when isBackendAvailable() reports false", async () => {
  vi.stubGlobal("expo", {
    getViewConfig: (name: string) => (name === "GoatThreadFeed" ? {} : null),
    modules: { GoatThreadFeed: { isBackendAvailable: () => false } },
  });
  await show(props([bot("b1", "Current")]));
  expect(byTestId("rn-feed")).not.toBeNull();
  expect(byTestId("native-feed")).toBeNull();
  expect(feed.applyCalls).toBe(0);
});

it("treats ERR_FEED_BACKEND_UNAVAILABLE as terminal and falls back to RN immediately without retrying", async () => {
  feed.backendUnavailable = true;
  await show(props([bot("b1", "Current")]));
  expect(byTestId("rn-feed")).not.toBeNull();
  expect(feed.applyCalls).toBe(1);
});

it("activates native feed on unread entry with visibleRangeRevision=1 and matches ranges in both iOS (event-before-ack) and Android (event-after-ack) orders without settling a late divider from a stale revision", async () => {
  vi.stubGlobal("expo", {
    getViewConfig: (name: string) => (name === "GoatThreadFeed" ? {} : null),
    modules: { GoatThreadFeed: { historyRevision: 1, visibleRangeRevision: 1 } },
  });
  const unreadItem: GoatBotChatItem = { kind: "unread", id: "unread-divider", count: 1 };
  // iOS order: onVisibleRangeChange arrives BEFORE applyRowBatch promise resolves.
  const ack1 = Promise.withResolvers<void>();
  feed.ack = ack1.promise;
  await show(
    props([user("u1", "hi"), unreadItem, bot("b1", "news")], {
      onViewableIndexes: calls.viewable,
      onBackgroundTap: calls.backgroundTap,
    } as Partial<GoatBotNativeFeedProps>),
  );
  expect(byTestId("native-feed")).not.toBeNull();
  expect(byTestId("rn-feed")).toBeNull();
  // Fire iOS early event for revision 1 BEFORE ack1 resolves.
  await nativeEvent("onVisibleRangeChange", { firstRowId: "b1", lastRowId: "b1", revision: 1 });
  expect(calls.viewable).not.toHaveBeenCalled();
  // Now ack1 resolves -> revision 1 matches -> delivers viewable index [2] (divider at index 1 is above).
  feed.ack = null;
  await act(async () => {
    ack1.resolve();
    for (let i = 0; i < 5; i += 1) await Promise.resolve();
  });
  expect(calls.viewable).toHaveBeenCalledWith([2]);

  // Background tap forwards cleanly.
  await nativeEvent("onBackgroundTap", {});
  expect(calls.backgroundTap).toHaveBeenCalledOnce();

  // Android order & late divider: stale revision event (< divider batch revision) must NEVER settle.
  calls.viewable.mockClear();
  await show(
    props([user("u1", "hi"), bot("b1", "news"), bot("b2", "newer")], {
      onViewableIndexes: calls.viewable,
    } as Partial<GoatBotNativeFeedProps>),
  );
  // Insert late unread divider at revision 3, holding ack so revision 2 event arrives before batch 3 applies.
  const ack3 = Promise.withResolvers<void>();
  feed.ack = ack3.promise;
  await show(
    props([user("u1", "hi"), unreadItem, bot("b1", "news"), bot("b2", "newer")], {
      onViewableIndexes: calls.viewable,
    } as Partial<GoatBotNativeFeedProps>),
  );
  await nativeEvent("onVisibleRangeChange", { firstRowId: "u1", lastRowId: "b2", revision: 2 });
  feed.ack = null;
  await act(async () => {
    ack3.resolve();
    for (let i = 0; i < 5; i += 1) await Promise.resolve();
  });
  // Stale revision 2 event spanning u1..b2 must NOT have settled divider at index 1.
  expect(calls.viewable).not.toHaveBeenCalled();
  // Fresh post-apply revision 3 event settles properly.
  await nativeEvent("onVisibleRangeChange", { firstRowId: "unread-divider", lastRowId: "b2", revision: 3 });
  expect(calls.viewable).toHaveBeenCalledWith([1, 2, 3]);
});

it("never lets an older in-flight no-divider batch ack clear the barrier for a newer queued unread divider", async () => {
  vi.stubGlobal("expo", {
    getViewConfig: (name: string) => (name === "GoatThreadFeed" ? {} : null),
    modules: { GoatThreadFeed: { historyRevision: 1, visibleRangeRevision: 1 } },
  });
  const unreadItem: GoatBotChatItem = { kind: "unread", id: "unread-divider", count: 1 };
  // Hold rev 1 (no divider) in flight.
  const ack1 = Promise.withResolvers<void>();
  feed.ack = ack1.promise;
  await show(
    props([user("u1", "hi"), bot("b1", "news")], {
      onViewableIndexes: calls.viewable,
    } as Partial<GoatBotNativeFeedProps>),
  );
  // While rev 1 is still in flight, unread divider arrives (queued for rev 2).
  await show(
    props([user("u1", "hi"), unreadItem, bot("b1", "news")], {
      onViewableIndexes: calls.viewable,
    } as Partial<GoatBotNativeFeedProps>),
  );
  // Rev 1 range arrives before rev 1 ack, then rev 1 acks while rev 2 is held.
  await nativeEvent("onVisibleRangeChange", { firstRowId: "u1", lastRowId: "b1", revision: 1 });
  const ack2 = Promise.withResolvers<void>();
  feed.ack = ack2.promise;
  await act(async () => {
    ack1.resolve();
    for (let i = 0; i < 5; i += 1) await Promise.resolve();
  });
  // Rev 1 ack + rev 1 range (both before AND after rev 1 ack) must NOT settle rev 2's unseen divider.
  await nativeEvent("onVisibleRangeChange", { firstRowId: "u1", lastRowId: "b1", revision: 1 });
  expect(calls.viewable).not.toHaveBeenCalled();

  // Only once rev 2 acks and native emits rev 2 range does it deliver.
  feed.ack = null;
  await act(async () => {
    ack2.resolve();
    for (let i = 0; i < 5; i += 1) await Promise.resolve();
  });
  await nativeEvent("onVisibleRangeChange", { firstRowId: "b1", lastRowId: "b1", revision: 2 });
  expect(calls.viewable).toHaveBeenCalledWith([2]);
});

it("discards a hung old-view batch timeout across empty/refill so the replacement view delivers rev 1 unread range", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  vi.stubGlobal("expo", {
    getViewConfig: (name: string) => (name === "GoatThreadFeed" ? {} : null),
    modules: { GoatThreadFeed: { historyRevision: 1, visibleRangeRevision: 1 } },
  });
  const unreadItem: GoatBotChatItem = { kind: "unread", id: "unread-divider", count: 1 };
  // Old view accepts rev 1, then hangs on rev 2 (no divider).
  await show(props([user("u1", "hi")], { onViewableIndexes: calls.viewable }));
  feed.hangLeft = 1;
  await show(props([user("u1", "hi"), bot("b1", "old")], { onViewableIndexes: calls.viewable }));
  // Empty -> unmount old native view, then refill replacement view with an unread divider.
  await show(props([], { onViewableIndexes: calls.viewable }));
  feed.state = null;
  await show(
    props([user("u1", "hi"), unreadItem, bot("b1", "new")], {
      onViewableIndexes: calls.viewable,
    }),
  );
  // Old view's 5000ms timeout must NOT corrupt replacement view or stall delivery.
  await act(async () => {
    await vi.advanceTimersByTimeAsync(5032);
  });
  await nativeEvent("onVisibleRangeChange", { firstRowId: "b1", lastRowId: "b1", revision: 1 });
  expect(calls.viewable).toHaveBeenCalledWith([2]);
});

it("discards a late old-view ack and old-view range handler across empty/refill before the replacement view acks", async () => {
  vi.stubGlobal("expo", {
    getViewConfig: (name: string) => (name === "GoatThreadFeed" ? {} : null),
    modules: { GoatThreadFeed: { historyRevision: 1, visibleRangeRevision: 1 } },
  });
  const unreadItem: GoatBotChatItem = { kind: "unread", id: "unread-divider", count: 1 };
  // Hold old view's no-divider ack1.
  const oldAck = Promise.withResolvers<void>();
  feed.ack = oldAck.promise;
  await show(props([user("u1", "hi"), bot("b1", "old")], { onViewableIndexes: calls.viewable }));
  const oldRangeHandler = feed.props?.onVisibleRangeChange as
    | ((event: { nativeEvent: Record<string, unknown> }) => void)
    | undefined;
  expect(oldRangeHandler).toBeTypeOf("function");

  // Empty -> unmount old view, refill replacement view with divider and hold replacement ack1.
  await show(props([], { onViewableIndexes: calls.viewable }));
  feed.state = null;
  const newAck = Promise.withResolvers<void>();
  feed.ack = newAck.promise;
  await show(
    props([user("u1", "hi"), unreadItem, bot("b1", "new")], {
      onViewableIndexes: calls.viewable,
    }),
  );

  // Resolve ONLY old ack1 and fire both old and new rev1 ranges before replacement ack1 completes.
  await act(async () => {
    oldAck.resolve();
    for (let i = 0; i < 5; i += 1) await Promise.resolve();
  });
  await act(async () => {
    oldRangeHandler?.({ nativeEvent: { firstRowId: "b1", lastRowId: "b1", revision: 1 } });
  });
  await nativeEvent("onVisibleRangeChange", { firstRowId: "b1", lastRowId: "b1", revision: 1 });
  expect(calls.viewable).not.toHaveBeenCalled();

  // Only once replacement ack resolves and native reports the accepted revision does the divider deliver.
  feed.ack = null;
  await act(async () => {
    newAck.resolve();
    for (let i = 0; i < 5; i += 1) await Promise.resolve();
  });
  const acceptedRev = (feed.state as FeedState).revision;
  // Shared FakeFeed state caused oldAck to advance revision to 1 so replacement retried to rev 2;
  // pre-reset rev 1 must NOT satisfy the rev 2 divider barrier, while rev 2 delivers [2].
  expect(acceptedRev).toBe(2);
  expect(calls.viewable).not.toHaveBeenCalled();
  await nativeEvent("onVisibleRangeChange", { firstRowId: "b1", lastRowId: "b1", revision: acceptedRev });
  expect(calls.viewable).toHaveBeenCalledWith([2]);
});

it("recovers across React <Activity> hide/reveal when a batch hung or acked while hidden, and under StrictMode hung initial batch", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  vi.stubGlobal("expo", {
    getViewConfig: (name: string) => (name === "GoatThreadFeed" ? {} : null),
    modules: { GoatThreadFeed: { historyRevision: 1, visibleRangeRevision: 1 } },
  });
  const renderActivity = async (mode: "visible" | "hidden", items: ReadonlyArray<GoatBotChatItem>) => {
    root ??= createRoot(container().appendChild(document.createElement("div")));
    await act(async () => {
      root!.render(
        <Activity mode={mode}>
          <GoatBotNativeFeed {...props(items, { onViewableIndexes: calls.viewable })} />
        </Activity>,
      );
    });
    await act(async () => {
      for (let i = 0; i < 5; i += 1) await Promise.resolve();
    });
  };

  // Case 1: rev1 accepted, rev2 hung -> <Activity> hide -> reveal -> advance 5100ms -> append b2.
  await renderActivity("visible", [user("u1", "hi")]);
  expect(rows().map((row) => row.id)).toEqual(["u1"]);
  feed.hangLeft = 1;
  await renderActivity("visible", [user("u1", "hi"), bot("b1", "first")]);
  await renderActivity("hidden", [user("u1", "hi"), bot("b1", "first")]);
  await renderActivity("visible", [user("u1", "hi"), bot("b1", "first")]);
  await act(async () => {
    await vi.advanceTimersByTimeAsync(5100);
  });
  await renderActivity("visible", [user("u1", "hi"), bot("b1", "first"), bot("b2", "second")]);
  expect(rows().map((row) => row.id)).toEqual(["u1", "b1", "b2"]);

  // Case 2: ack resolves while hidden under <Activity> -> reveal resyncs and delivers unread range.
  const unreadItem: GoatBotChatItem = { kind: "unread", id: "unread-divider", count: 1 };
  const hiddenAck = Promise.withResolvers<void>();
  feed.ack = hiddenAck.promise;
  await renderActivity("visible", [user("u1", "hi"), unreadItem, bot("b1", "first"), bot("b2", "second")]);
  await renderActivity("hidden", [user("u1", "hi"), unreadItem, bot("b1", "first"), bot("b2", "second")]);
  feed.ack = null;
  await act(async () => {
    hiddenAck.resolve();
    for (let i = 0; i < 5; i += 1) await Promise.resolve();
  });
  await renderActivity("visible", [user("u1", "hi"), unreadItem, bot("b1", "first"), bot("b2", "second")]);
  const currentRev = (feed.state as FeedState).revision;
  await nativeEvent("onVisibleRangeChange", { firstRowId: "b2", lastRowId: "b2", revision: currentRev });
  expect(calls.viewable).toHaveBeenCalledWith([3]);
});

it("never publishes stale pre-hide rows on <Activity> reveal when rows updated or were revoked while hidden", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  vi.stubGlobal("expo", {
    getViewConfig: (name: string) => (name === "GoatThreadFeed" ? {} : null),
    modules: { GoatThreadFeed: { historyRevision: 1, visibleRangeRevision: 1 } },
  });
  const unreadItem: GoatBotChatItem = { kind: "unread", id: "unread-divider", count: 1 };
  const renderActivity = async (
    mode: "visible" | "hidden",
    items: ReadonlyArray<GoatBotChatItem>,
    extra: Partial<GoatBotNativeFeedProps> = {},
  ) => {
    root ??= createRoot(container().appendChild(document.createElement("div")));
    await act(async () => {
      root!.render(
        <Activity mode={mode}>
          <GoatBotNativeFeed {...props(items, { onViewableIndexes: calls.viewable, ...extra })} />
        </Activity>,
      );
    });
    await act(async () => {
      for (let i = 0; i < 5; i += 1) await Promise.resolve();
    });
  };

  // Case 1: divider moves while hidden under <Activity> — must never drain stale pre-hide rows
  // or bind the new divider barrier to a stale pre-hide retry.
  await renderActivity("visible", [user("u1", "hi"), bot("b1", "first"), bot("b2", "second")]);
  feed.hangLeft = 1;
  await renderActivity("visible", [user("u1", "hi"), bot("b1", "first"), unreadItem, bot("b2", "second")]);
  await renderActivity("hidden", [user("u1", "hi"), bot("b1", "first"), unreadItem, bot("b2", "second")]);
  const batchesBeforeReveal = feed.batches.length;
  const revealAck = Promise.withResolvers<void>();
  feed.ack = revealAck.promise;
  await renderActivity("visible", [user("u1", "hi"), unreadItem, bot("b1", "first"), bot("b2", "second")]);
  // Before the revealed batch acks, an emitted rev 2 range must not settle the divider.
  await nativeEvent("onVisibleRangeChange", { firstRowId: "u1", lastRowId: "b1", revision: 2 });
  expect(calls.viewable).not.toHaveBeenCalled();

  feed.ack = null;
  await act(async () => {
    revealAck.resolve();
    for (let i = 0; i < 5; i += 1) await Promise.resolve();
  });
  const revealBatches = (feed.batches.slice(batchesBeforeReveal) as RowBatch[]).map((batch) => {
    const reset = batch.ops.find((op) => op.op === "resetWindow");
    return reset && "rows" in reset ? reset.rows.map((row) => row.id) : null;
  });
  // Exactly one revealed batch with the NEW divider order; never the stale pre-hide order.
  expect(revealBatches).toEqual([["u1", "unread-divider", "b1", "b2"]]);
  expect(rows().map((row) => row.id)).toEqual(["u1", "unread-divider", "b1", "b2"]);

  // Case 2: revoked (released=true) while hidden under <Activity> — must publish ZERO batches on reveal.
  feed.hangLeft = 1;
  await renderActivity("visible", [
    user("u1", "hi"),
    unreadItem,
    bot("b1", "first"),
    bot("b2", "second"),
    bot("b3", "third"),
  ]);
  await renderActivity("hidden", [
    user("u1", "hi"),
    unreadItem,
    bot("b1", "first"),
    bot("b2", "second"),
    bot("b3", "third"),
  ]);
  const applyCallsBeforeRevoke = feed.applyCalls;
  await renderActivity(
    "visible",
    [user("u1", "hi"), unreadItem, bot("b1", "first"), bot("b2", "second"), bot("b3", "third")],
    { released: true },
  );
  expect(feed.applyCalls).toBe(applyCallsBeforeRevoke);
  expect(byTestId("rn-feed")).not.toBeNull();
});

it("recovers from a hung initial batch under StrictMode", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  feed.hangLeft = 1;
  root ??= createRoot(container().appendChild(document.createElement("div")));
  await act(async () =>
    root!.render(
      <StrictMode>
        <GoatBotNativeFeed {...props([user("u1", "hi"), bot("b1", "there")])} />
      </StrictMode>,
    ),
  );
  await act(async () => {
    for (let i = 0; i < 5; i += 1) await Promise.resolve();
  });
  expect(rows().map((row) => row.id)).toEqual(["u1", "b1"]);
});

it("falls back to RN when a late unread divider arrives on an older binary without visibleRangeRevision", async () => {
  await show(props([user("u1", "hi"), bot("b1", "earlier")]));
  expect(byTestId("native-feed")).not.toBeNull();
  await show(props([user("u1", "hi"), { kind: "unread", id: "unread-divider", count: 1 }, bot("b1", "earlier")]));
  expect(byTestId("rn-feed")).not.toBeNull();
});

it("renders #6074 pending preview rows natively without unauthorized artifact/file opens and transitions cleanly to confirmed session", async () => {
  await show(
    props([user("u1", "hello"), bot("b1", "See [app](/repo/app.ts)"), artifact], {
      environmentId: null,
      threadId: null,
    }),
  );
  expect(byTestId("native-feed")).not.toBeNull();
  await nativeEvent("onOpenArtifact", { rowId: "a1", artifactId: "art_1" });
  await nativeEvent("onOpenFileLink", { rowId: "b1", path: "/repo/app.ts" });
  expect(calls.navigate).not.toHaveBeenCalled();
  expect(calls.openFile).not.toHaveBeenCalled();
  // Confirm session without remounting native feed.
  const batchesBefore = feed.batches.length;
  await show(
    props([user("u1", "hello"), bot("b1", "See [app](/repo/app.ts)"), artifact], {
      environmentId: EnvironmentId.make("env-1"),
      threadId: "thr_bot",
    }),
  );
  expect(byTestId("native-feed")).not.toBeNull();
  expect(feed.batches.length).toBe(batchesBefore);
});
