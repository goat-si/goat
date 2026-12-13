// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";
import type { MediaLibraryItem } from "@goat2/client";
import { EnvironmentId } from "@goat2/contracts";

const viewerHarness = vi.hoisted(() => ({
  insets: { top: 0, bottom: 0, left: 0, right: 0 },
  width: 360,
  reduceMotion: false,
  modalProps: [] as Array<Record<string, unknown>>,
  scrollProps: [] as Array<Record<string, unknown>>,
  gestures: [] as Array<{ kind: string; handlers: Record<string, (event?: unknown) => void> }>,
}));

vi.mock("react-native", () => ({
  View: ({ children, style }: { children?: ReactNode; style?: unknown }) => (
    <div data-style={style ? JSON.stringify(style) : undefined}>{children}</div>
  ),
  Modal: ({ children, ...props }: { children?: ReactNode }) => {
    viewerHarness.modalProps.push(props);
    return <div>{children}</div>;
  },
  ScrollView: ({ children, ...props }: { children?: ReactNode }) => {
    viewerHarness.scrollProps.push(props);
    return <div>{children}</div>;
  },
  Pressable: ({
    children,
    accessibilityLabel,
    onPress,
  }: {
    children?: ReactNode;
    accessibilityLabel?: string;
    onPress?: () => void;
  }) => (
    <button aria-label={accessibilityLabel} onClick={onPress}>
      {children}
    </button>
  ),
  Alert: { alert: vi.fn() },
  useWindowDimensions: () => ({ width: viewerHarness.width }),
}));
vi.mock("expo-image", () => ({ Image: () => <img alt="" /> }));
vi.mock("expo-clipboard", () => ({ setStringAsync: vi.fn() }));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => viewerHarness.insets,
}));
vi.mock("react-native-gesture-handler", () => {
  const gesture = (kind: string) => () => {
    const entry = { kind, handlers: {} as Record<string, (event?: unknown) => void> };
    viewerHarness.gestures.push(entry);
    const chain: Record<string, unknown> = new Proxy(
      {},
      {
        get: (_target, name: string) => (handler: unknown) => {
          if (name.startsWith("on") && typeof handler === "function") {
            entry.handlers[name] = handler as (event?: unknown) => void;
          }
          return chain;
        },
      },
    );
    return chain;
  };
  return {
    Gesture: {
      Pinch: gesture("pinch"),
      Pan: gesture("pan"),
      Tap: gesture("tap"),
      Simultaneous: gesture("simultaneous"),
    },
    GestureDetector: ({ children }: { children?: ReactNode }) => <>{children}</>,
  };
});
vi.mock("react-native-reanimated", async () => {
  const React = await vi.importActual<typeof import("react")>("react");
  const chainable = () => {
    const obj: Record<string, unknown> = {};
    obj.duration = () => obj;
    obj.delay = () => obj;
    obj.reduceMotion = () => obj;
    return obj;
  };
  return {
    default: { View: ({ children }: { children?: ReactNode }) => <div>{children}</div> },
    Easing: { bezier: () => () => 0 },
    Extrapolation: { CLAMP: "clamp" },
    ReduceMotion: { System: "system" },
    FadeIn: chainable(),
    FadeOut: chainable(),
    interpolate: (value: number) => value,
    useReducedMotion: () => viewerHarness.reduceMotion,
    // Shared values live as long as the component, as in Reanimated.
    useSharedValue: (initial: number) => {
      const ref = React.useRef<{ value: number; set: (next: number) => void } | null>(null);
      if (!ref.current) {
        const sv = {
          value: initial,
          set(next: number) {
            sv.value = next;
          },
        };
        ref.current = sv;
      }
      return ref.current;
    },
    useAnimatedStyle: () => ({}),
    withSpring: (value: number) => value,
    withTiming: (value: number, _config?: unknown, callback?: (finished?: boolean) => void) => {
      callback?.(true);
      return value;
    },
    runOnJS:
      (fn: (...args: unknown[]) => void) =>
      (...args: unknown[]) =>
        fn(...args),
  };
});
vi.mock("../../components/MediaVideoPlayer", () => ({ MediaVideoPlayer: () => <div>video</div> }));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
}));
vi.mock("../../i18n/safeGT", () => ({ useSafeGT: () => (s: string) => s }));
vi.mock("../../lib/environmentMediaUri", () => ({
  useEnvironmentMediaUri: () => ({ uri: "file://media" }),
}));
vi.mock("../../connection/penHttpTunnel", () => ({ PEN_HTTP_HOST: "pen.invalid" }));
vi.mock("./mobileMediaShare", () => ({ shareMobileMedia: vi.fn() }));
import { MobileMediaViewer, clampZoomOffset } from "./MobileMediaViewer";
Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
const base = {
  id: "a",
  kind: "image",
  prompt: "A prompt",
  model: "model-a",
  createdAtMs: 1,
  fileName: "a.png",
  url: "/api/media-gen/file/test",
} as MediaLibraryItem;
function render(
  item: MediaLibraryItem,
  source?: MediaLibraryItem,
  items: ReadonlyArray<MediaLibraryItem> = [item],
  onClose: () => void = () => {},
) {
  const host = document.createElement("div");
  const root = createRoot(host);
  act(() =>
    root.render(
      <MobileMediaViewer
        environmentId={EnvironmentId.make("e")}
        items={items}
        initialId={item.id}
        findItem={() => source}
        onClose={onClose}
        onToggleSaved={() => {}}
        onDelete={() => {}}
        onEdit={() => {}}
        onReuse={() => {}}
      />,
    ),
  );
  return { host, close: () => act(() => root.unmount()) };
}
describe("media viewer", () => {
  it("shows image actions and information", () => {
    const { host, close } = render(base);
    for (const label of ["Share", "Favorite", "Edit", "Reuse", "Copy", "Delete"])
      expect(host.querySelector(`[aria-label="${label}"]`)).not.toBeNull();
    expect(host.textContent).not.toContain("Before");
    act(() => (host.querySelector('[aria-label="Info"]') as HTMLButtonElement).click());
    expect(host.textContent).toContain("A prompt");
    expect(host.textContent).toContain("model-a");
    close();
  });
  it("shows comparison only for a resolved source and hides edit on video", () => {
    const { host, close } = render(
      { ...base, kind: "video", sourceItemId: "source" },
      { ...base, id: "source" },
    );
    expect(host.querySelector('[aria-label="Edit"]')).toBeNull();
    expect(host.textContent).toContain("Before");
    expect(host.textContent).toContain("After");
    close();
  });
  it("goes edge to edge on Android and keeps every page inside the side insets", () => {
    viewerHarness.insets = { top: 24, bottom: 48, left: 30, right: 16 };
    viewerHarness.width = 400;
    viewerHarness.modalProps.length = 0;
    const { host, close } = render(base);
    expect(viewerHarness.modalProps.at(-1)).toMatchObject({
      statusBarTranslucent: true,
      navigationBarTranslucent: true,
    });
    const styles = [...host.querySelectorAll("[data-style]")].map((node) =>
      JSON.parse(node.getAttribute("data-style") ?? "{}"),
    );
    expect(styles).toContainEqual({
      paddingTop: 24,
      paddingBottom: 48,
      paddingLeft: 30,
      paddingRight: 16,
    });
    // Pages match the inset-padded pager, so paging and scrollTo land on whole items.
    expect(styles).toContainEqual({ width: 354, flex: 1 });
    expect(styles).not.toContainEqual({ width: 400, flex: 1 });
    close();
    viewerHarness.insets = { top: 0, bottom: 0, left: 0, right: 0 };
    viewerHarness.width = 360;
  });
  it("mounts only the open item and its neighbours", () => {
    const items = Array.from({ length: 9 }, (_, index) => ({ ...base, id: `m${index}` }));
    const { host, close } = render(items[4]!, undefined, items);
    expect(host.querySelectorAll("img")).toHaveLength(3);
    close();
  });
  it("stops paging while an image is zoomed so a drag pans it", () => {
    viewerHarness.gestures.length = 0;
    viewerHarness.scrollProps.length = 0;
    const { close } = render(base);
    expect(viewerHarness.scrollProps.at(-1)?.scrollEnabled).toBe(true);
    expect(viewerHarness.gestures.some((gesture) => gesture.kind === "pan")).toBe(true);
    const pinch = viewerHarness.gestures.findLast((gesture) => gesture.kind === "pinch")!;
    act(() => {
      pinch.handlers.onUpdate?.({ scale: 2 });
      pinch.handlers.onFinalize?.();
    });
    expect(viewerHarness.scrollProps.at(-1)?.scrollEnabled).toBe(false);
    const tap = viewerHarness.gestures.findLast((gesture) => gesture.kind === "tap")!;
    act(() => tap.handlers.onEnd?.());
    expect(viewerHarness.scrollProps.at(-1)?.scrollEnabled).toBe(true);
    close();
  });
  it("double-tap zoom toggles zoomed state cleanly when unzoomed", () => {
    viewerHarness.gestures.length = 0;
    viewerHarness.scrollProps.length = 0;
    const { close } = render(base);
    const tap = viewerHarness.gestures.findLast((gesture) => gesture.kind === "tap")!;
    act(() => tap.handlers.onEnd?.());
    expect(viewerHarness.scrollProps.at(-1)?.scrollEnabled).toBe(false);
    act(() => tap.handlers.onEnd?.());
    expect(viewerHarness.scrollProps.at(-1)?.scrollEnabled).toBe(true);
    close();
  });
  it("supports pull-to-dismiss past threshold", () => {
    viewerHarness.gestures.length = 0;
    const onClose = vi.fn();
    const { close } = render(base, undefined, [base], onClose);
    const dismissPan = viewerHarness.gestures.findLast((gesture) => gesture.kind === "pan")!;
    act(() => {
      dismissPan.handlers.onUpdate?.({ translationY: 160 });
      dismissPan.handlers.onEnd?.({ translationY: 160, velocityY: 200 });
    });
    expect(onClose).toHaveBeenCalledTimes(1);
    close();
  });
  it("resets dismiss state on cancelled pull gesture and guards against duplicate close calls", () => {
    viewerHarness.gestures.length = 0;
    const onClose = vi.fn();
    const { host, close } = render(base, undefined, [base], onClose);
    const dismissPan = viewerHarness.gestures.findLast((gesture) => gesture.kind === "pan")!;
    act(() => {
      dismissPan.handlers.onStart?.();
      dismissPan.handlers.onUpdate?.({ translationY: 60 });
      dismissPan.handlers.onFinalize?.();
    });
    expect(onClose).not.toHaveBeenCalled();
    const closeBtn = host.querySelector('[aria-label="Close"]') as HTMLButtonElement;
    act(() => {
      closeBtn.click();
      closeBtn.click();
    });
    expect(onClose).toHaveBeenCalledTimes(1);
    close();
  });
  it("frees paging when Before/After replaces a zoomed image", () => {
    viewerHarness.gestures.length = 0;
    viewerHarness.scrollProps.length = 0;
    const { host, close } = render({ ...base, sourceItemId: "source" }, { ...base, id: "source" });
    const pinch = viewerHarness.gestures.findLast((gesture) => gesture.kind === "pinch")!;
    act(() => {
      pinch.handlers.onUpdate?.({ scale: 2 });
      pinch.handlers.onFinalize?.();
    });
    expect(viewerHarness.scrollProps.at(-1)?.scrollEnabled).toBe(false);
    const toggle = (label: string) =>
      [...host.querySelectorAll("button")].find((button) => button.textContent === label)!;
    act(() => toggle("Before").click());
    act(() => toggle("After").click());
    expect(viewerHarness.scrollProps.at(-1)?.scrollEnabled).toBe(true);
    close();
  });
  it("keeps a zoomed image covering its frame while panning", () => {
    expect(clampZoomOffset(500, 2, 300)).toBe(150);
    expect(clampZoomOffset(-500, 2, 300)).toBe(-150);
    expect(clampZoomOffset(40, 2, 300)).toBe(40);
    expect(clampZoomOffset(80, 1, 300)).toBe(0);
  });
});
