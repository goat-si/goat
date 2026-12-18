// @vitest-environment jsdom
import type { PendingBackgroundWorkPresentation } from "@goat2/client-runtime/state/thread-execution";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

// The owner's screenshot: a child task waits while the host is unreachable and two agents run.
// React Native renders through react-dom here; the props a person perceives (role, label, size)
// are forwarded as DOM attributes so the assertions read like what VoiceOver and a thumb get.
type NativeProps = {
  readonly children?: ReactNode;
  readonly accessibilityLabel?: string;
  readonly accessibilityRole?: string;
  readonly accessibilityHint?: string;
  readonly className?: string;
  readonly disabled?: boolean;
  readonly hitSlop?: number | { readonly top?: number; readonly bottom?: number };
  readonly onPress?: () => void;
  readonly onPressIn?: () => void;
  readonly onPressOut?: () => void;
  readonly style?: unknown;
  readonly testID?: string;
};

function styleAttr(style: unknown): string | undefined {
  if (style === undefined || style === null) return undefined;
  const flat = Array.isArray(style) ? Object.assign({}, ...style.filter(Boolean)) : style;
  return JSON.stringify(flat);
}

vi.mock("react-native", () => ({
  Platform: {
    OS: "ios",
    select: (opts: { ios?: unknown; default?: unknown }) => opts.ios ?? opts.default,
  },
  View: (props: NativeProps) => (
    <div
      aria-label={props.accessibilityLabel}
      className={props.className}
      data-style={styleAttr(props.style)}
      data-testid={props.testID}
    >
      {props.children}
    </div>
  ),
  Text: (props: NativeProps) => <span className={props.className}>{props.children}</span>,
  Pressable: (props: NativeProps) => (
    <button
      aria-label={props.accessibilityLabel}
      aria-description={props.accessibilityHint}
      className={props.className}
      data-role={props.accessibilityRole}
      data-hit-slop={props.hitSlop === undefined ? undefined : JSON.stringify(props.hitSlop)}
      data-style={styleAttr(props.style)}
      disabled={props.disabled}
      onClick={props.onPress}
      onPointerDown={props.onPressIn}
      onPointerUp={props.onPressOut}
    >
      {props.children}
    </button>
  ),
  useWindowDimensions: () => ({ width: 375, height: 667 }),
}));

vi.mock("react-native-reanimated", () => ({
  default: {
    View: (props: NativeProps) => <div className={props.className}>{props.children}</div>,
    createAnimatedComponent: <T,>(Component: T) => Component,
  },
  Easing: { out: () => () => 0, cubic: () => 0 },
  FadeIn: {
    duration: () => ({
      delay: () => ({ reduceMotion: () => undefined }),
      reduceMotion: () => undefined,
    }),
  },
  FadeOut: { duration: () => ({ reduceMotion: () => undefined }) },
  LayoutAnimationConfig: ({ children }: { children?: ReactNode }) => <>{children}</>,
  ReduceMotion: { System: 0 },
  useAnimatedStyle: () => ({}),
  useReducedMotion: () => true,
  useSharedValue: <T,>(initial: T) => ({ value: initial, set: vi.fn() }),
  withTiming: <T,>(value: T) => value,
}));

vi.mock("expo-glass-effect", () => ({
  GlassContainer: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  GlassView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
}));
vi.mock("uniwind", () => ({ withUniwind: <T,>(Component: T) => Component }));
vi.mock("../../native/native-glass", () => ({ NATIVE_LIQUID_GLASS_SUPPORTED: false }));
vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: (props: { name: string; tintColorClassName?: string }) => (
    <span data-symbol={props.name} data-tint={props.tintColorClassName} />
  ),
}));
vi.mock("../../components/ui/AppActivityIndicator", () => ({
  AppActivityIndicator: () => <span data-spinner="true" />,
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: NativeProps) => <span className={props.className}>{props.children}</span>,
}));
vi.mock("../../components/ui/ControlPill", () => ({
  ControlPill: (props: { accessibilityLabel?: string; onPress?: () => void }) => (
    <button aria-label={props.accessibilityLabel} onClick={props.onPress} />
  ),
}));
vi.mock("../browser/browser-preview-button", () => ({ BrowserPreviewButton: () => null }));
vi.mock("../devices/device-preview-button", () => ({ DevicePreviewButton: () => null }));
vi.mock("./thread-work-log", () => ({
  ShimmeringWorkContent: (props: { label: string }) => <span>{props.label}</span>,
}));
vi.mock("./use-visible-second-clock", () => ({ useVisibleSecondClock: () => Date.now() }));
// floating-working-status's hooks reach the app state; this test only uses its pure status builder.
vi.mock("../../components/ui/Dialog", () => ({ alert: vi.fn(), confirm: vi.fn() }));
vi.mock("../../state/threads", () => ({ environmentThreadDetails: {} }));
vi.mock("../../state/orchestration", () => ({ orchestrationEnvironment: {} }));
vi.mock("../../state/use-atom-command", () => ({ useAtomCommand: () => vi.fn() }));

