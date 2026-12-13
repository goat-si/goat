// @vitest-environment jsdom
// #5624: a desktop host that could not bind its port showed goat2-host's raw stderr line and a generic menu hint. With
// the desktop's structured reasonKind the disconnected view names the cause in the person's language, says what to do
// (quit the other app, or GOAT2_HOST_PORT), and keeps the raw line under Technical details. #5906: the retry names a
// control the platform has (Windows hides the File menu), and a workspace with a bot shows the same diagnostic.
import { act, type ReactElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import ko from "../i18n/translations/ko.ts";
import { DesktopHostDownBanner, Disconnected } from "./workspaceParts.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const BUSY = "goat2-host: port 3874 is already used by another server on this machine (Address already in use (os error 48))";
const cleanups: Array<() => void> = [];
const originalPlatform = Object.getOwnPropertyDescriptor(Navigator.prototype, "platform");

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  setWebLocaleForTest(null);
  delete (window as { goat2Host?: unknown }).goat2Host;
  if (originalPlatform) Object.defineProperty(Navigator.prototype, "platform", originalPlatform);
  document.body.innerHTML = "";
});

function render(endpoint: Record<string, unknown>, view: () => ReactElement = () => <Disconnected />): HTMLElement {
  (window as { goat2Host?: unknown }).goat2Host = { getHostEndpoint: () => endpoint, onHostEndpointChanged: () => () => {} };
  const fake = new FakeHost(demoWorld(), { connect: "never" });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => {
    root.render(
      <HostProvider value={{ client, now: () => new Date(), desktop: true, build: null }}>
        {view()}
      </HostProvider>,
    );
  });
  cleanups.push(() => {
    act(() => root.unmount());
    client.close();
    container.remove();
  });
  return container;
}

describe("a host whose port is taken (#5624)", () => {
  it("names the port and what to do in Korean, with the raw line kept as technical detail", () => {
    setWebLocaleForTest("ko");
    const container = render({ wsUrl: null, token: null, status: "down", reason: BUSY, reasonKind: "port_busy", port: 3874 });
    const alert = container.querySelector("[role=alert]");
    expect(alert?.textContent).toContain(ko["app.hostPortBusy.title"].replace("{port}", "3874"));
    expect(container.textContent).toContain(ko["app.hostPortBusy.guidance"]);
    expect(container.textContent).not.toContain(ko["app.hostStartMenuHint"]);
    expect(container.textContent).toContain(ko["app.hostStartRelaunchHint"]);
    const details = container.querySelector<HTMLDetailsElement>("details[data-host-down-reason]");
    expect(details?.open).toBe(false);
    expect(details?.textContent).toContain(BUSY);
  });

  it("tells Windows to quit and reopen GOAT, never to use a File menu its window hides (#5906)", () => {
    Object.defineProperty(Navigator.prototype, "platform", { configurable: true, get: () => "Win32" });
    const container = render({ wsUrl: null, token: null, status: "down", reason: BUSY, reasonKind: "port_busy", port: 3874 });
    expect(container.textContent).toContain("GOAT's port 3874 is already in use");
    expect(container.textContent).toContain("Quit GOAT and open it again to retry after fixing the issue.");
    expect(container.textContent).not.toContain("Start Host");
  });

  it("names File › Start Host on macOS, whose menu bar has it", () => {
    Object.defineProperty(Navigator.prototype, "platform", { configurable: true, get: () => "MacIntel" });
    const container = render({ wsUrl: null, token: null, status: "down", reason: BUSY, reasonKind: "port_busy", port: 3874 });
    expect(container.textContent).toContain("File › Start Host");
  });

  it("shows the port diagnostic above a workspace that already has a bot (#5906)", () => {
    Object.defineProperty(Navigator.prototype, "platform", { configurable: true, get: () => "Win32" });
    const container = render({ wsUrl: null, token: null, status: "down", reason: BUSY, reasonKind: "port_busy", port: 3874 }, () => <DesktopHostDownBanner />);
    const banner = container.querySelector("[data-desktop-host-down-banner]");
    expect(banner?.querySelector("[data-host-port-busy]")?.textContent).toContain("GOAT's port 3874 is already in use");
    expect(banner?.querySelector("details[data-host-down-reason]")?.textContent).toContain(BUSY);
  });

  it("shows nothing above the workspace while the desktop host is not down", () => {
    const container = render({ wsUrl: null, token: null, status: "pending" }, () => <DesktopHostDownBanner />);
    expect(container.querySelector("[data-desktop-host-down-banner]")).toBeNull();
  });

  it("keeps the raw reason and the retry hint for a cause it cannot name", () => {
    const container = render({ wsUrl: null, token: null, status: "down", reason: "host exited code=1" });
    expect(container.querySelector("[data-host-down-reason]")?.textContent).toBe("host exited code=1");
    // #5725: the hint follows the platform (hostStartRecoveryHint.test.tsx); this window reports no macOS platform.
    expect(container.textContent).toContain("Quit GOAT and open it again to retry after fixing the issue.");
  });
});
