// @vitest-environment jsdom

import { act, forwardRef, useImperativeHandle, useState, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";
import type { BoardPatch } from "../../connection/board-core";
import { MobileBoardAdaptiveSplit } from "./MobileBoardAdaptiveSplit";
import { MobileBoardSheet } from "./MobileBoardSheet";
import { MobileBoardSteer } from "./MobileBoardSteer";
import { MobileBoardTimeline } from "./MobileBoardTimeline";
import { MobileBoardOverview } from "./MobileBoardOverview";
import { EMPTY_BOARD_STEER, type BoardSteerState } from "./boardSteerDraft";
import type { MobileBoardController } from "./useMobileBoard";

const layout = vi.hoisted(() => ({
  width: 699,
  windowWidth: 320,
  scrollTo: vi.fn(),
  translations: [] as Array<[string, unknown]>,
}));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("uniwind", () => ({ useResolveClassNames: () => ({ color: "gray" }) }));
vi.mock("../../lib/appState", () => ({ useReduceMotionEnabled: () => false }));
vi.mock("../../i18n/safeGT", () => ({
  useSafeGT: () => (text: string, options?: Record<string, unknown>) => (
    layout.translations.push([text, options?.$context]),
    text.replace(/\{(\w+)\}/g, (_, key) => String(options?.[key] ?? ""))
  ),
}));
vi.mock("../../lib/uuid", () => ({ uuidv4: () => "new-id" }));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 47, bottom: 34 }),
}));
vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  useWindowDimensions: () => ({ height: 844, width: layout.windowWidth }),
  View: ({
    children,
    style,
    className,
    onLayout,
  }: {
    children?: ReactNode;
    style?: object;
    className?: string;
    onLayout?: (event: unknown) => void;
  }) => (
    <div
      style={style}
      data-class={className}
      data-layout={onLayout ? "yes" : undefined}
      onClick={
        onLayout
          ? () => onLayout({ nativeEvent: { layout: { width: layout.width, y: 120 } } })
          : undefined
      }
    >
      {children}
    </div>
  ),
  KeyboardAvoidingView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Modal: ({ children, visible }: { children?: ReactNode; visible: boolean }) =>
    visible ? <div>{children}</div> : null,
  ScrollView: forwardRef(
    (
      { children, className, style }: { children?: ReactNode; className?: string; style?: object },
      ref,
    ) => {
      useImperativeHandle(ref, () => ({ scrollTo: layout.scrollTo }));
      return (
        <div data-scroll="yes" data-class={className} style={style}>
          {children}
        </div>
      );
    },
  ),
  Text: ({
    children,
    style,
    numberOfLines,
    ellipsizeMode,
  }: {
    children?: ReactNode;
    style?: object;
    numberOfLines?: number;
    ellipsizeMode?: string;
  }) => (
    <span style={style} data-lines={numberOfLines} data-ellipsize={ellipsizeMode}>
      {children}
    </span>
  ),
  TextInput: ({
    value,
    onChangeText,
    editable,
    accessibilityLabel,
  }: {
    value?: string;
    onChangeText?: (value: string) => void;
    editable?: boolean;
    accessibilityLabel?: string;
  }) => (
    <input
      aria-label={accessibilityLabel}
      disabled={editable === false}
      value={value}
      onChange={(event) => onChangeText?.(event.target.value)}
    />
  ),
  Pressable: ({
    children,
    onPress,
    disabled,
    accessibilityLabel,
    style,
  }: {
    children?: ReactNode;
    onPress?: () => void;
    disabled?: boolean;
    accessibilityLabel?: string;
    style?: object;
  }) => (
    <button
      type="button"
      onClick={onPress}
      disabled={disabled}
      aria-label={accessibilityLabel}
      style={style}
    >
      {children}
    </button>
  ),
}));
const base = {
  summary: {
    goal: { title: "A long goal", line: "done" },
    attentionCount: 8,
    highWaterSeq: 2,
    readOnly: false,
    tombstoned: false,
  },
  outcomes: [],
  attention: [],
  members: [],
  events: [{ seq: 2, eventId: "e2", text: "untrusted **text**", untrustedSource: "external" }],
} as unknown as BoardPatch;
const controller = {
  updatePlan: vi.fn(),
  post: vi.fn(),
  retry: vi.fn(),
  markRead: vi.fn(),
  state: { status: "ready", patch: base },
} as unknown as MobileBoardController;
function render(node: ReactNode) {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const container = document.createElement("div");
  const root = createRoot(container);
  act(() => root.render(node));
  return {
    container,
    cleanup: () => {
      act(() => root.unmount());
      vi.unstubAllGlobals();
    },
  };
}
describe("mobile board", () => {
  it("uses 62 percent of the safe usable height", () => {
    const view = render(
      <MobileBoardSheet visible onClose={() => {}}>
        content
      </MobileBoardSheet>,
    );
    expect(view.container.querySelector('[style*="height: 473px"]')).not.toBeNull();
    view.cleanup();
  });
  it("uses 85 percent of usable height on wide screens", () => {
    layout.windowWidth = 700;
    const view = render(
      <MobileBoardSheet visible onClose={() => {}}>
        content
      </MobileBoardSheet>,
    );
    expect(view.container.querySelector('[style*="height: 649px"]')).not.toBeNull();
    view.cleanup();
    layout.windowWidth = 320;
  });
  it("gives the phone timeline an equal share and scrolls steering with the overview", () => {
    layout.width = 699;
    const view = render(
      <MobileBoardAdaptiveSplit
        overview={<span>overview</span>}
        detail={<span>detail</span>}
        footer={<span>footer</span>}
      />,
    );
    const measured = view.container.querySelector('[data-layout="yes"]') as HTMLElement;
    act(() => measured.click());
    const spanOf = (text: string) =>
      Array.from(view.container.querySelectorAll("span")).find((item) => item.textContent === text)!;
    // On a 62% phone sheet a content-sized overview scroll left the timeline 0pt high and the
    // 240pt steer block below them left the overview about 117pt (GOAT Dev iPhone, Release build).
    expect(view.container.textContent).toBe("overviewfooterdetail");
    const scroll = spanOf("overview").closest('[data-scroll="yes"]') as HTMLElement;
    expect(scroll.dataset.class).toBe("flex-1");
    expect(scroll.contains(spanOf("footer"))).toBe(true);
    expect((spanOf("detail").parentElement as HTMLElement).dataset.class).toBe("flex-1");
    layout.width = 700;
    act(() => measured.click());
    expect(view.container.textContent).toBe("overviewdetailfooter");
    const footer = spanOf("footer").closest('[data-scroll="yes"]') as HTMLElement;
    expect(footer.style.maxHeight).toBe("240px");
    expect(footer.contains(spanOf("overview"))).toBe(false);
    view.cleanup();
    layout.width = 699;
  });
  it("keeps a held draft and exposes its status", () => {
    const members = [{ memberId: "m-a", threadKey: "t-a", active: true }] as never;
    function Steer() {
      const [state, setState] = useState<BoardSteerState>({
        ...EMPTY_BOARD_STEER,
        drafts: { "m-a": "draft" },
      });
      return (
        <MobileBoardSteer
          members={members}
          controller={controller}
          disabled={false}
          state={state}
          update={(change) => setState(change)}
        />
      );
    }
    const view = render(<Steer />);
    act(() =>
      Array.from(view.container.querySelectorAll("button"))
        .find((item) => item.textContent === "Hold")!
        .click(),
    );
    expect(view.container.textContent).toContain("Sending is on hold. Your draft is saved.");
    expect(view.container.querySelector("input")?.value).toBe("draft");
    view.cleanup();
  });
  it("shows external text as plain text and reports missing jumps", () => {
    const view = render(<MobileBoardTimeline patch={base} jumpSeq={9} onShown={() => {}} />);
    expect(view.container.textContent).toContain("External content");
    expect(view.container.textContent).toContain("untrusted **text**");
    expect(view.container.textContent).toContain("This update is unavailable.");
    expect(view.container.querySelector("a")).toBeNull();
    view.cleanup();
  });
  it("uses the board divider translation context at the unread boundary", () => {
    layout.translations.length = 0;
    const patch = { ...base, summary: { ...base.summary, frozenNewAfterSeq: 1 } };
    const view = render(<MobileBoardTimeline patch={patch} jumpSeq={null} onShown={() => {}} />);
    expect(layout.translations).toContainEqual(["New", "boardDivider"]);
    expect(view.container.textContent).toContain("New");
    view.cleanup();
  });
  it("closes the sheet from its backdrop", () => {
    const onClose = vi.fn();
    const view = render(
      <MobileBoardSheet visible onClose={onClose}>
        content
      </MobileBoardSheet>,
    );
    const buttons = view.container.querySelectorAll('[aria-label="Close board"]');
    expect(buttons.length).toBe(2);
    act(() => (buttons[0] as HTMLElement).click());
    expect(onClose).toHaveBeenCalledOnce();
    view.cleanup();
  });
  it("scrolls to a measured event when its sequence is selected", () => {
    const view = render(<MobileBoardTimeline patch={base} jumpSeq={null} onShown={() => {}} />);
    const measured = view.container.querySelector('[data-layout="yes"]') as HTMLElement;
    act(() => measured.click());
    act(() => (view.container.querySelector('[aria-label="Go to #2"]') as HTMLElement).click());
    expect(layout.scrollTo).toHaveBeenCalledWith({ y: 120, animated: false });
    view.cleanup();
  });
  it("surfaces a plan conflict and retries by refreshing", async () => {
    const updatePlan = vi
      .fn()
      .mockResolvedValue({ ok: false, code: "plan_conflict", message: "conflict" });
    const retry = vi.fn();
    const view = render(
      <MobileBoardOverview patch={base} controller={{ ...controller, updatePlan, retry }} canOperate />,
    );
    const input = view.container.querySelector("input")!;
    await act(async () => {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
      setter.call(input, "next outcome");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => {
      Array.from(view.container.querySelectorAll("button"))
        .find((item) => item.textContent === "Add outcome")!
        .click();
    });
    expect(updatePlan).toHaveBeenCalledWith({
      expectedRevision: 0,
      goal: base.summary.goal,
      outcomes: [{ id: "new-id", text: "next outcome" }],
    });
    expect(view.container.textContent).toContain("The plan changed. Review it before saving.");
    act(() =>
      Array.from(view.container.querySelectorAll("button"))
        .find((item) => item.textContent === "Try again")!
        .click(),
    );
    expect(retry).toHaveBeenCalledOnce();
    view.cleanup();
  });
  it("disables plan editing for a tombstoned board", () => {
    const patch = { ...base, summary: { ...base.summary, tombstoned: true } };
    const view = render(<MobileBoardOverview patch={patch} controller={controller} canOperate />);
    expect(view.container.textContent).toContain("This board is read-only.");
    expect(view.container.querySelector("input")).toBeNull();
    view.cleanup();
  });
  it("hides outcome editing without operate permission", () => {
    const updatePlan = vi.fn();
    const view = render(<MobileBoardOverview patch={base} controller={{ ...controller, updatePlan }} canOperate={false} />);
    expect(view.container.querySelector('input')).toBeNull();
    expect(view.container.textContent).not.toContain('Add outcome');
    expect(updatePlan).not.toHaveBeenCalled();
    view.cleanup();
  });
});

it("shows projected outcomes, aliases and channel counts and filters the native timeline", () => {
  const patch = {
    ...base,
    channels: [{ name: "release", archived: false, eventCount: 1, attentionCount: 1 }, { name: "bugs", archived: true, eventCount: 0 }],
    outcomes: [{ id: "a", text: "Ship", status: "needs_you", latestSeq: 3, channel: "release", hostNames: ["linux"] }],
    members: [{ memberId: "m", active: true, alias: "qa", hostName: "linux", channels: ["release"], lastReadSeq: 2, status: "done", muted: true }],
    events: [...base.events, { seq: 3, eventId: "e3", channel: "release", author: { type: "member", memberId: "m" }, text: "Release update" }],
  } as unknown as BoardPatch;
  const select = vi.fn(), jump = vi.fn();
  const view = render(<MobileBoardOverview patch={patch} controller={controller} canOperate onJump={jump} onSelectChannel={select} />);
  for (const text of ["Needs you", "@linux", "@qa", "Done", "r#2", "#release"]) expect(view.container.textContent).toContain(text);
  act(() => Array.from(view.container.querySelectorAll("button")).find(b => b.textContent?.startsWith("#release"))!.click());
  expect(select).toHaveBeenCalledWith("release");
  act(() => view.container.querySelector<HTMLButtonElement>('[aria-label="Go to #3"]')!.click());
  expect(jump).toHaveBeenCalledWith(3);
  view.cleanup();
  const filtered = render(<MobileBoardTimeline patch={patch} selectedChannel="release" onShown={vi.fn()} jumpSeq={null} />);
  expect(filtered.container.textContent).toContain("Release update");
  expect(filtered.container.textContent).toContain("@qa");
  expect(filtered.container.textContent).not.toContain("untrusted");
  filtered.cleanup();
  const archived = render(<MobileBoardTimeline patch={patch} selectedChannel="bugs" onShown={vi.fn()} jumpSeq={null} />);
  expect(archived.container.textContent).toContain("#bugs is archived and read-only.");
  expect(archived.container.textContent).toContain("No updates in #bugs");
  archived.cleanup();
});
