// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { PopoutWindowFrame } from "./SurfacePopoutChrome.tsx";

let root: Root | null = null;
const container = document.body.appendChild(document.createElement("div"));

afterEach(async () => {
  await act(async () => root?.unmount());
  root = null;
  vi.unstubAllGlobals();
});

it("keeps the title clear of the macOS window buttons at every zoom, and takes the space back in full screen", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  let zoom = 1;
  let fullscreen = false;
  vi.stubGlobal("goat2Desktop", {
    platform: "darwin",
    threadPopouts: {},
    getWindowZoomFactor: () => zoom,
    getWindowFullscreenState: () => fullscreen,
    getMacosTitlebarMetrics: () => ({ generation: "tahoe", buttonsRightEdge: 76 }),
  });
  root = createRoot(container);
  await act(async () => root!.render(<PopoutWindowFrame header="Project">thread</PopoutWindowFrame>));
  const left = () => parseFloat(container.querySelector<HTMLElement>("[data-topbar]")!.style.paddingLeft);
  expect(left()).toBe(84);
  for (zoom of [0.9, 0.8, 0.75, 0.5, 1.25]) {
    await act(async () => { window.dispatchEvent(new Event("resize")); });
    expect(left() * zoom, "at " + zoom).toBeGreaterThanOrEqual(84);
  }
  fullscreen = true;
  await act(async () => { window.dispatchEvent(new Event("resize")); });
  expect(left()).toBe(16);
});
