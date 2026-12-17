// @vitest-environment jsdom
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative } from "node:path";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

const harness = vi.hoisted(() => ({
  width: 1366,
  height: 1024,
  modalProps: [] as Array<Record<string, unknown>>,
  viewport: null as unknown,
}));

vi.mock("react-native", async () => {
  const { createElement } = await import("react");
  const toStyle = (style: unknown): unknown => (Array.isArray(style) ? Object.assign({}, ...style.flat().filter(Boolean)) : style);
  return {
    Modal: (props: Record<string, unknown> & { children?: ReactNode }) => {
      harness.modalProps.push(props);
      return createElement("div", { "data-testid": "modal" }, props.children);
    },
    View: (props: Record<string, unknown> & { children?: ReactNode }) =>
      createElement("div", { "data-testid": props.testID, "data-style": JSON.stringify(toStyle(props.style) ?? null) }, props.children),
    StyleSheet: { absoluteFill: { position: "absolute", top: 0, right: 0, bottom: 0, left: 0 } },
    useWindowDimensions: () => ({ width: harness.width, height: harness.height, scale: 2, fontScale: 1 }),
  };
});
vi.mock("react-native-safe-area-context", () => ({ useSafeAreaInsets: () => ({ top: 0, bottom: 0, left: 0, right: 0 }) }));
vi.mock("../../native/adaptive-layout-context", () => ({ useAdaptiveViewport: () => harness.viewport }));

import { deriveAdaptiveViewport } from "../../lib/adaptive-viewport";
import { AdaptiveOverlayFrame, AdaptiveSheetContainer, MODAL_SUPPORTED_ORIENTATIONS } from "./AdaptiveSheetContainer";

async function render(node: ReactNode) {
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () => root.render(node));
  return { container, unmount: () => act(async () => root.unmount()) };
}

const style = (element: Element | null) => JSON.parse(element?.getAttribute("data-style") ?? "null") as Record<string, unknown> | null;

describe("every Modal goes through AdaptiveSheetContainer", () => {
  it("leaves no raw React Native Modal in apps/mobile/src", () => {
    // The mobile package runs its tests from its own folder.
    const src = join(process.cwd(), "src");
    expect(statSync(join(src, "components/ui/AdaptiveSheetContainer.tsx")).isFile()).toBe(true);
    const offenders: string[] = [];
    const walk = (dir: string) => {
      for (const name of readdirSync(dir)) {
        const path = join(dir, name);
        if (statSync(path).isDirectory()) walk(path);
        else if (/\.tsx?$/.test(name) && !/\.test\.tsx?$/.test(name) && name !== "AdaptiveSheetContainer.tsx") {
          if (/<Modal\b/.test(readFileSync(path, "utf8"))) offenders.push(relative(src, path));
        }
      }
    };
    walk(src);
    expect(offenders).toEqual([]);
  });
});

describe("AdaptiveSheetContainer", () => {
  it("rotates with the app in both layouts and lays window sheets out across the window", async () => {
    harness.viewport = deriveAdaptiveViewport({ width: 1366, height: 1024, platform: "ios", isPad: true });
    harness.modalProps = [];
    const view = await render(
      <>
        <AdaptiveSheetContainer visible>
          <span>column</span>
        </AdaptiveSheetContainer>
        <AdaptiveSheetContainer visible transparent layout="window">
          <span>window</span>
        </AdaptiveSheetContainer>
      </>,
    );
    try {
      expect(harness.modalProps.map((props) => props.supportedOrientations)).toEqual([MODAL_SUPPORTED_ORIENTATIONS, MODAL_SUPPORTED_ORIENTATIONS]);
      const [column, window] = [...view.container.querySelectorAll('[data-testid="modal"]')];
      // A 1366-wide window: the form column is a centered 560.
      expect(style(column?.querySelector('[data-testid="adaptive-sheet-column"]') ?? null)).toMatchObject({ width: 560, marginLeft: 403 });
      expect(window?.querySelector('[data-testid="adaptive-sheet-column"]')).toBeNull();
    } finally {
      await view.unmount();
    }
  });

  it("keeps an overlay card on one side of a spanned Surface Duo gap and whole on a tablet", async () => {
    harness.width = 1114;
    harness.height = 720;
    harness.viewport = deriveAdaptiveViewport({
      width: 1114,
      height: 720,
      platform: "android",
      fold: { bounds: { x: 540, y: 0, width: 34, height: 720 }, axis: "vertical", state: "flat", isSeparating: true, occlusion: "full" },
    });
    const view = await render(<AdaptiveOverlayFrame><span>card</span></AdaptiveOverlayFrame>);
    try {
      expect(style(view.container.querySelector('[data-testid="adaptive-overlay-frame"]'))).toMatchObject({ position: "absolute", left: 574, width: 540, top: 0, bottom: 0 });
    } finally {
      await view.unmount();
    }
    harness.width = 1366;
    harness.viewport = deriveAdaptiveViewport({ width: 1366, height: 1024, platform: "ios", isPad: true });
    const flat = await render(<AdaptiveOverlayFrame><span>card</span></AdaptiveOverlayFrame>);
    try {
      expect(style(flat.container.querySelector('[data-testid="adaptive-overlay-frame"]'))).toEqual({ position: "absolute", top: 0, bottom: 0, left: 0, right: 0 });
    } finally {
      await flat.unmount();
    }
  });
});
