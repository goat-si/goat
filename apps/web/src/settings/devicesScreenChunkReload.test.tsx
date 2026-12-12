// @vitest-environment jsdom
// P14-5 Gap 1: Settings > Phone & Devices is a lazy Settings page whose device screen is a lazy chunk of its own. The
// page's LazyRouteLoaded marker commits before that chunk arrives, so without the screen's own boundary and marker a
// screen chunk that keeps failing reloaded the page on every load. Each load here gets a fresh lazy page and screen, as a
// real reload evaluates the modules again; window.location.reload() is counted.
import { act, lazy, Suspense, type ComponentType } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { LazyRouteBoundary, LazyRouteLoaded } from "../components/LazyRouteBoundary.tsx";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { DevicesSettingsMain } from "./DevicesSettingsPage.tsx";

const screen = vi.hoisted(() => ({ current: null as ComponentType<object> | null }));
vi.mock("../surfaces.ts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../surfaces.ts")>();
  return { ...actual, get DeviceSettingsScreen() { return screen.current ?? actual.DeviceSettingsScreen; } };
});

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const chunkError = () => new TypeError("Failed to fetch dynamically imported module: http://localhost/assets/DeviceSettingsScreen-test.js");
const failedText = /could not be loaded/;
let reloads = 0;

beforeEach(() => {
  sessionStorage.clear();
  reloads = 0;
  const real = window.location;
  vi.stubGlobal("location", {
    href: real.href, origin: real.origin, protocol: real.protocol, host: real.host, hostname: real.hostname, port: real.port,
    pathname: real.pathname, search: real.search, hash: real.hash, ancestorOrigins: real.ancestorOrigins,
    assign: () => {}, replace: () => {}, toString: () => real.href,
    reload: () => { reloads++; },
  });
  vi.spyOn(console, "error").mockImplementation(() => {});
});

afterEach(() => {
  screen.current = null;
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  document.body.innerHTML = "";
});

it("a device screen chunk that keeps failing reloads the Devices page once, then shows its error inside the page", async () => {
  const route = "settings-route";
  let text = "";
  let pageShown = false;
  for (let load = 1; load <= 5; load++) {
    screen.current = lazy(() => Promise.reject(chunkError()));
    const Page = lazy(async () => ({ default: () => <DevicesSettingsMain /> }));
    const client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: "test" });
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    const before = reloads;
    act(() => root.render(
      <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
        {/* Settings' shape (SettingsRouteContent.tsx): the route boundary, the lazy page, then the page's marker. */}
        <LazyRouteBoundary route={route} reload={() => { reloads++; }}>
          <Suspense fallback={<p>loading</p>}><Page /><LazyRouteLoaded route={route} /></Suspense>
        </LazyRouteBoundary>
      </HostProvider>,
    ));
    for (let turn = 0; turn < 50 && reloads === before && !failedText.test(container.textContent ?? ""); turn++) {
      // discipline-allow: test-fixed-sleep one macrotask turn per poll of a bounded wait (50 turns), not a fixed wait
      await act(async () => { await new Promise((resolve) => setTimeout(resolve, 0)); });
    }
    text = container.textContent ?? "";
    pageShown = container.querySelector('[data-settings-page="devices"]') !== null;
    act(() => root.unmount());
    client.close();
    container.remove();
    if (reloads === before) break;
  }
  expect(reloads).toBe(1);
  expect(text).toMatch(failedText);
  expect(pageShown).toBe(true);
});
