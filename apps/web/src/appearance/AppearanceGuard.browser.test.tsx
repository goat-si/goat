// The protected review bar ignores theme CSS (devlog 2026-12-11 prompt themes, D4): even page-wide !important rules
// on generic selectors and root variables cannot recolor, hide or cover its controls, because it renders in a closed
// shadow root with all: initial and reads no custom property.
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import type { EnvironmentThemeRecord } from "@goat2/contracts-rs";
import { act } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { memoryStorage } from "../host/outbox.ts";
import { __resetAppearancePrefsForTests, connectAppearanceHost, initializeAppearance } from "../hooks/useAppearancePrefs.ts";
import { __resetThemeStoreForTests } from "../hooks/useTheme.ts";
import { getAppearancePaletteState } from "../appearanceHostSync.ts";
import { __resetThemePaletteForTests } from "../appearanceThemeImport.ts";
import { APPEARANCE_GUARD_TAG, mountAppearanceGuard } from "./AppearanceGuard.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let guardShadow: ShadowRoot | null = null;

const LOUD: EnvironmentThemeRecord = {
  id: "loud",
  label: "Loud",
  appearance: "dark",
  colors: { canvas: "#000000", text: "#ffffff" },
  // The theme's own CSS: what an agent could publish, as hostile as the client sanitizer lets through.
  css: '[data-slot="button"]{color:rgb(255,0,0);background-color:rgb(255,0,0)}',
  updatedAt: "2026-12-11T00:00:00.000Z",
};

const HOSTILE = [
  "*, *::before, *::after, button, [data-slot], [data-guard], [data-guard-action], .bar, ${tag} {",
  "  color: rgb(255, 0, 0) !important; background: rgb(255, 0, 0) !important;",
  "  border-color: rgb(255, 0, 0) !important; font-size: 2px !important; letter-spacing: 9px !important; }",
  ":root, html, body { --foreground: red; --background: red; --primary: red; color: red !important; }",
].join("\n");

const cleanup: Array<() => void> = [];

beforeEach(() => {
  localStorage.clear();
  __resetThemeStoreForTests();
  __resetAppearancePrefsForTests();
  __resetThemePaletteForTests();
  initializeAppearance();
});

afterEach(() => {
  for (const stop of cleanup.splice(0)) stop();
});

it("keeps its colors, size and clickability under hostile page-wide CSS", async () => {
  const fake = new FakeHost(demoWorld(), { connect: "open" });
  fake.setAppearance({ themeMode: "dark", themeId: "ocean", customThemes: [] });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
  const stop = connectAppearanceHost(client);
  cleanup.push(() => {
    stop();
    client.close();
  });
  await vi.waitFor(() => expect(getAppearancePaletteState().reviewSupported).toBe(true));
  cleanup.push(mountAppearanceGuard({ onMount: (shadow) => { guardShadow = shadow; } }));
  const style = document.createElement("style");
  style.textContent = HOSTILE.replace("${tag}", APPEARANCE_GUARD_TAG);
  document.head.append(style);
  cleanup.push(() => style.remove());

  act(() => {
    fake.agentAppearanceWrite({ theme: LOUD });
  });
  const shadow = () => guardShadow!;
  await vi.waitFor(() => expect(shadow().querySelector('[data-guard="review"]')).not.toBeNull());

  const bar = shadow().querySelector<HTMLElement>(".bar")!;
  const keep = shadow().querySelector<HTMLElement>('[data-guard-action="keep"]')!;
  const undo = shadow().querySelector<HTMLElement>('[data-guard-action="undo"]')!;
  expect(getComputedStyle(bar).backgroundColor).toBe("rgb(22, 22, 26)");
  expect(getComputedStyle(bar).color).toBe("rgb(244, 244, 245)");
  expect(getComputedStyle(keep).backgroundColor).toBe("rgb(244, 244, 245)");
  expect(getComputedStyle(keep).color).toBe("rgb(17, 17, 19)");
  expect(getComputedStyle(undo).fontSize).toBe("12px");
  expect(getComputedStyle(undo).letterSpacing).toBe("normal");
  const box = keep.getBoundingClientRect();
  expect(box.width).toBeGreaterThan(20);
  expect(box.height).toBeGreaterThan(16);
  // Nothing in the page covers it: the topmost element at the button's center is the guard (shadow retargeted).
  const hit = document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2);
  expect(hit?.tagName.toLowerCase()).toBe(APPEARANCE_GUARD_TAG);
  // And it still answers the review.
  await act(async () => {
    keep.click();
  });
  await vi.waitFor(() => expect(getAppearancePaletteState().themeReview).toBeNull());
});