import { FloatingWorkingControl } from "./floating-working-control";
import { backgroundFloatingStatus } from "./floating-working-status";

const WAITING_ON_CHILD: PendingBackgroundWorkPresentation = {
  title: "Waiting for 1 task",
  waiting: true,
  items: [
    {
      taskId: "task-testflight",
      kind: "subagent",
      label: "TestFlight: GOAT 2 iOS production build",
      childThreadId: undefined,
    },
  ],
};

let cleanup: (() => void) | null = null;
beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
});
afterEach(() => {
  cleanup?.();
  cleanup = null;
});

async function renderCapsule(onStop = vi.fn(), options: { readonly agentsOnly?: boolean } = {}) {
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  await act(async () =>
    root.render(
      <FloatingWorkingControl
        colorScheme="dark"
        status={
          options.agentsOnly
            ? null
            : backgroundFloatingStatus({
                presentation: WAITING_ON_CHILD,
                canOperateThread: true,
                stopping: false,
                onOpen: vi.fn(),
                onStop,
              })
        }
        devicePreview={null}
        browserPreview={null}
        showScrollToEnd={false}
        onScrollToEnd={vi.fn()}
        agents={
          options.agentsOnly
            ? { label: "1/1", accessibilityLabel: "1 of 1 agents working" }
            : { label: "2/2", accessibilityLabel: "2 of 2 agents working" }
        }
        onOpenAgents={vi.fn()}
        queuedCount={0}
        onOpenQueue={vi.fn()}
      />,
    ),
  );
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
  };
  return container;
}

/** The pressable area a finger gets: the button's minimum box plus its hit slop. */
function hitSize(button: HTMLElement): { width: number; height: number } {
  const style = JSON.parse(button.dataset.style ?? "{}") as {
    minWidth?: number;
    minHeight?: number;
  };
  const slop = JSON.parse(button.dataset.hitSlop ?? "0") as
    | number
    | { top?: number; bottom?: number; left?: number; right?: number };
  const vertical = typeof slop === "number" ? slop * 2 : (slop.top ?? 0) + (slop.bottom ?? 0);
  const horizontal = typeof slop === "number" ? slop * 2 : (slop.left ?? 0) + (slop.right ?? 0);
  return { width: (style.minWidth ?? 0) + horizontal, height: (style.minHeight ?? 0) + vertical };
}

/** Rounded or tinted boxes drawn inside a capsule segment: each one reads as a pill in the pill. */
function nestedPills(segment: Element): Element[] {
  return [...segment.querySelectorAll("*")].filter((node) => {
    const className = node.getAttribute("class") ?? "";
    return className.includes("rounded-full") || className.includes("bg-subtle");
  });
}

