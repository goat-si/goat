// @vitest-environment jsdom
import { act, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";
vi.mock("@legendapp/list/react-native", () => ({ LegendList: ({ renderItem }: { renderItem: () => ReactNode }) => createElement("div", null, renderItem()) }));
vi.mock("react-native", () => ({
  Animated: { Value: class {}, View: ({ children }: { children?: ReactNode }) => createElement("div", null, children), timing: () => ({}), sequence: () => ({}), loop: () => ({ start: () => {}, stop: () => {} }) },
  Platform: { OS: "ios" },
  KeyboardAvoidingView: ({ children }: { children?: ReactNode }) => createElement("div", null, children),
  ScrollView: ({ children }: { children?: ReactNode }) => createElement("div", null, children),
  Image: () => null,
  TextInput: () => createElement("textarea"),
  AppState: { addEventListener: () => ({ remove: () => {} }) },
  View: ({ children }: { children?: ReactNode }) => createElement("div", null, children),
  Pressable: ({ children, onPress, accessibilityLabel }: { children?: ReactNode; onPress?: () => void; accessibilityLabel?: string }) => createElement("button", { onClick: onPress, "aria-label": accessibilityLabel }, children),
  Switch: ({ value, onValueChange, accessibilityLabel }: { value?: boolean; onValueChange?: (v: boolean) => void; accessibilityLabel?: string }) => createElement("input", { type: "checkbox", checked: Boolean(value), "aria-label": accessibilityLabel, onChange: () => onValueChange?.(!value) }),
  FlatList: ({ renderItem }: { renderItem: () => ReactNode }) => createElement("div", null, renderItem()),
}));
vi.mock("@react-navigation/native", () => ({ useNavigation: () => ({ goBack: vi.fn() }), useFocusEffect: () => {} }));
vi.mock("react-native-keyboard-controller", () => ({ KeyboardAvoidingView: ({ children }: { children?: ReactNode }) => createElement("div", null, children), useKeyboardState: (select: (state: { isVisible: boolean }) => unknown) => select({ isVisible: false }) }));
vi.mock("react-native-safe-area-context", () => ({ SafeAreaView: ({ children }: { children?: ReactNode }) => createElement("div", null, children), useSafeAreaInsets: () => ({ bottom: 0 }) }));
vi.mock("../../components/ui/AppText", () => ({ AppText: ({ children }: { children?: ReactNode }) => createElement("span", null, children) }));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../i18n/safeGT", () => ({ useSafeGT: () => (value: string) => value }));
vi.mock("../settings/settings-navigation", () => ({ openSettings: vi.fn() }));
vi.mock("expo-file-system", () => ({ File: class {} }));
vi.mock("../../components/ui/Menu", () => ({ Menu: ({ children }: { children?: ReactNode }) => createElement("div", null, children) }));
vi.mock("../../components/ui/Sheet", () => ({ Sheet: ({ children }: { children?: ReactNode }) => createElement("div", null, children) }));
vi.mock("../../lib/composerImages", () => ({ pickComposerImages: vi.fn() }));
vi.mock("../../lib/environmentMediaUri", () => ({ useEnvironmentMediaUri: () => ({ uri: null }) }));
vi.mock("../../connection/penHttpTunnel", () => ({ PEN_HTTP_HOST: "pen.invalid" }));
vi.mock("./MobileMediaViewer", () => ({ MobileMediaViewer: () => null }));
vi.mock("./MobileMediaTile", () => ({ MobileMediaTile: ({ item }: { item: { id: string } }) => createElement("div", { "data-testid": `tile-${item.id}` }) }));
vi.mock("./useMobileMediaStudio", () => ({ useMobileMediaStudio: () => activeController }));
import { EMPTY_MEDIA_STUDIO_DRAFT } from "@goat2/client";
import { MobileMediaStudioScreen } from "./MobileMediaStudioScreen";
import type { MobileMediaStudioController } from "./useMobileMediaStudio";
let activeController: MobileMediaStudioController;
let container: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
beforeEach(() => { (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true; container = document.createElement("div"); document.body.append(container); root = createRoot(container); });
afterEach(() => { act(() => root.unmount()); container.remove(); });
function render(items: unknown[], pending: unknown[]) {
  const controller = { environmentId: "host", draft: { ...EMPTY_MEDIA_STUDIO_DRAFT, prompt: "hello" }, capabilities: { status: "ready", data: { models: [{ modelId: "test", displayName: "Test", configured: true, operations: ["generate_image"], aspectRatios: ["1:1"], resolutions: [], durationsSeconds: [] }] } }, generate: vi.fn(), state: { filter: "all", items, pending, status: "ready", error: null }, store: { setFilter: vi.fn(), cancel: vi.fn(), getState: () => ({ status: "ready" }), refreshIfStale: vi.fn() }, setDraft: vi.fn() } as unknown as MobileMediaStudioController;
  activeController = controller;
  act(() => root.render(createElement(MobileMediaStudioScreen, { route: { key: "test", name: "MediaStudio", params: { environmentId: "host" } } } as never)));
}
it("shows filters, each item and a cancelable pending job", () => {
  render([{ id: "one" }, { id: "two" }], [{ id: "pending", prompt: "Scene", status: "running", startedAtMs: Date.now(), aspectRatio: "1:1" }]);
  for (const label of ["All", "Images", "Videos", "Saved", "Cancel", "Generate"]) expect(container.querySelector(`[aria-label="${label}"]`) || container.textContent?.includes(label)).toBeTruthy();
  expect(container.querySelectorAll('[data-testid^="tile-"]').length).toBe(2);
});
it("shows the empty state and three prompt starters", () => {
  render([], []);
  for (const label of ["No media", "Quiet landscape", "Paper sculpture", "Night city"]) expect(container.textContent).toContain(label);
});
