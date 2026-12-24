// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { V1I18n } from "~/i18n.tsx";
import { setGoat2Location } from "~/npm-shims/tanstack-react-router.tsx";
import { SettingsPageContainer, SettingsSearchTarget } from "./settingsLayout";

const TARGET_ID = "found-setting";
const PULSE_CLASS = "settings-search-target-pulse";

let root: Root;
let container: HTMLElement;
let scrollIntoView: ReturnType<typeof vi.fn>;

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  // The operating system never asks for less motion here: only the app's own switch can.
  vi.stubGlobal("matchMedia", (query: string) => ({
    matches: false,
    media: query,
    addEventListener: () => undefined,
    removeEventListener: () => undefined,
  }));
  scrollIntoView = vi.fn();
  // jsdom has no scrollIntoView.
  Object.defineProperty(HTMLElement.prototype, "scrollIntoView", {
    configurable: true,
    value: scrollIntoView,
  });
  container = document.body.appendChild(document.createElement("div"));
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  document.documentElement.removeAttribute("data-reduced-motion");
  setGoat2Location({ pathname: "/settings/providers", hash: "", search: {}, state: {} });
  Reflect.deleteProperty(HTMLElement.prototype, "scrollIntoView");
  vi.unstubAllGlobals();
});

async function jumpToSetting(): Promise<HTMLElement> {
  setGoat2Location({ pathname: "/settings/none", hash: `#${TARGET_ID}`, search: {}, state: {} });
  await act(async () =>
    root.render(
      <V1I18n>
        <SettingsPageContainer>
          <SettingsSearchTarget id={TARGET_ID}>Found setting</SettingsSearchTarget>
        </SettingsPageContainer>
      </V1I18n>,
    ),
  );
  const target = document.getElementById(TARGET_ID);
  if (!target) throw new Error("the target setting was not rendered");
  return target;
}

it("scrolls smoothly to the found setting and pulses it", async () => {
  const target = await jumpToSetting();
  expect(scrollIntoView).toHaveBeenCalledWith({ behavior: "smooth", block: "center" });
  expect(target.classList.contains(PULSE_CLASS)).toBe(true);
  expect(document.activeElement).toBe(target);
});

it("jumps without motion when the app's Reduce motion switch is on", async () => {
  document.documentElement.setAttribute("data-reduced-motion", "true");
  const target = await jumpToSetting();
  expect(scrollIntoView).toHaveBeenCalledWith({ behavior: "auto", block: "center" });
  expect(scrollIntoView).not.toHaveBeenCalledWith(expect.objectContaining({ behavior: "smooth" }));
  expect(target.classList.contains(PULSE_CLASS)).toBe(false);
  expect(document.activeElement).toBe(target);
});
