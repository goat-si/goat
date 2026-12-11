// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";
import type { MediaLibraryItem } from "@goat2/client";
import { EnvironmentId } from "@goat2/contracts";

vi.mock("react-native", () => ({
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Modal: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  ScrollView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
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
  useWindowDimensions: () => ({ width: 360 }),
}));
vi.mock("expo-image", () => ({ Image: () => <div /> }));
vi.mock("expo-clipboard", () => ({ setStringAsync: vi.fn() }));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, bottom: 0 }),
}));
vi.mock("react-native-gesture-handler", () => {
  const gesture = () => {
    const chain = { onUpdate: () => chain, onEnd: () => chain, numberOfTaps: () => chain };
    return chain;
  };
  return {
    Gesture: { Pinch: gesture, Tap: gesture, Simultaneous: gesture },
    GestureDetector: ({ children }: { children?: ReactNode }) => <>{children}</>,
  };
});
vi.mock("react-native-reanimated", () => ({
  default: { View: ({ children }: { children?: ReactNode }) => <div>{children}</div> },
  useSharedValue: (value: number) => ({ value }),
  useAnimatedStyle: () => ({}),
}));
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
import { MobileMediaViewer } from "./MobileMediaViewer";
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
function render(item: MediaLibraryItem, source?: MediaLibraryItem) {
  const host = document.createElement("div");
  const root = createRoot(host);
  act(() =>
    root.render(
      <MobileMediaViewer
        environmentId={EnvironmentId.make("e")}
        items={[item]}
        initialId={item.id}
        findItem={() => source}
        onClose={() => {}}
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
});
