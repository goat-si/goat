// @vitest-environment jsdom
import { createElement, act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

const capsuleHarness = vi.hoisted(() => ({ bottomInset: 0, keyboardVisible: false }));
vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  View: ({ children, style }: { children?: ReactNode; style?: unknown }) => createElement("div", { "data-style": style ? JSON.stringify(style) : undefined }, children),
  KeyboardAvoidingView: ({ children }: { children?: ReactNode }) => createElement("div", null, children),
  ScrollView: ({ children }: { children?: ReactNode }) => createElement("div", null, children),
  Image: () => null,
  TextInput: (p: { value: string; onChangeText: (v: string) => void }) => createElement("textarea", { value: p.value, onChange: e => p.onChangeText((e.currentTarget as HTMLTextAreaElement).value) }),
  Pressable: (p: { children?: ReactNode; onPress?: () => void; accessibilityLabel?: string; disabled?: boolean }) => createElement("button", { onClick: p.onPress, "aria-label": p.accessibilityLabel, disabled: p.disabled }, p.children),
}));
vi.mock("expo-file-system", () => ({ File: class {} }));
vi.mock("react-native-safe-area-context", () => ({ useSafeAreaInsets: () => ({ bottom: capsuleHarness.bottomInset }) }));
vi.mock("react-native-keyboard-controller", () => ({ useKeyboardState: (select: (state: { isVisible: boolean }) => unknown) => select({ isVisible: capsuleHarness.keyboardVisible }) }));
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
    default: { View: ({ children }: { children?: ReactNode }) => createElement("div", null, children) },
    Easing: { bezier: () => () => 0 },
    ReduceMotion: { System: "system" },
    FadeIn: chainable(),
    useReducedMotion: () => false,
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
  };
});
vi.mock("../../components/ui/AppText", () => ({ AppText: ({ children }: { children?: ReactNode }) => createElement("span", null, children) }));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../components/ui/Menu", () => ({ Menu: ({ children }: { children?: ReactNode }) => createElement("div", null, children) }));
vi.mock("../../components/ui/Sheet", () => ({ Sheet: ({ children }: { children?: ReactNode }) => createElement("div", null, children) }));
vi.mock("../../i18n/safeGT", () => ({
  useSafeGT: () => (s: string, options?: Record<string, unknown>) =>
    options ? s.replace(/\{(\w+)\}/g, (_, k: string) => String(options[k] ?? "")) : s,
}));
vi.mock("../../lib/composerImages", () => ({ pickComposerImages: vi.fn() }));
vi.mock("../../lib/environmentMediaUri", () => ({ useEnvironmentMediaUri: (_: unknown, uri: string) => ({ uri }) }));
vi.mock("../../connection/penHttpTunnel", () => ({ PEN_HTTP_HOST: "pen.invalid" }));

import { EMPTY_MEDIA_STUDIO_DRAFT } from "@goat2/client";
import { MobileMediaPromptCapsule } from "./MobileMediaPromptCapsule";
import { mediaRatioGlyphSize } from "./mediaRatioGlyph";
import type { MobileMediaStudioController } from "./useMobileMediaStudio";

