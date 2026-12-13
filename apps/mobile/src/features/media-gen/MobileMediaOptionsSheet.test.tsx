// @vitest-environment jsdom
import { act, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

const harness = vi.hoisted(() => ({ scrollProps: [] as Array<Record<string, unknown>> }));
vi.mock("react-native", () => ({
  View: ({ children }: { children?: ReactNode }) => createElement("div", null, children),
  ScrollView: ({ children, ...props }: { children?: ReactNode }) => {
    harness.scrollProps.push(props);
    return createElement("div", { "data-scroll": "" }, children);
  },
  Pressable: (p: {
    children?: ReactNode;
    onPress?: () => void;
    accessibilityLabel?: string;
    accessibilityState?: { selected?: boolean };
  }) =>
    createElement(
      "button",
      {
        onClick: p.onPress,
        "aria-label": p.accessibilityLabel,
        "aria-selected": p.accessibilityState?.selected ? "true" : "false",
      },
      p.children,
    ),
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children }: { children?: ReactNode }) => createElement("span", null, children),
}));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../components/ui/Sheet", () => ({
  Sheet: ({ children, title }: { children?: ReactNode; title: string }) =>
    createElement("section", { "aria-label": title }, children),
}));
vi.mock("../../i18n/safeGT", () => ({
  useSafeGT: () => (s: string, options?: Record<string, unknown>) =>
    options ? s.replace(/\{(\w+)\}/g, (_, k: string) => String(options[k] ?? "")) : s,
}));

import { EMPTY_MEDIA_STUDIO_DRAFT } from "@goat2/client";
import { MobileMediaOptionsSheet, type MobileMediaOption } from "./MobileMediaOptionsSheet";
import type { MobileMediaStudioController } from "./useMobileMediaStudio";

const model = { modelId: "m", displayName: "Model M", configured: true, operations: ["generate_image", "generate_video", "edit_image"], aspectRatios: ["1:1"], resolutions: ["720p"], durationsSeconds: [6] };
let container: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
let controller: MobileMediaStudioController;
const onClose = vi.fn();

function render(option: MobileMediaOption) {
  act(() => root.render(createElement(MobileMediaOptionsSheet, { controller, option, onClose })));
}

beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  harness.scrollProps.length = 0;
  onClose.mockReset();
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  controller = {
    draft: { ...EMPTY_MEDIA_STUDIO_DRAFT, mode: "video" },
    capabilities: { status: "ready", data: { models: [model] }, error: null },
    setDraft: vi.fn((next) => {
      (controller as { draft: typeof controller.draft }).draft = typeof next === "function" ? next(controller.draft) : next;
    }),
  } as unknown as MobileMediaStudioController;
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe("media options sheet", () => {
  it("lists every mode, the first one too, in content that clears the iOS sheet header", () => {
    render("mode");
    const labels = [...container.querySelectorAll("[data-scroll] button")].map((b) => b.getAttribute("aria-label"));
    expect(labels).toEqual(["Image", "Video", "Edit"]);
    expect(harness.scrollProps.at(-1)).toMatchObject({ contentInsetAdjustmentBehavior: "automatic" });
    act(() => (container.querySelector('button[aria-label="Image"]') as HTMLButtonElement).click());
    expect(controller.draft.mode).toBe("image");
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("insets the model list below the header as well", () => {
    render("model");
    expect(container.textContent).toContain("Model M");
    expect(harness.scrollProps.at(-1)).toMatchObject({ contentInsetAdjustmentBehavior: "automatic" });
  });

  it("marks the active ratio and renders orientation descriptors", () => {
    render("ratio");
    const square = container.querySelector('button[aria-label="1:1"]');
    expect(square?.getAttribute("aria-selected")).toBe("true");
    expect(square?.textContent).toContain("Square");
  });
});
