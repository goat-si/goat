// @vitest-environment jsdom
// The boot surface (shell/BootScreen.tsx + the <style> and #root markup in index.html): a launch, a host that has
// not answered and a Desktop update restart showed a blank or default-white page, a bare "Loading…" pinned to the top
// edge, or a small card over the blurred workspace. They now share one screen in GOAT 2's own shell colours.
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { act, type ReactElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  GOAT_MARK_HORNS_PATH,
  GOAT_MARK_HORNS_SOFTEN_WIDTH,
  GOAT_MARK_PEAK_PATH,
  GOAT_MARK_PEAK_WIDTH,
  GOAT_MARK_VIEWBOX,
} from "@goat2/client/goat-mark";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider, createHostFromLocation, type HostContextValue } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import ko from "../i18n/translations/ko.ts";
import { createDesktopUpdatesStore } from "../desktop/desktopUpdates.ts";
import type { DesktopUpdateState, Goat2DesktopBridge } from "../env.d.ts";
import { RestartProgressOverlay } from "../updates/RestartCoordinators.tsx";
import * as cloudAccount from "../auth/cloudAccountClient.ts";
import { BootDisconnected } from "./workspaceParts.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const read = (path: string) => readFileSync(fileURLToPath(new URL(path, import.meta.url)), "utf8");
const INDEX = read("../../index.html");
const APP_CSS = read("../app.css");
const DESKTOP_APPEARANCE = read("../../../desktop/src/window/DesktopWindowAppearance.ts");
const THEME_BOOT = read("../../public/theme-boot.js");

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  setWebLocaleForTest(null);
  delete (window as { goat2Host?: unknown }).goat2Host;
  document.body.innerHTML = "";
});

function mount(element: ReactElement, cleanup: () => void = () => {}): HTMLElement {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => root.render(element));
  cleanups.push(() => {
    act(() => root.unmount());
    cleanup();
    container.remove();
  });
  return container;
}

/** The first value of a custom property in the CSS block that starts at the given selector. */
function tokenIn(css: string, selector: string, property: string): string {
  const at = css.indexOf(selector);
  expect(at, selector).toBeGreaterThanOrEqual(0);
  const value = new RegExp(property + ":\\s*([^;]+);").exec(css.slice(at))?.[1];
  return (value ?? "").trim().toUpperCase();
}