describe("FloatingWorkingControl capsule (waiting on a child task, host offline)", () => {
  it("leads with one waiting status and shows the people icon only once", async () => {
    const view = await renderCapsule();

    expect(view.textContent).toContain("Waiting · TestFlight: GOAT 2 iOS production build");
    expect(view.querySelectorAll('[data-symbol="person.2"]')).toHaveLength(1);
    expect(view.querySelector('[data-symbol="hourglass"]')).not.toBeNull();
    // Segments are separated by spacing, not hairline dividers.
    expect(view.querySelectorAll('[class*="w-px"]')).toHaveLength(0);
  });

  // Owner report IMG_1049: the count sat in its own grey pill inside the glass capsule.
  it("renders the agent count flat inside the capsule with a spoken count", async () => {
    const view = await renderCapsule();

    const chip = view.querySelector<HTMLButtonElement>(
      'button[aria-label="2 of 2 agents working"]',
    );
    expect(chip).not.toBeNull();
    expect(chip?.dataset.role).toBe("button");
    expect(chip?.textContent).toBe("2/2");
    expect(chip?.querySelectorAll('[data-symbol="person.2"]')).toHaveLength(1);
    expect(nestedPills(chip as HTMLButtonElement)).toEqual([]);
    expect(chip?.className).not.toContain("rounded-full");
    expect(chip?.className).not.toContain("bg-subtle");
    expect(chip?.className).toContain("h-[44px]");
    const size = hitSize(chip as HTMLButtonElement);
    expect(size.height).toBeGreaterThanOrEqual(44);
    expect(size.width).toBeGreaterThanOrEqual(44);
  });

  it("shows a lone agent count as one capsule with no inner pill", async () => {
    const view = await renderCapsule(vi.fn(), { agentsOnly: true });

    const chip = view.querySelector<HTMLButtonElement>(
      'button[aria-label="1 of 1 agents working"]',
    );
    expect(chip?.textContent).toBe("1/1");
    expect(view.querySelectorAll('[class*="bg-subtle"]')).toHaveLength(0);
    for (const button of view.querySelectorAll("button")) {
      expect(nestedPills(button)).toEqual([]);
    }
  });

  it("makes Stop a neutral 44pt button that turns red only while pressed", async () => {
    const onStop = vi.fn();
    const view = await renderCapsule(onStop);

    const stop = view.querySelector<HTMLButtonElement>('button[aria-label="Stop background work"]');
    expect(stop).not.toBeNull();
    expect(stop?.dataset.role).toBe("button");
    const size = hitSize(stop as HTMLButtonElement);
    expect(size.height).toBeGreaterThanOrEqual(44);
    expect(size.width).toBeGreaterThanOrEqual(44);
    // A flat action in the capsule: no grey or red pill behind the label, pressed or not.
    expect(nestedPills(stop as HTMLButtonElement)).toEqual([]);
    expect(stop?.className).not.toContain("rounded-full");

    const label = () => stop?.querySelector("span");
    expect(label()?.textContent).toBe("Stop");
    expect(label()?.className).not.toContain("danger");

    await act(async () => {
      stop?.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true }));
    });
    expect(label()?.className).toContain("text-danger-foreground");
    expect(nestedPills(stop as HTMLButtonElement)).toEqual([]);
    expect(stop?.className).not.toContain("bg-danger");
    await act(async () => {
      stop?.dispatchEvent(new PointerEvent("pointerup", { bubbles: true }));
    });
    expect(label()?.className).not.toContain("danger");

    await act(async () => stop?.click());
    expect(onStop).toHaveBeenCalledTimes(1);
  });

  it("uses accent-prefixed tintColorClassName on every floating status icon for Android dark mode", async () => {
    const statuses = [
      { kind: "compacting" as const },
      {
        kind: "child-input" as const,
        label: "Approval needed",
        accessibilityLabel: "Approval needed",
        onPress: vi.fn(),
      },
      {
        kind: "held" as const,
        label: "Waiting to start",
        accessibilityLabel: "Waiting to start",
        onPress: vi.fn(),
      },
      {
        kind: "goal" as const,
        label: "Goal active",
        accessibilityLabel: "Goal active",
      },
      {
        kind: "preparing" as const,
        label: "Starting…",
      },
    ];

    for (const status of statuses) {
      const container = document.createElement("div");
      document.body.append(container);
      const root = createRoot(container);
      try {
        await act(async () =>
          root.render(
            <FloatingWorkingControl
              colorScheme="dark"
              status={status}
              devicePreview={null}
              browserPreview={null}
              showScrollToEnd={false}
              onScrollToEnd={vi.fn()}
              agents={null}
              onOpenAgents={vi.fn()}
              queuedCount={0}
              onOpenQueue={vi.fn()}
            />,
          ),
        );
        const symbols = [...container.querySelectorAll<HTMLElement>("[data-symbol]")];
        expect(symbols.length).toBeGreaterThan(0);
        for (const symbol of symbols) {
          expect(symbol.dataset.tint).toMatch(/^accent-/);
        }
      } finally {
        act(() => root.unmount());
        container.remove();
      }
    }
  });
});
