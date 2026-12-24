// A settings card that takes the focus from the Settings search shows the focus ring, with and without high contrast.
// Its edge is an inline outline (cardSurface.ts), which used to hide the ring.
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { page, userEvent } from "vitest/browser";
import { CARD_SURFACE, STRIP_SURFACE } from "../cardSurface.ts";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { DEFAULT_UI, UiStore, useUi } from "../ui-state/uiState.ts";
import { SettingsRouteContent } from "./SettingsRouteContent.tsx";

const html = document.documentElement;
const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  html.removeAttribute("data-high-contrast");
  html.classList.remove("dark");
  setWebLocaleForTest(null);
});

function mount(node: React.ReactNode, close = () => {}) {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  root.render(node);
  cleanups.push(() => {
    root.unmount();
    close();
    host.remove();
  });
  return host;
}

function Settings({ store }: { readonly store: UiStore }) {
  const [ui, setUi] = useUi(store);
  const [settingsHash, setSettingsHash] = useState("");
  return (
    <div style={{ height: "100vh", width: "100vw", display: "flex", overflow: "hidden" }}>
      <SettingsRouteContent ui={ui} setUi={setUi} rail={null} renderTopBar={(title) => <div>{title}</div>}
        responsiveSidebar={{ effectiveOpen: true, overlayOpen: false, closeOverlay: () => {} }} wrapFrameSidebar={(content) => content}
        settingsHash={settingsHash} setSettingsHash={setSettingsHash} railCustomized={false} rows={[]} cards={{}}
        memoryReviewPending={false} recoveryRoute={ui.settingsPath ?? "/settings/general"} />
    </div>
  );
}

/** A color token as the browser resolves it on this element. */
function resolved(on: HTMLElement, token: string): string {
  const probe = document.createElement("i");
  probe.style.color = `var(${token})`;
  on.append(probe);
  const { color } = getComputedStyle(probe);
  probe.remove();
  return color;
}
const outline = (el: HTMLElement) => {
  const { outlineStyle, outlineWidth, outlineColor } = getComputedStyle(el);
  return outlineStyle === "none" ? "none" : [outlineStyle, outlineWidth, outlineColor].join(" ");
};

for (const theme of ["light", "dark"] as const) {
  it("rings the card that the Settings search opens with Enter, " + theme, async () => {
    await page.viewport(1280, 800);
    setWebLocaleForTest("en");
    html.classList.toggle("dark", theme === "dark");
    const client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: "test" });
    const store = new UiStore({ ...DEFAULT_UI, mode: "settings", settingsPath: "/settings/general" }, null);
    const host = mount(
      <HostProvider value={{ client, now: () => new Date("2026-12-24T00:00:00Z"), desktop: true, build: null }}>
        <Settings store={store} />
      </HostProvider>,
      () => client.close(),
    );
    await expect.poll(() => host.querySelector("[data-settings-search-box] input")).not.toBeNull();
    await userEvent.click(host.querySelector<HTMLElement>("[data-settings-search-box] input")!);
    await userEvent.keyboard("enable computer use");
    await expect.poll(() => host.querySelector('[role="option"]')).not.toBeNull();
    await userEvent.keyboard("{Enter}");
    // The page is a chunk of its own, so its first visit may take a while.
    await expect.poll(() => document.activeElement?.id, { timeout: 15_000 }).toBe("computer-use-toggle");
    const card = document.activeElement as HTMLElement;
    expect(card.matches(":focus-visible")).toBe(true);
    expect(outline(card)).toBe("solid 2px " + resolved(card, "--goat2-focus-ring"));

    html.setAttribute("data-high-contrast", "true");
    const ring = "solid 2px " + resolved(card, "--goat2-focus-ring");
    const edge = "solid 1px " + resolved(card, "--goat2-border-strong");
    expect(outline(card)).toBe(ring);
    card.blur();
    expect(outline(card)).toBe(edge);
    html.removeAttribute("data-high-contrast");
    expect(outline(card)).toBe("none");
  });
}

it("rings a card and a one-line card reached with Tab, and never the cards inside them", async () => {
  const host = mount(
    <>
      <div data-card="" tabIndex={0} style={CARD_SURFACE}>Card<div data-inner="" style={CARD_SURFACE}>Inner</div></div>
      <div data-card="" tabIndex={0} style={STRIP_SURFACE}>Strip</div>
    </>,
  );
  await expect.poll(() => host.querySelectorAll("[data-card]").length).toBe(2);
  for (const card of host.querySelectorAll<HTMLElement>("[data-card]")) {
    await userEvent.keyboard("{Tab}");
    expect(document.activeElement).toBe(card);
    expect(outline(card)).toBe("solid 2px " + resolved(card, "--goat2-focus-ring"));
    expect(outline(host.querySelector<HTMLElement>("[data-inner]")!)).toBe("none");
  }
});