const model = { modelId: "test", displayName: "Test", configured: true, operations: ["generate_image", "generate_video", "edit_image"], aspectRatios: ["1:1", "16:9"], resolutions: ["720p"], durationsSeconds: [6] };
let container: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
let controller: MobileMediaStudioController;
async function render() { await act(() => root.render(createElement(MobileMediaPromptCapsule, { controller, onConnectKey: vi.fn(), onPickFromLibrary: vi.fn() }))); }
function click(label: string) { const button = [...container.querySelectorAll("button")].find(b => b.getAttribute("aria-label") === label || b.textContent === label); if (!button) throw new Error(`missing ${label}`); act(() => button.click()); }
beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  container = document.createElement("div"); document.body.append(container); root = createRoot(container);
  controller = { environmentId: "test", draft: { ...EMPTY_MEDIA_STUDIO_DRAFT, prompt: "hello" }, capabilities: { status: "ready", data: { models: [model] }, error: null }, generate: vi.fn(() => ({ ok: true })), setDraft: vi.fn((next) => { (controller as { draft: typeof controller.draft }).draft = typeof next === "function" ? next(controller.draft) : next; }), addReferenceBytes: vi.fn() } as unknown as MobileMediaStudioController;
});
afterEach(() => { act(() => root.unmount()); container.remove(); });
describe("media prompt capsule", () => {
  it("clears the One UI navigation bar, and sits right on the keyboard when it is open", async () => {
    const bottomPadding = () => JSON.parse(container.querySelector("[data-style]")!.getAttribute("data-style")!).paddingBottom;
    capsuleHarness.bottomInset = 48;
    capsuleHarness.keyboardVisible = false;
    await render();
    expect(bottomPadding()).toBe(48);
    // The keyboard-avoiding view already lifts the capsule by the whole keyboard, which covers the bar.
    capsuleHarness.keyboardVisible = true;
    await render();
    expect(bottomPadding()).toBe(8);
    capsuleHarness.bottomInset = 0;
    capsuleHarness.keyboardVisible = false;
    await render();
    expect(bottomPadding()).toBe(8);
  });
  it("shows image and video options", async () => { await render(); expect(container.textContent).toContain("Image"); expect(container.textContent).toContain("720p"); expect(container.textContent).toContain("1"); controller.setDraft(d => ({ ...d, mode: "video" })); await render(); expect(container.textContent).toContain("Video"); expect(container.textContent).toContain("6s"); });
  it("offers key connection when unconfigured", async () => { (controller as unknown as { capabilities: unknown }).capabilities = { status: "ready", data: { models: [{ ...model, configured: false }] }, error: null }; await render(); expect(container.textContent).toContain("Connect key"); expect(container.textContent).not.toContain("720p"); });
  it("shows only configured models grouped by route and unlocks BYOS CLI without BYOK key", async () => {
    (controller as unknown as { capabilities: unknown }).capabilities = {
      status: "ready",
      data: {
        models: [
          { ...model, provider: "codex_cli", modelId: "codex-cli-image", displayName: "Codex CLI Image", routeKind: "byos_cli", configured: true },
          { ...model, provider: "openai", modelId: "gpt-off", displayName: "Hidden Off Model", routeKind: "byok", configured: false },
        ],
      },
      error: null,
    };
    await render();
    expect(container.textContent).toContain("Codex CLI Image");
    expect(container.textContent).not.toContain("Connect key");
    click("Codex CLI Image");
    expect(container.textContent).toContain("Subscription CLI");
    expect(container.textContent).not.toContain("Hidden Off Model");
  });
  it("demands explicit model choice instead of silently switching when selected provider is disabled", async () => {
    (controller as unknown as { draft: typeof controller.draft }).draft = {
      ...EMPTY_MEDIA_STUDIO_DRAFT,
      prompt: "minimal desk",
      provider: "codex_cli",
      modelId: "codex-cli-image",
    };
    (controller as unknown as { capabilities: unknown }).capabilities = {
      status: "ready",
      data: {
        models: [
          { ...model, provider: "codex_cli", modelId: "codex-cli-image", displayName: "Codex CLI Image", routeKind: "byos_cli", configured: false },
          { ...model, provider: "openai", modelId: "gpt-image-2.6-sunburst", displayName: "GPT Image 2.6", routeKind: "byok", configured: true },
        ],
      },
      error: null,
    };
    await render();
    expect(container.textContent).toContain("Choose model");
    expect(container.textContent).not.toContain("GPT Image 2.6");
    const genBtn = [...container.querySelectorAll("button")].find(b => b.getAttribute("aria-label") === "Generate");
    expect(genBtn?.disabled).toBe(true);
  });
  it("updates ratio and generates", async () => { await render(); click("1:1"); click("16:9"); expect(controller.draft.aspectRatio).toBe("16:9"); click("Generate"); expect(controller.generate).toHaveBeenCalledOnce(); });
  it("sizes ratio glyphs", () => { expect(mediaRatioGlyphSize("16:9", 16)).toEqual({ width: 16, height: 9 }); expect(mediaRatioGlyphSize("bad", 16)).toEqual({ width: 16, height: 16 }); });
});
