// Real-Chromium browser regression test for the 5-group · 15-page Settings IA (App, Agents, Controls, Workspace,
// System; Browser and Vault & Secrets became first-class pages in #5275): Fleet, Machines, and Phone & Devices live as
// three separate first-class pages inside Settings with zero redirect bounce, zero horizontal overflow across Light
// Carbon & Dark at 1280×800, and live cross-navigation.
import { useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { page, userEvent } from "vitest/browser";
import { HostClient } from "./host/client.ts";
import { demoWorld } from "./host/demoWorld.ts";
import { FakeHost } from "./host/fakeHost.ts";
import { HostProvider } from "./host/HostProvider.tsx";
import { memoryStorage } from "./host/outbox.ts";
import { setWebLocaleForTest } from "./i18n/index.ts";
import { DEFAULT_UI, UiStore, useUi } from "./ui-state/uiState.ts";
import { resolveGoat2RailDestinations } from "./sidebar/railPrefs.ts";
import { SettingsRouteContent } from "./settings/SettingsRouteContent.tsx";
import "./app.css";

const cleanups: Array<() => void> = [];
const FIXED_NOW = new Date("2026-12-07T00:00:00.000Z");
// Fleet, Machines and Devices are lazy Settings pages (#5520): the first visit waits for the page's chunk, which a
// loaded CI Chromium served after expect.poll's 1 s default (ci:full 49001974276).
const LAZY_PAGE = { timeout: 15_000 };
// This machine's id in the fake host's own fleet. An id outside the fleet resolves to an unavailable machine, and Bots &
// Channels then shows no bots (#7017).
const THIS_MACHINE = "demo-local";

afterEach(() => {
  for (const fn of cleanups.splice(0).reverse()) fn();
  document.documentElement.classList.remove("dark");
  document.documentElement.removeAttribute("data-theme");
  setWebLocaleForTest(null);
});

function SettingsHarness({ store }: { readonly store: UiStore }) {
  const [ui, setUi] = useUi(store);
  const [settingsHash, setSettingsHash] = useState("");
  return (
    <div data-test-settings-root="" style={{ height: "100vh", width: "100vw", display: "flex", overflow: "hidden" }}>
      <SettingsRouteContent
        ui={ui}
        setUi={setUi}
        rail={<div data-test-rail="" style={{ width: 44, flexShrink: 0 }} />}
        renderTopBar={(title) => <div style={{ height: 40, display: "flex", alignItems: "center", paddingInline: 12 }}>{title}</div>}
        responsiveSidebar={{ effectiveOpen: true, overlayOpen: false, closeOverlay: () => {} }}
        wrapFrameSidebar={(content) => content}
        settingsHash={settingsHash}
        setSettingsHash={setSettingsHash}
        railCustomized={false}
        rows={[]}
        cards={{}}
        memoryReviewPending={false}
        recoveryRoute={ui.settingsPath ?? "/settings/general"}
      />
    </div>
  );
}

describe("Settings IA browser integration (Fleet, Machines, Devices inside Settings)", () => {
  it("clicks Fleet, Machines, and Devices inside Settings with zero redirect bounce and zero outer horizontal overflow in Light & Dark", async () => {
    await page.viewport(1280, 800);
    setWebLocaleForTest("en");

    // Fleet is off the default top-level left rail.
    expect(resolveGoat2RailDestinations().find((d) => d.id === "fleet")?.shown).toBe(false);

    const client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: "test" });
    const store = new UiStore(
      { ...DEFAULT_UI, mode: "settings", settingsPath: "/settings/fleet", settingsSearch: { scopeMachine: THIS_MACHINE } },
      null,
    );
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    root.render(
      <HostProvider value={{ client, now: () => FIXED_NOW, desktop: false, build: null }}>
        <SettingsHarness store={store} />
      </HostProvider>,
    );
    cleanups.push(() => {
      root.unmount();
      client.close();
      host.remove();
    });

    // 1. SettingsNav has 15 first-class sections in 5 groups and zero external jump arrows.
    await expect.poll(() => document.querySelectorAll("[data-settings-section]").length).toBe(15);
    expect(document.querySelectorAll('[data-settings-nav] [role="group"]').length).toBe(5);
    expect(document.querySelector("[data-settings-jump]")).toBeNull();

    // 2. /settings/fleet renders real V1FleetScreen inside Settings with Table | Routing | Analysis tabs (no duplicate Devices tab).
    await expect.poll(() => document.querySelector('[data-settings-page="fleet"] [data-fleet-screen]'), LAZY_PAGE).not.toBeNull();
    expect(store.get().mode).toBe("settings");
    expect(store.get().settingsPath).toBe("/settings/fleet");
    expect(document.querySelector("#fleet-tab-table")).not.toBeNull();
    expect(document.querySelector("#fleet-tab-routing")).not.toBeNull();
    expect(document.querySelector("#fleet-tab-analysis")).not.toBeNull();
    expect(document.querySelector("#fleet-tab-devices")).toBeNull();

    const checkNoOuterOverflow = () => {
      const rootEl = document.querySelector<HTMLElement>("[data-test-settings-root]")!;
      expect(rootEl.scrollWidth).toBeLessThanOrEqual(rootEl.clientWidth + 1);
      expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(window.innerWidth + 1);
    };
    checkNoOuterOverflow();

    // Switch to Routing tab inside Fleet and verify OLED Dark mode stays overflow-free.
    await userEvent.click(document.querySelector<HTMLButtonElement>("#fleet-tab-routing")!);
    await expect.poll(() => document.querySelector("#fleet-routing-panel")).not.toBeNull();
    document.documentElement.classList.add("dark");
    document.documentElement.setAttribute("data-theme", "dark");
    checkNoOuterOverflow();

    // 3. Click Machines in SettingsNav -> renders MachinesSettingsMain directly inside Settings (no bounce).
    await userEvent.click(document.querySelector<HTMLButtonElement>('[data-settings-section="/settings/machines"]')!);
    await expect.poll(() => document.querySelector('[data-settings-page="machines"]'), LAZY_PAGE).not.toBeNull();
    expect(store.get().mode).toBe("settings");
    expect(store.get().settingsPath).toBe("/settings/machines");
    expect(store.get().settingsSearch?.scopeMachine).toBe(THIS_MACHINE);
    expect(document.querySelector('[data-settings-section="/settings/machines"]')?.getAttribute("aria-current")).toBe("page");
    checkNoOuterOverflow();

    // Verify route entrance animation ends with transform: none so position: fixed dialogs stay viewport-anchored.
    const routeView = document.querySelector<HTMLElement>("[data-settings-route-view]")!;
    expect(routeView).not.toBeNull();
    await expect.poll(() => getComputedStyle(routeView).transform).toBe("none");
    const routeFixedProbe = document.createElement("div");
    routeFixedProbe.style.position = "fixed";
    routeFixedProbe.style.inset = "0";
    routeView.appendChild(routeFixedProbe);
    const routeRect = routeFixedProbe.getBoundingClientRect();
    expect(routeRect.left).toBe(0);
    expect(routeRect.top).toBe(0);
    expect(Math.round(routeRect.width)).toBe(window.innerWidth);
    expect(Math.round(routeRect.height)).toBe(window.innerHeight);
    routeFixedProbe.remove();

    // 4. Click Devices in SettingsNav -> renders DevicesSettingsMain directly inside Settings (no bounce).
    await userEvent.click(document.querySelector<HTMLButtonElement>('[data-settings-section="/settings/devices"]')!);
    await expect.poll(() => document.querySelector('[data-settings-page="devices"]'), LAZY_PAGE).not.toBeNull();
    expect(store.get().mode).toBe("settings");
    expect(store.get().settingsPath).toBe("/settings/devices");
    expect(store.get().settingsSearch?.scopeMachine).toBe(THIS_MACHINE);
    expect(document.querySelector('[data-settings-section="/settings/devices"]')?.getAttribute("aria-current")).toBe("page");
    checkNoOuterOverflow();

    // 5. Return to Fleet and click "Manage in Devices" footer -> lands on /settings/devices inside Settings.
    await userEvent.click(document.querySelector<HTMLButtonElement>('[data-settings-section="/settings/fleet"]')!);
    await expect.poll(() => document.querySelector("[data-fleet-manage-devices]")).not.toBeNull();
    await userEvent.click(document.querySelector<HTMLButtonElement>("[data-fleet-manage-devices]")!);
    await expect.poll(() => document.querySelector('[data-settings-page="devices"]')).not.toBeNull();
    expect(store.get().mode).toBe("settings");
    expect(store.get().settingsPath).toBe("/settings/devices");

    // 6. Verify Control hub tab entrance animation also ends with transform: none so fixed overlays stay viewport-anchored.
    const tabPanel = document.querySelector<HTMLElement>("[data-settings-tab-panel]")!;
    expect(tabPanel).not.toBeNull();
    await expect.poll(() => getComputedStyle(tabPanel).transform).toBe("none");
    const fixedProbe = document.createElement("div");
    fixedProbe.style.position = "fixed";
    fixedProbe.style.inset = "0";
    tabPanel.appendChild(fixedProbe);
    const rect = fixedProbe.getBoundingClientRect();
    expect(rect.left).toBe(0);
    expect(rect.top).toBe(0);
    expect(Math.round(rect.width)).toBe(window.innerWidth);
    expect(Math.round(rect.height)).toBe(window.innerHeight);
    fixedProbe.remove();

    // 7. Verify Settings chrome :focus-visible outline and :hover background actually apply in real Chromium
    // (never defeated by inline `all: unset` or inline backgroundColor declarations).
    await userEvent.click(document.querySelector<HTMLButtonElement>('[data-settings-section="/settings/bots-channels"]')!);
    await expect.poll(() => document.querySelector<HTMLButtonElement>("[data-settings-drilldown-row]"), LAZY_PAGE).not.toBeNull();
    const drilldown = document.querySelector<HTMLButtonElement>("[data-settings-drilldown-row]")!;
    await userEvent.hover(drilldown);
    await expect.poll(() => getComputedStyle(drilldown).backgroundColor).not.toBe("rgba(0, 0, 0, 0)");

    // Drive keyboard focus onto the drilldown row via Tab so :focus-visible matches natively.
    const prevFocusable = document.createElement("button");
    prevFocusable.type = "button";
    prevFocusable.textContent = "probe";
    drilldown.parentElement?.insertBefore(prevFocusable, drilldown);
    prevFocusable.focus();
    await userEvent.tab();
    expect(document.activeElement).toBe(drilldown);
    expect(getComputedStyle(drilldown).outlineStyle).toBe("solid");
    prevFocusable.remove();

    await userEvent.click(document.querySelector<HTMLButtonElement>('[data-settings-section="/settings/general"]')!);
    await expect.poll(() => document.querySelector<HTMLButtonElement>('[data-settings-tab][aria-selected="false"]'), LAZY_PAGE).not.toBeNull();
    const inactiveTab = document.querySelector<HTMLButtonElement>('[data-settings-tab][aria-selected="false"]')!;
    await userEvent.hover(inactiveTab);
    await expect.poll(() => getComputedStyle(inactiveTab).backgroundColor).not.toBe("rgba(0, 0, 0, 0)");
  });
});
