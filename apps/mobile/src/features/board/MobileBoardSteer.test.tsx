// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import { EnvironmentId, ThreadId } from "@goat2/contracts";

type PostInput = { kind: string; text: string; to?: ReadonlyArray<string>; clientRequestId?: string };
type PostResult = { ok: true } | { ok: false; code: string; message: string };
const mock = vi.hoisted(() => ({
  members: [] as Array<{ memberId: string; threadKey: string; active: boolean }>,
  post: null as unknown as (input: PostInput) => Promise<PostResult>,
  ids: 0,
  epoch: "first",
}));
const member = (memberId: string, threadKey: string, active = true) => ({ memberId, threadKey, active });
vi.mock("./useMobileBoard", () => ({
  useMobileBoard: () => ({
    boardId: "brd_owner",
    state: {
      status: "ready",
      patch: {
        summary: { epoch: mock.epoch, goal: { title: "Goal", line: "" }, readOnly: false, tombstoned: false, attentionCount: 0 },
        members: mock.members,
        outcomes: [],
        attention: [],
        events: [],
      },
    },
    retry: vi.fn(),
    markRead: vi.fn(),
    post: (input: PostInput) => mock.post(input),
    updatePlan: vi.fn(),
  }),
}));
vi.mock("../../state/entities", () => ({
  useQuietThreadShells: () => [
    { environmentId: "env", id: "thread-a", title: "Alpha" },
    { environmentId: "env", id: "thread-b", title: "Beta" },
  ],
}));
vi.mock("../../lib/uuid", () => ({ uuidv4: () => `request-${++mock.ids}` }));
vi.mock("../../native/native-glass", () => ({ NATIVE_LIQUID_GLASS_SUPPORTED: false }));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("uniwind", () => ({ useResolveClassNames: () => ({ color: "gray" }) }));
vi.mock("../../i18n/safeGT", () => ({
  useSafeGT: () => (text: string, options?: Record<string, unknown>) =>
    text.replace(/\{(\w+)\}/g, (_, key: string) => String(options?.[key] ?? "")),
}));
vi.mock("@react-navigation/elements", async () => {
  const React = await import("react");
  return { HeaderHeightContext: React.createContext(0) };
});
vi.mock("react-native-safe-area-context", () => ({ useSafeAreaInsets: () => ({ top: 0 }) }));
vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  ScrollView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Text: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
  TextInput: (props: {
    value?: string;
    editable?: boolean;
    accessibilityLabel?: string;
    onChangeText?: (value: string) => void;
    onSubmitEditing?: () => void;
  }) => (
    <input
      aria-label={props.accessibilityLabel}
      disabled={props.editable === false}
      value={props.value}
      onChange={(event) => props.onChangeText?.(event.target.value)}
      onKeyDown={(event) => {
        if (event.key === "Enter") props.onSubmitEditing?.();
      }}
    />
  ),
  Pressable: ({
    children,
    onPress,
    disabled,
    accessibilityState,
  }: {
    children?: ReactNode;
    onPress?: () => void;
    disabled?: boolean;
    accessibilityState?: { selected?: boolean };
  }) => (
    <button type="button" disabled={disabled} aria-pressed={accessibilityState?.selected} onClick={onPress}>
      {children}
    </button>
  ),
}));
vi.mock("./MobileBoardSheet", () => ({
  MobileBoardSheet: ({ visible, onClose, children }: { visible: boolean; onClose: () => void; children?: ReactNode }) =>
    visible ? (
      <div>
        <button type="button" onClick={onClose}>
          Close board
        </button>
        {children}
      </div>
    ) : null,
}));
vi.mock("./MobileBoardAdaptiveSplit", () => ({
  MobileBoardAdaptiveSplit: ({ footer }: { footer: ReactNode }) => <div>{footer}</div>,
}));
vi.mock("./MobileBoardOverview", () => ({ MobileBoardOverview: () => null }));
vi.mock("./MobileBoardAttention", () => ({ MobileBoardAttention: () => null }));
vi.mock("./MobileBoardTimeline", () => ({ MobileBoardTimeline: () => null }));
vi.mock("./MobileBoardRescue", () => ({ MobileBoardRescue: () => null }));
import { MobileBoardHost } from "./MobileBoardHost";
import { openBoard } from "../../lib/threadBoardEntry";
import { scopedThreadKey } from "../../lib/scopedEntities";

