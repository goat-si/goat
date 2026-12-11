import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";
import * as Effect from "effect/Effect";

type Props = Record<string, unknown> & { children?: ReactNode };
vi.mock("react-native", () => ({
  Modal: (props: Props) => <div role="dialog">{props.children}</div>,
  View: (props: Props) => <div>{props.children}</div>,
  Text: (props: Props) => <span>{props.children}</span>,
  Pressable: (props: Props & { onPress?: () => void }) => (
    <button aria-label={props.accessibilityLabel as string | undefined} onClick={props.onPress}>
      {props.children}
    </button>
  ),
  TextInput: (props: { accessibilityLabel: string; value: string; onChangeText: (t: string) => void }) => (
    <input aria-label={props.accessibilityLabel} value={props.value} onChange={(e) => props.onChangeText(e.target.value)} />
  ),
}));
vi.mock("@legendapp/list/react-native", () => ({
  LegendList: (props: { data: ReadonlyArray<unknown>; renderItem: (info: { item: unknown }) => ReactNode }) => (
    <div>{props.data.map((item, index) => <div key={index}>{props.renderItem({ item })}</div>)}</div>
  ),
}));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../components/ui/Chip", () => ({
  Chip: (props: { label: string; selected?: boolean; onPress?: () => void }) => (
    <button aria-pressed={props.selected} onClick={props.onPress}>
      {props.label}
    </button>
  ),
}));

import { GOAT2_HISTORY_SEARCH_METHOD, type Goat2HistorySearchInput } from "@goat2/client/history-search";
import { HISTORY_SEARCH_DEBOUNCE_MS, HistorySearchSheet } from "./HistorySearchSheet";

const asked: Goat2HistorySearchInput[] = [];
const client = {
  [GOAT2_HISTORY_SEARCH_METHOD]: (input: Goat2HistorySearchInput) => {
    asked.push(input);
    return Effect.succeed({
      hits: [
        {
          threadId: "t1",
          title: "Fix mobile",
          source: "assistant" as const,
          snippet: "the find bar steps",
          messageId: "m9",
          messageCreatedAt: null,
          hostName: null,
        },
      ],
      localOnly: true,
      truncated: false,
      indexComplete: true,
    });
  },
};
const container = document.createElement("div");
let root: ReturnType<typeof createRoot> | null = null;
const opened: Array<[string, string]> = [];

beforeEach(() => {
  vi.useFakeTimers();
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  asked.length = 0;
  opened.length = 0;
  root = createRoot(container);
});
afterEach(() => {
  act(() => root?.unmount());
  vi.useRealTimers();
});

async function flush() {
  await act(async () => {
    vi.advanceTimersByTime(HISTORY_SEARCH_DEBOUNCE_MS + 1);
  });
  await act(async () => {
    await Promise.resolve();
  });
}

it("searches This thread with the find bar's words as it opens, then another tab, and opens a hit", async () => {
  await act(async () =>
    root?.render(
      <HistorySearchSheet
        client={client}
        threadId="t1"
        thisLabel="This thread"
        initialQuery="find bar"
        onClose={() => {}}
        onOpenHit={(hit, query) => opened.push([hit.messageId ?? "", query])}
      />,
    ),
  );
  expect((container.querySelector("input") as HTMLInputElement).value).toBe("find bar");
  await flush();
  expect(asked).toEqual([{ query: "find bar", scope: "thread", threadId: "t1" }]);
  expect(container.textContent).toContain("the find bar steps");
  expect(container.textContent).toContain("Searched this computer only.");
  const all = Array.from(container.querySelectorAll("button")).find((b) => b.textContent === "All chats");
  await act(async () => all?.click());
  await flush();
  expect(asked.at(-1)).toEqual({ query: "find bar", scope: "all", threadId: "t1" });
  // Other tabs name the hit's thread.
  expect(container.textContent).toContain("Fix mobile");
  const hit = Array.from(container.querySelectorAll("button")).find((b) => b.textContent?.includes("the find bar steps"));
  await act(async () => hit?.click());
  expect(opened).toEqual([["m9", "find bar"]]);
});

it("asks nothing for one character", async () => {
  await act(async () =>
    root?.render(
      <HistorySearchSheet client={client} threadId="t1" thisLabel="This chat" initialQuery="f" onClose={() => {}} onOpenHit={() => {}} />,
    ),
  );
  await flush();
  expect(asked).toEqual([]);
});
