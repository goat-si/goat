import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

type Props = Record<string, unknown> & { children?: ReactNode };
vi.mock("react-native", async () => {
  const React = await import("react");
  return {
    View: (props: Props) => <div data-testid={props.testID as string | undefined}>{props.children}</div>,
    Text: (props: Props) => <span aria-label={props.accessibilityLabel as string | undefined}>{props.children}</span>,
    Pressable: (props: Props & { onPress?: () => void; disabled?: boolean }) => (
      <button aria-label={props.accessibilityLabel as string | undefined} disabled={props.disabled} onClick={props.onPress}>
        {props.children}
      </button>
    ),
    TextInput: React.forwardRef(
      (
        props: { accessibilityLabel: string; value: string; onChangeText: (t: string) => void; onSubmitEditing?: () => void },
        ref: React.Ref<{ focus: () => void }>,
      ) => {
        React.useImperativeHandle(ref, () => ({ focus: () => focused.count++ }));
        return (
          <input
            aria-label={props.accessibilityLabel}
            value={props.value}
            onChange={(event) => props.onChangeText(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter") props.onSubmitEditing?.();
            }}
          />
        );
      },
    ),
  };
});
const focused = vi.hoisted(() => ({ count: 0 }));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../lib/backHandler", () => ({ useHardwareBack: () => {} }));
import { ConversationFindBar, FIND_SETTLE_MS } from "./ConversationFindBar";
import type { FindEntry, FindMatch } from "./conversationFindMatches";
import {
  closeConversationFind,
  openConversationFind,
  readConversationFind,
  useConversationFindOpen,
} from "./conversationFindStore";

const KEY = "env:t1";
const ALL_ENTRIES = (): FindEntry[] => [
  { id: "m1", text: "first find here" },
  { id: "m2", text: "nothing" },
  { id: "m3", text: "find twice: find" },
];
let entries: FindEntry[] = [
  { id: "m1", text: "first find here" },
  { id: "m2", text: "nothing" },
  { id: "m3", text: "find twice: find" },
];
const container = document.createElement("div");
let root: ReturnType<typeof createRoot> | null = null;
const revealed: Array<[string, number]> = [];
const history: string[] = [];
let screenRenders = 0;

function Screen(props: { readonly older?: { hasMore: boolean; loading: boolean; onLoad: () => void } }) {
  screenRenders += 1;
  const open = useConversationFindOpen(KEY);
  return open ? (
    <ConversationFindBar
      findKey={KEY}
      entries={entries}
      placeholder="Find in thread"
      onReveal={(match: FindMatch) => revealed.push([match.entryId, match.occurrence])}
      older={props.older ?? null}
      onSearchHistory={(query) => history.push(query)}
    />
  ) : null;
}

const input = () => container.querySelector("input") as HTMLInputElement;
const button = (label: string) => container.querySelector(`button[aria-label="${label}"]`) as HTMLButtonElement;
async function type(text: string) {
  await act(async () => {
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
    setter?.call(input(), text);
    input().dispatchEvent(new Event("input", { bubbles: true }));
  });
}
async function settle() {
  await act(async () => vi.advanceTimersByTime(FIND_SETTLE_MS + 1));
}

beforeEach(async () => {
  vi.useFakeTimers();
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  revealed.length = 0;
  history.length = 0;
  screenRenders = 0;
  focused.count = 0;
  entries = ALL_ENTRIES();
  root = createRoot(container);
});
afterEach(() => {
  act(() => root?.unmount());
  act(() => closeConversationFind());
  vi.useRealTimers();
});

async function mount(older?: { hasMore: boolean; loading: boolean; onLoad: () => void }) {
  await act(async () => root?.render(<Screen {...(older ? { older } : {})} />));
  await act(async () => openConversationFind(KEY));
}

it("opens on the newest match once typing settles, and the screen does not re-render per keystroke", async () => {
  await mount();
  const rendersWhenOpen = screenRenders;
  await type("f");
  await type("fi");
  await type("find");
  // Nothing moves while the person types.
  expect(revealed).toEqual([]);
  await settle();
  expect(container.textContent).toContain("3/3");
  expect(revealed).toEqual([["m3", 1]]);
  expect(container.textContent).toContain("find twice: find");
  expect(readConversationFind().query).toBe("find");
  expect(screenRenders).toBe(rendersWhenOpen);
});

it("steps previous and next with wrap-around, revealing each match, the same message's too", async () => {
  await mount();
  await type("find");
  await settle();
  revealed.length = 0;
  await act(async () => button("Previous match").click());
  expect(container.textContent).toContain("2/3");
  await act(async () => button("Next match").click());
  await act(async () => button("Next match").click());
  expect(container.textContent).toContain("1/3");
  // Return in the field goes to the previous (older) match, as the search starts at the newest.
  await act(async () => input().dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })));
  expect(revealed).toEqual([
    ["m3", 0],
    ["m3", 1],
    ["m1", 0],
    ["m3", 1],
  ]);
});

it("says No results, and only for loaded messages while older history is not loaded", async () => {
  const onLoad = vi.fn();
  await mount({ hasMore: true, loading: false, onLoad });
  expect(container.textContent).toContain("Searching loaded messages");
  await type("zebra");
  await settle();
  expect(container.textContent).toContain("No results in loaded messages");
  expect(button("Previous match").disabled).toBe(true);
  const load = Array.from(container.querySelectorAll("button")).find((b) => b.textContent === "Load older");
  await act(async () => load?.click());
  expect(onLoad).toHaveBeenCalledOnce();
});

it("hands its words to Search history, refocuses on a second open and closes", async () => {
  await mount();
  await type("  find bar ");
  await act(async () => button("Search history").click());
  expect(history).toEqual(["find bar"]);
  const before = focused.count;
  await act(async () => openConversationFind(KEY));
  expect(focused.count).toBe(before + 1);
  await act(async () => button("Close find").click());
  expect(container.querySelector("input")).toBeNull();
  expect(readConversationFind().key).toBeNull();
});

it("reveals once when Load older brings the first matches in, and not again as more arrive", async () => {
  entries = [{ id: "m9", text: "nothing yet" }];
  await mount({ hasMore: true, loading: false, onLoad: () => {} });
  await type("find");
  await settle();
  expect(revealed).toEqual([]);
  entries = [{ id: "m1", text: "an old find" }, { id: "m9", text: "nothing yet" }];
  await act(async () => root?.render(<Screen older={{ hasMore: false, loading: false, onLoad: () => {} }} />));
  expect(revealed).toEqual([["m1", 0]]);
  entries = [...entries, { id: "m10", text: "a new find streams in" }];
  await act(async () => root?.render(<Screen older={{ hasMore: false, loading: false, onLoad: () => {} }} />));
  expect(revealed).toEqual([["m1", 0]]);
});