function mount() {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const container = document.createElement("div");
  const root = createRoot(container);
  const render = () =>
    act(() =>
      root.render(
        <MobileBoardHost
          environmentId={EnvironmentId.make("env")}
          threadId={ThreadId.make("owner")}
          canOperateThread
        />,
      ),
    );
  render();
  const button = (label: string) =>
    Array.from(container.querySelectorAll("button")).find((item) => item.textContent === label);
  const press = async (label: string) => {
    const target = button(label);
    if (!target) throw new Error(`Missing ${label}`);
    await act(async () => target.click());
  };
  const input = () => container.querySelector("input")!;
  // The Board opens from Thread actions, /board or a wake row, all through the entry the host publishes.
  const open = async () => {
    await act(async () => {
      if (!openBoard(scopedThreadKey(EnvironmentId.make("env"), ThreadId.make("owner")))) throw new Error("No board entry");
    });
  };
  return {
    container,
    render,
    button,
    press,
    open,
    input,
    type: (value: string) =>
      act(() => {
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input(), value);
        input().dispatchEvent(new Event("input", { bubbles: true }));
      }),
    selected: () =>
      Array.from(container.querySelectorAll('button[aria-pressed="true"]')).map((item) => item.textContent),
    unmount: () => act(() => root.unmount()),
  };
}

afterEach(() => {
  vi.unstubAllGlobals();
  mock.ids = 0;
  mock.epoch = "first";
});

