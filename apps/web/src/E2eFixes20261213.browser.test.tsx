// Real Chromium, light and dark, for the Devin E2E fixes of nightly 20261213.3: a link to a thread that does not exist
// shows not-found with explicit ways out (#5910), a workspace with a bot shows the port-busy diagnostic with recovery
// Windows can reach (#5906), and Add a machine reports a keepalive host as joined with a notice (#5900).
import "./app.css";
import { act, type ReactElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { DesktopHostDownBanner } from "./app/workspaceParts";
import { AddMachineDialog } from "./fleet/AddMachineDialog";
import type { AddMachinePort } from "./fleet/addMachine/types";
import { demoWorld } from "./host/demoWorld";
import { FakeHost } from "./host/fakeHost";
import { HostClient } from "./host/client";
import { HostProvider } from "./host/HostProvider";
import { memoryStorage } from "./host/outbox";
import { setWebLocaleForTest } from "./i18n/index";
import { ThreadNotFound } from "./threads/thread-mode/threadNotFound";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const BUSY = "goat2-host: port 3874 is already used by another server on this machine (os error 10048)";

for (const theme of ["light", "dark"] as const) {
  it(theme + ": thread not found, port busy above the workspace, keepalive joined", async () => {
    await page.viewport(900, 900);
    document.documentElement.classList.toggle("dark", theme === "dark");
    document.documentElement.style.colorScheme = theme;
    setWebLocaleForTest("en");
    Object.defineProperty(Navigator.prototype, "platform", { configurable: true, get: () => "Win32" });
    (window as { goat2Host?: unknown }).goat2Host = {
      getHostEndpoint: () => ({ wsUrl: null, token: null, status: "down", reason: BUSY, reasonKind: "port_busy", port: 3874 }),
      onHostEndpointChanged: () => () => {},
    };
    const fake = new FakeHost(demoWorld());
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    const offline = new FakeHost(demoWorld(), { connect: "never" });
    const offlineClient = new HostClient(offline, { outbox: memoryStorage(), cache: null, demo: "test" });
    const shots: Array<[string, HTMLElement]> = [];
    const mount = (name: string, node: ReactElement) => {
      const host = document.createElement("div");
      host.style.cssText = "width:720px;min-height:220px;display:flex;flex-direction:column;background:var(--goat2-canvas)";
      document.body.append(host);
      const root = createRoot(host);
      shots.push([name, host]);
      return { host, root, node };
    };
    const notFound = mount("thread-not-found", <HostProvider value={{ client, now: () => new Date(), desktop: true, build: null }}><ThreadNotFound threadId="thr_00000000000000000000000000000000" onRedirect={() => {}} onNewThread={() => {}} /></HostProvider>);
    const banner = mount("port-busy-banner", <HostProvider value={{ client: offlineClient, now: () => new Date(), desktop: true, build: null }}><DesktopHostDownBanner /><div style={{ padding: 24, color: "var(--goat2-muted)" }}>GOAT bot chat</div></HostProvider>);
    const port: AddMachinePort = {
      listHosts: vi.fn().mockResolvedValue({ ok: true, value: { hosts: [] } }),
      connect: vi.fn<AddMachinePort["connect"]>().mockResolvedValue({ ok: true, value: { target: "100.78.33.125", alias: "goat2-tsrepro2", outcome: "connected", step: "done", machine: { nodeId: "ts-2", name: "tsrepro2" }, prepare: { host: "goat2-tsrepro2", status: "ready", stage: "complete", version: "goat2-v0.1.0-nightly.20261213.3", os: "linux", arch: "x64", serverHealthy: true, providersDiagnosed: [], serviceMode: "keepalive" } } }),
    };
    let dialog: ReturnType<typeof mount> | null = null;
    try {
      for (const m of [notFound, banner]) await act(async () => m.root.render(m.node));
      await expect.poll(() => notFound.host.querySelector("[data-thread-not-found]")?.textContent ?? "").toContain("Thread not found");
      expect(banner.host.querySelector("[data-host-port-busy]")?.textContent).toContain("Quit GOAT and open it again");
      await page.screenshot({ element: notFound.host, path: "../../../.vitest/e2e-fixes-thread-not-found-" + theme + ".png" });
      await page.screenshot({ element: banner.host, path: "../../../.vitest/e2e-fixes-port-busy-banner-" + theme + ".png" });
      dialog = mount("add-machine-keepalive", <AddMachineDialog port={port} onClose={() => {}} />);
      const opened = dialog;
      await act(async () => opened.root.render(opened.node));
      const input = document.querySelector<HTMLInputElement>('input[name="ssh-host"]')!;
      await act(async () => {
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, "100.78.33.125");
        input.dispatchEvent(new Event("input", { bubbles: true }));
      });
      await act(async () => [...document.querySelectorAll("button")].find((b) => b.textContent === "Connect")!.click());
      await expect.poll(() => document.querySelector("[data-add-machine-keepalive]")?.textContent ?? "").toContain("keepalive");
      const target = document.querySelector<HTMLElement>("[role=dialog]") ?? opened.host;
      await page.screenshot({ element: target, path: "../../../.vitest/e2e-fixes-add-machine-keepalive-" + theme + ".png" });
    } finally {
      for (const m of [notFound, banner, dialog]) if (m) act(() => m.root.unmount());
      for (const [, host] of shots) host.remove();
      client.close();
      offlineClient.close();
      fake.close();
      offline.close();
      delete (window as { goat2Host?: unknown }).goat2Host;
    }
  });
}
