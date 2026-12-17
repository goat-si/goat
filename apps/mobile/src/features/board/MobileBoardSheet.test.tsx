// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

const harness = vi.hoisted(() => ({ viewport: null as unknown, os: "ios" as "ios" | "android", width: 1366, height: 1024 }));

vi.mock("react-native", async () => {
  const { createElement } = await import("react");
  const flat = (style: unknown): unknown => (Array.isArray(style) ? Object.assign({}, ...style.flat().filter(Boolean)) : style);
  const view = (props: Record<string, unknown> & { children?: ReactNode }) =>
    createElement("div", { "data-testid": props.testID, "data-style": JSON.stringify(flat(props.style) ?? null) }, props.children);
  return {
    Modal: (props: { children?: ReactNode }) => createElement("div", null, props.children),
    KeyboardAvoidingView: (props: Record<string, unknown> & { children?: ReactNode }) =>
      createElement(
        "div",
        { "data-testid": props.testID, "data-behavior": props.behavior, "data-style": JSON.stringify(flat(props.style) ?? null) },
        props.children,
      ),
    View: view,
    Pressable: view,
    Text: (props: { children?: ReactNode }) => createElement("span", null, props.children),
    Platform: {
      get OS() {
        return harness.os;
      },
    },
    StyleSheet: { absoluteFill: {} },
    useWindowDimensions: () => ({ width: harness.width, height: harness.height, scale: 2, fontScale: 1 }),
  };
});
vi.mock("react-native-safe-area-context", () => ({ useSafeAreaInsets: () => ({ top: 24, bottom: 20, left: 0, right: 0 }) }));
vi.mock("../../native/adaptive-layout-context", () => ({ useAdaptiveViewport: () => harness.viewport }));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../i18n/safeGT", () => ({ useSafeGT: () => (text: string) => text }));

import { deriveAdaptiveViewport } from "../../lib/adaptive-viewport";
import { MobileBoardSheet } from "./MobileBoardSheet";

async function render() {
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () =>
    root.render(
      <MobileBoardSheet visible onClose={() => {}}>
        <span>board</span>
      </MobileBoardSheet>,
    ),
  );
  const style = (testID: string) =>
    JSON.parse(container.querySelector(`[data-testid="${testID}"]`)?.getAttribute("data-style") ?? "null") as Record<string, unknown> | null;
  const styles = { sheet: style("mobile-board-sheet"), band: style("mobile-board-band"), keyboard: style("mobile-board-keyboard") };
  const behavior = container.querySelector('[data-testid="mobile-board-keyboard"]')?.getAttribute("data-behavior");
  await act(async () => root.unmount());
  return { ...styles, behavior };
}

async function sheetStyle() {
  return (await render()).sheet as Record<string, unknown>;
}

describe("MobileBoardSheet on wide windows", () => {
  it("is a centered 880 card on a 13-inch iPad in landscape and shrinks rather than sliding under the top", async () => {
    harness.viewport = deriveAdaptiveViewport({
      width: 1366,
      height: 1024,
      platform: "ios",
      isPad: true,
      safeArea: { top: 24, bottom: 20, left: 0, right: 0 },
    });
    expect(await sheetStyle()).toMatchObject({ width: 880, marginLeft: 243, height: 833, flexShrink: 1, paddingBottom: 20 });
  });

  it("sits on the far side of a spanned Surface Duo gap", async () => {
    [harness.width, harness.height] = [1114, 720];
    harness.viewport = deriveAdaptiveViewport({
      width: 1114,
      height: 720,
      platform: "android",
      fold: { bounds: { x: 540, y: 0, width: 34, height: 720 }, axis: "vertical", state: "flat", isSeparating: true, occlusion: "full" },
    });
    expect(await sheetStyle()).toMatchObject({ width: 540, marginLeft: 574 });
  });

  it("measures the keyboard against the tabletop's upper half, so a keyboard below the fold leaves the card alone", async () => {
    harness.os = "android";
    [harness.width, harness.height] = [841, 717];
    harness.viewport = deriveAdaptiveViewport({
      width: 841,
      height: 717,
      platform: "android",
      safeArea: { top: 24, bottom: 0, left: 0, right: 0 },
      fold: { bounds: { x: 0, y: 358, width: 841, height: 0 }, axis: "horizontal", state: "half-opened", isSeparating: true, occlusion: "none" },
    });
    const { band, keyboard, sheet, behavior } = await render();
    // The fold's room sits outside the KeyboardAvoidingView; the avoiding view itself is unpadded.
    expect(band).toMatchObject({ paddingTop: 32, paddingBottom: 717 - 358 + 8 });
    expect(keyboard).toBeNull();
    expect(sheet).toMatchObject({ height: 717 - 32 - 367, flexShrink: 1 });
    // Padding re-reads the band's current frame; Android's "height" behavior would keep the first
    // frame it saw, so unfolding with the Board open would leave a stale, too-short card.
    expect(behavior).toBe("padding");
    harness.os = "ios";
    [harness.width, harness.height] = [1366, 1024];
  });
});