describe("Quick steer drafts", () => {
  it("keeps a retained draft with the member it was typed for after the sheet reopens", async () => {
    mock.members = [member("m-a", "thread-a"), member("m-b", "thread-b")];
    const post = vi.fn(async (_input: PostInput): Promise<PostResult> => ({ ok: true }));
    mock.post = post;
    const view = mount();
    await view.open();
    await view.press("Beta");
    view.type("ship the fix");
    await view.press("Close board");
    await view.open();
    expect(view.selected()).toEqual(["Beta"]);
    expect(view.input().value).toBe("ship the fix");
    await view.press("Send");
    expect(post).toHaveBeenCalledOnce();
    expect(post.mock.calls[0]![0]).toMatchObject({ text: "ship the fix", to: ["m-b"] });
    view.unmount();
  });

  it("never sends a retained draft to another member after its member leaves", async () => {
    mock.members = [member("m-a", "thread-a"), member("m-b", "thread-b")];
    const post = vi.fn(async (_input: PostInput): Promise<PostResult> => ({ ok: true }));
    mock.post = post;
    const view = mount();
    await view.open();
    await view.press("Beta");
    view.type("only for beta");
    mock.members = [member("m-a", "thread-a"), member("m-b", "thread-b", false)];
    view.render();
    expect(view.input().value).toBe("only for beta");
    expect(view.selected()).toEqual([]);
    expect(view.container.textContent).toContain("Beta is no longer on this board.");
    expect(view.button("Send")?.disabled).toBe(true);
    await act(async () =>
      view.input().dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })),
    );
    expect(post).not.toHaveBeenCalled();
    // Picking the new recipient is explicit; the draft moves with that choice.
    await view.press("Alpha");
    expect(view.input().value).toBe("only for beta");
    await view.press("Send");
    expect(post.mock.calls[0]![0]).toMatchObject({ text: "only for beta", to: ["m-a"] });
    view.unmount();
  });

  it("keeps a departed member's pending post and retry with that member", async () => {
    mock.members = [member("m-a", "thread-a"), member("m-b", "thread-b")];
    const answers: Array<(result: PostResult) => void> = [];
    const post = vi.fn((_input: PostInput) => new Promise<PostResult>((resolve) => answers.push(resolve)));
    mock.post = post;
    const view = mount();
    await view.open();
    view.type("alpha only");
    await view.press("Send");
    mock.members = [member("m-a", "thread-a", false), member("m-b", "thread-b")];
    view.render();
    await view.press("Beta");
    expect(view.input().value).toBe("");
    await act(async () => answers[0]!({ ok: false, code: "timeout", message: "lost reply" }));
    expect(view.button("Send")?.disabled).toBe(true);
    mock.members = [member("m-a", "thread-a"), member("m-b", "thread-b")];
    view.render();
    await view.press("Alpha");
    expect(view.input().value).toBe("alpha only");
    mock.members = [member("m-b", "thread-b")];
    view.render();
    await view.press("Beta");
    expect(view.input().value).toBe("");
    mock.members = [member("m-a", "thread-a"), member("m-b", "thread-b")];
    view.render();
    await view.press("Alpha");
    await view.press("Try again");
    expect(post.mock.calls[1]).toEqual(post.mock.calls[0]);
    await act(async () => answers[1]!({ ok: true }));
    view.unmount();
  });

  it("does not reuse a draft when a replacement board has the same member id", async () => {
    mock.members = [member("m-a", "thread-a")];
    const view = mount();
    await view.open();
    view.type("old board only");
    mock.epoch = "replacement";
    mock.members = [member("m-a", "thread-b")];
    view.render();
    expect(view.selected()).toEqual(["Beta"]);
    expect(view.input().value).toBe("");
    expect(view.button("Send")?.disabled).toBe(true);
    view.unmount();
  });

  it("retires the retry when the user clears and retypes identical text", async () => {
    mock.members = [member("m-a", "thread-a")];
    const post = vi.fn(async (_input: PostInput): Promise<PostResult> =>
      ({ ok: false, code: "timeout", message: "lost reply" }));
    mock.post = post;
    const view = mount();
    await view.open();
    view.type("go");
    await view.press("Send");
    view.type("");
    expect(view.button("Try again")).toBeUndefined();
    view.type("go");
    await view.press("Send");
    expect(post.mock.calls[1]![0].clientRequestId).not.toBe(post.mock.calls[0]![0].clientRequestId);
    view.unmount();
  });

  it.each([true, false])("keeps a retyped draft independent of a late result (ok=%s)", async (ok) => {
    mock.members = [member("m-a", "thread-a")];
    const answers: Array<(result: PostResult) => void> = [];
    const post = vi.fn((_input: PostInput) => new Promise<PostResult>((resolve) => answers.push(resolve)));
    mock.post = post;
    const view = mount();
    await view.open();
    view.type("again");
    await view.press("Send");
    view.type("");
    view.type("again");
    await act(async () => answers[0]!(ok ? { ok } : { ok, code: "timeout", message: "lost reply" }));
    expect(view.input().value).toBe("again");
    expect(view.button("Try again")).toBeUndefined();
    await view.press("Send");
    expect(post.mock.calls[1]![0].clientRequestId).not.toBe(post.mock.calls[0]![0].clientRequestId);
    await act(async () => answers[1]!({ ok: true }));
    view.unmount();
  });

  it("sends once while a post is pending and retries with the same request id", async () => {
    mock.members = [member("m-a", "thread-a")];
    const answers: Array<(result: PostResult) => void> = [];
    const post = vi.fn((_input: PostInput) => new Promise<PostResult>((resolve) => answers.push(resolve)));
    mock.post = post;
    const view = mount();
    await view.open();
    view.type("deploy now");
    const send = view.button("Send")!;
    await act(async () => {
      send.click();
      send.click();
    });
    expect(post).toHaveBeenCalledOnce();
    expect(view.button("Sending...")?.disabled).toBe(true);
    await act(async () => answers[0]!({ ok: false, code: "timeout", message: "timed out" }));
    expect(view.input().value).toBe("deploy now");
    await view.press("Try again");
    expect(post).toHaveBeenCalledTimes(2);
    const first = post.mock.calls[0]![0].clientRequestId;
    expect(first).toEqual(expect.any(String));
    expect(post.mock.calls[1]![0].clientRequestId).toBe(first);
    await act(async () => answers[1]!({ ok: true }));
    expect(view.input().value).toBe("");
    // A different payload is a different post.
    view.type("deploy again");
    await view.press("Send");
    expect(post.mock.calls[2]![0].clientRequestId).not.toBe(first);
    view.unmount();
  });

  it("keeps a member's retry id while the person sends to someone else", async () => {
    mock.members = [member("m-a", "thread-a"), member("m-b", "thread-b")];
    const results: PostResult[] = [{ ok: false, code: "timeout", message: "timed out" }, { ok: true }, { ok: true }];
    const post = vi.fn(async (_input: PostInput) => results.shift()!);
    mock.post = post;
    const view = mount();
    await view.open();
    await view.press("Alpha");
    view.type("restart the job");
    await view.press("Send");
    await view.press("Beta");
    view.type("restart the job");
    await view.press("Send");
    await view.press("Alpha");
    expect(view.input().value).toBe("restart the job");
    await view.press("Try again");
    const ids = post.mock.calls.map(([input]) => [input.to?.[0], input.clientRequestId]);
    expect(ids[2]).toEqual(["m-a", ids[0]![1]]);
    expect(ids[1]![1]).not.toBe(ids[0]![1]);
    expect(view.input().value).toBe("");
    view.unmount();
  });

  it("keeps text typed after a send when that send succeeds late", async () => {
    mock.members = [member("m-a", "thread-a")];
    let answer: ((result: PostResult) => void) | undefined;
    mock.post = vi.fn((_input: PostInput) => new Promise<PostResult>((resolve) => (answer = resolve)));
    const view = mount();
    await view.open();
    view.type("first");
    await view.press("Send");
    view.type("first, then more");
    await act(async () => answer!({ ok: true }));
    expect(view.input().value).toBe("first, then more");
    view.unmount();
  });
});