describe("index.html boot shell", () => {
  const style = /<style>([\s\S]*?)<\/style>/.exec(INDEX)?.[1] ?? "";

  it("paints GOAT 2's shell background in both looks before any stylesheet, matching app.css and the Electron window", () => {
    const light = /:where\(html\)\{background-color:(#[0-9A-Fa-f]{6})\}/.exec(style)?.[1];
    const dark = /:where\(html\.dark\)\{background-color:color-mix\(in srgb,(#[0-9A-Fa-f]{6}),/.exec(style)?.[1];
    expect(light).toBe(tokenIn(APP_CSS, ":root", "--goat2-bg"));
    expect(dark).toBe(tokenIn(APP_CSS, "html.dark", "--goat2-bg"));
    expect(DESKTOP_APPEARANCE).toContain('DEFAULT_LIGHT_WINDOW_BACKGROUND = "' + light + '"');
    expect(DESKTOP_APPEARANCE).toContain('DEFAULT_DARK_WINDOW_BACKGROUND = "' + dark + '"');
  });

  it("draws the shared GOAT mark inside #root, which React replaces on its first commit", () => {
    const root = /<div id="root">([\s\S]*?)<\/div><script/.exec(INDEX)?.[1] ?? "";
    expect(root).toContain('data-boot-shell="html"');
    expect(root).toContain('viewBox="' + GOAT_MARK_VIEWBOX + '"');
    expect(root).toContain('d="' + GOAT_MARK_HORNS_PATH + '"');
    expect(root).toContain('stroke-width="' + GOAT_MARK_HORNS_SOFTEN_WIDTH + '"');
    expect(root).toContain('d="' + GOAT_MARK_PEAK_PATH + '"');
    expect(root).toContain('stroke-width="' + GOAT_MARK_PEAK_WIDTH + '"');
  });

  it("offers a reload when the bundle never takes over, after the same 15 s delay as the React copy", () => {
    const root = /<div id="root">([\s\S]*?)<\/div><script/.exec(INDEX)?.[1] ?? "";
    expect(root).toMatch(/<div class="goat-boot-late" data-boot-stalled="html">[\s\S]*<a class="goat-boot-button" href="" data-boot-reload="html">/);
    expect(style).toMatch(/\.goat-boot-late\{[^}]*calc\(15s \+ var\(--goat-boot-t,0s\)\)/);
  });

  it("reloads in place from theme-boot.js, so a #token= fragment survives the reload", () => {
    new Function(THEME_BOOT)();
    const link = document.createElement("a");
    link.href = "";
    link.setAttribute("data-boot-reload", "html");
    document.body.appendChild(link);
    const click = new MouseEvent("click", { bubbles: true, cancelable: true });
    const reload = vi.fn();
    const original = window.location;
    Object.defineProperty(window, "location", { configurable: true, value: { ...original, reload } });
    try {
      link.dispatchEvent(click);
    } finally {
      Object.defineProperty(window, "location", { configurable: true, value: original });
    }
    expect(click.defaultPrevented).toBe(true);
    expect(reload).toHaveBeenCalledTimes(1);
  });

  it("stays inside the page CSP and a small footprint: no inline script, no external URL, under 3 KB of style", () => {
    for (const [tag] of INDEX.matchAll(/<script\b[^>]*>/g)) expect(tag).toMatch(/\bsrc=/);
    expect(style).not.toMatch(/url\(|https?:/);
    expect(new TextEncoder().encode(style).length).toBeLessThan(3_000);
    expect(style).toContain("prefers-reduced-motion");
  });

  it("holds its line still for the person's own Reduce motion setting, set before the first paint", () => {
    expect(style).toMatch(/\[data-reduced-motion\] \.goat-boot-line::after\{animation:none/);
    localStorage.setItem("goat2:reduced-motion", "true");
    try {
      new Function(THEME_BOOT)();
      expect(document.documentElement.getAttribute("data-reduced-motion")).toBe("true");
    } finally {
      localStorage.removeItem("goat2:reduced-motion");
      document.documentElement.removeAttribute("data-reduced-motion");
    }
  });
});

describe("React boot states", () => {
  it("holds a desktop page whose account has not answered on the boot screen, never a bare Loading line", () => {
    (window as { goat2Host?: unknown }).goat2Host = { wsUrl: null, token: null, build: null, onHostEndpointChanged: () => () => {} };
    const host = createHostFromLocation() as HostContextValue;
    expect(host.localSession).toBeDefined();
    const container = mount(
      <HostProvider value={host} offline={<BootDisconnected />}>
        <div data-workspace-under-test="" />
      </HostProvider>,
      () => host.client.close(),
    );
    const boot = container.querySelector("[data-boot-shell=react]");
    expect(boot?.getAttribute("data-boot-phase")).toBe("starting");
    expect(boot?.querySelector(".goat-boot-mark")).not.toBeNull();
    expect(boot?.querySelector("[data-boot-line]")).not.toBeNull();
    expect(boot?.textContent).toContain("Starting GOAT…");
    expect(container.querySelector("[data-workspace-under-test]")).toBeNull();
  });

  function offline(endpoint: Record<string, unknown>): HTMLElement {
    (window as { goat2Host?: unknown }).goat2Host = { getHostEndpoint: () => endpoint, onHostEndpointChanged: () => () => {} };
    const client = new HostClient(new FakeHost(demoWorld(), { connect: "never" }), { outbox: memoryStorage(), cache: null, demo: "test" });
    return mount(
      <HostProvider value={{ client, now: () => new Date(), desktop: true, build: null }}>
        <BootDisconnected />
      </HostProvider>,
      () => client.close(),
    );
  }

  it("says it is connecting, in the person's language, with a reload for a wait that stalls", () => {
    setWebLocaleForTest("ko");
    const container = offline({ wsUrl: null, token: null, status: "starting" });
    const boot = container.querySelector("[data-boot-shell=react]");
    expect(boot?.getAttribute("data-boot-phase")).toBe("connecting");
    expect(boot?.querySelector("[role=status]")?.textContent).toBe(ko["app.boot.connecting"]);
    expect(boot?.querySelector("[data-boot-line]")).not.toBeNull();
    expect(boot?.querySelector("[data-boot-stalled]")?.textContent).toContain(ko["app.boot.slow"]);
    expect(boot?.querySelector("[data-boot-retry]")?.textContent).toBe(ko["app.boot.retry"]);
  });

  it("drops the busy hairline and shows why when the desktop reports the host down for good", () => {
    const container = offline({ wsUrl: null, token: null, status: "down", reason: "goat2-host exited with code 101" });
    const boot = container.querySelector("[data-boot-shell=react]");
    expect(boot?.querySelector(".goat-boot-mark")).not.toBeNull();
    expect(boot?.querySelector("[data-boot-line]")).toBeNull();
    expect(boot?.querySelector("[data-host-down-reason]")?.textContent).toContain("goat2-host exited with code 101");
    expect(boot?.querySelector("[data-boot-retry]")).toBeNull();
  });

  it("never says it is connecting when the desktop reports the host down without a reason", () => {
    const container = offline({ wsUrl: null, token: null, status: "down" });
    const boot = container.querySelector("[data-boot-shell=react]");
    expect(boot?.getAttribute("data-boot-phase")).toBe("");
    expect(boot?.querySelector("[data-boot-line]")).toBeNull();
    expect(boot?.querySelector("[data-boot-host-down]")?.textContent).toBe("GOAT's local host stopped.");
    expect(boot?.textContent).not.toContain("Connecting");
  });

  it("retries a ?host= page in place: a reload would lose the token its address no longer carries", () => {
    const loc = new URL("http://localhost/?host=ws%3A%2F%2F127.0.0.1%3A9") as unknown as Location;
    const host = createHostFromLocation(loc) as HostContextValue;
    const reconnect = vi.spyOn(host.client, "reconnectNow").mockImplementation(() => undefined);
    const refreshStatus = vi.spyOn(cloudAccount, "refreshCloudAccountStatus").mockResolvedValue(null);
    const container = mount(
      <HostProvider value={host} offline={<BootDisconnected />}>
        <div />
      </HostProvider>,
      () => host.client.close(),
    );
    const retry = container.querySelector<HTMLButtonElement>("[data-boot-retry]");
    expect(retry).not.toBeNull();
    act(() => retry?.click());
    expect(reconnect).toHaveBeenCalledTimes(1);
    expect(refreshStatus).toHaveBeenCalledTimes(1);
  });
});

describe("Desktop update restart", () => {
  it("covers the window with the opaque boot surface, the step under the mark", async () => {
    const state = { epoch: "e", seq: 1, status: "restarting_stopping_work", enabled: true, channel: "nightly", currentVersion: "2.0.0",
      availableVersion: "2.1.0", downloadedVersion: "2.1.0", stagedVersion: "2.1.0", releaseNotes: [], omittedReleaseCount: 0,
      restart: { attemptId: "a", startedAtMs: 1_000, deadlineMs: 16_000, activeWorkCount: 1, stoppingStep: "flushing_threads", preStaged: true } } as unknown as DesktopUpdateState;
    const bridge: Partial<Goat2DesktopBridge> = { getUpdateState: async () => state, onUpdateState: () => () => {} };
    const store = createDesktopUpdatesStore(() => bridge as Goat2DesktopBridge);
    await store.refresh();
    const before = document.createElement("button");
    document.body.appendChild(before);
    before.focus();
    const container = mount(<RestartProgressOverlay store={store} nowMs={() => 2_000} />);
    const overlay = container.querySelector<HTMLElement>("[data-restart-progress-overlay]");
    expect(overlay?.classList.contains("goat-boot")).toBe(true);
    expect(overlay?.style.backgroundColor).toBe("var(--goat2-bg)");
    expect(overlay?.style.backdropFilter).toBe("");
    expect(overlay?.querySelector(".goat-boot-mark")).not.toBeNull();
    expect(overlay?.querySelector("[data-boot-line]")).not.toBeNull();
    expect(overlay?.querySelector(".goat-boot-below [data-restart-step-copy]")?.textContent).toBe("Saving thread state…");
    // Modal: focus moves into the overlay and comes back when it goes.
    expect(document.activeElement).toBe(overlay);
    // Focus that fell to the body comes back into the overlay on Tab.
    before.focus();
    const tab = new KeyboardEvent("keydown", { key: "Tab", bubbles: true, cancelable: true });
    window.dispatchEvent(tab);
    expect(tab.defaultPrevented).toBe(true);
    expect(overlay?.contains(document.activeElement)).toBe(true);
    cleanups.pop()?.();
    expect(document.activeElement).toBe(before);
    before.remove();
  });
});
