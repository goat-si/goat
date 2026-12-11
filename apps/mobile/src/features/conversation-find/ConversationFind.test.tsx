import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

type Props = Record<string, unknown> & { children?: ReactNode };
vi.mock("react-native", async () => {
  const React = await import("react");
  return {
    View: (props: Props) => <div>{props.children}</div>,
    Text: (props: Props) => <span>{props.children}</span>,
    Pressable: (props: Props & { onPress?: () => void; disabled?: boolean }) => (
      <button aria-label={props.accessibilityLabel as string | undefined} disabled={props.disabled} onClick={props.onPress}>
        {props.children}
      </button>
    ),
    TextInput: React.forwardRef((props: { accessibilityLabel: string; value: string }, ref: React.Ref<unknown>) => {
      React.useImperativeHandle(ref, () => ({ focus: () => {} }));
      return <input aria-label={props.accessibilityLabel} value={props.value} readOnly />;
    }),
  };
});
vi.mock("@react-navigation/native", () => ({
  useIsFocused: () => true,
  useNavigation: () => ({ dispatch: nav.dispatch }),
}));
const nav = vi.hoisted(() => ({ dispatch: vi.fn() }));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../lib/backHandler", () => ({ useHardwareBack: () => {} }));
vi.mock("./useHistorySearchClient", () => ({ useHistorySearchClient: () => ({}) }));
// The sheet has its own test; here a tap on its one hit is what matters.
const sheet = vi.hoisted(() => ({ hit: null as null | Record<string, unknown> }));
vi.mock("./HistorySearchSheet", () => ({
  HistorySearchSheet: (props: { onOpenHit: (hit: unknown, query: string) => void }) => (
    <button onClick={() => props.onOpenHit(sheet.hit, "find")}>open hit</button>
  ),
}));

import type { EnvironmentId } from "@goat2/contracts";
import { BotConversationFind, ThreadConversationFind } from "./ConversationFind";
import { FIND_SETTLE_MS } from "./ConversationFindBar";
import { closeConversationFind, openConversationFind } from "./conversationFindStore";
import { finishThreadMessageJump, pendingThreadMessageJump } from "../threads/threadMessageJump";

const ENV = "env" as EnvironmentId;
const container = document.createElement("div");
let root: ReturnType<typeof createRoot> | null = null;
const button = (text: string) =>
  Array.from(container.querySelectorAll("button")).find(
    (b) => b.textContent === text || b.getAttribute("aria-label") === text,
  ) as HTMLButtonElement;
const hit = (messageId: string) => ({
  threadId: "t1",
  title: "T",
  source: "assistant",
  snippet: "find",
  messageId,
  messageCreatedAt: null,
  hostName: null,
});

beforeEach(() => {
  vi.useFakeTimers();
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  root = createRoot(container);
});
afterEach(() => {
  act(() => root?.unmount());
  act(() => closeConversationFind());
  finishThreadMessageJump("env:t1");
  vi.useRealTimers();
});

const feed = [
  { type: "message", id: "m1", createdAt: "", message: { text: "an old find" } },
  { type: "message", id: "m3", createdAt: "", message: { text: "the newest find" } },
] as never;

async function openHit(messageId: string, key = "env:t1") {
  await act(async () => openConversationFind(key));
  await act(async () => button("Search history").click());
  sheet.hit = hit(messageId);
  await act(async () => button("open hit").click());
  await act(async () => vi.advanceTimersByTime(FIND_SETTLE_MS + 1));
}

it("keeps a thread on the history hit, even one older than the loaded messages", async () => {
  await act(async () =>
    root?.render(<ThreadConversationFind environmentId={ENV} threadId="t1" feed={feed} top={0} older={null} />),
  );
  await openHit("m0");
  // The jump to m0 (which loads older history) is not replaced by a jump to the newest match.
  expect(pendingThreadMessageJump("env:t1")).toBe("m0");
  finishThreadMessageJump("env:t1");
  await openHit("m1");
  expect(pendingThreadMessageJump("env:t1")).toBe("m1");
  expect(container.textContent).toContain("1/2");
});

it("scrolls a Bot chat to the row of the hit's message id, not its turn item id", async () => {
  const revealed: number[] = [];
  const items = [
    { kind: "user", id: "item-1", messageId: "msg-1", text: "an old find" },
    { kind: "bot", id: "item-2", messageId: "msg-2", text: "the newest find" },
  ];
  await act(async () =>
    root?.render(
      <BotConversationFind
        environmentId={ENV}
        threadId="t1"
        items={items}
        onScreen
        top={0}
        onRevealIndex={(index) => revealed.push(index)}
        openThread={() => {}}
      />,
    ),
  );
  await openHit("msg-1", "bot:env:t1");
  expect(revealed).toEqual([0]);
  expect(container.textContent).toContain("1/2");
});

it("opens another thread at the hit with find on the same words", async () => {
  await act(async () =>
    root?.render(<ThreadConversationFind environmentId={ENV} threadId="t1" feed={feed} top={0} older={null} />),
  );
  await act(async () => openConversationFind("env:t1"));
  await act(async () => button("Search history").click());
  sheet.hit = { ...hit("m7"), threadId: "t2" };
  await act(async () => button("open hit").click());
  expect(pendingThreadMessageJump("env:t2")).toBe("m7");
  expect(nav.dispatch).toHaveBeenCalledOnce();
  finishThreadMessageJump("env:t2");
});
