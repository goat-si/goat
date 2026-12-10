// @vitest-environment jsdom
// What a person sees of the GOAT desktop app in the Update dialog's App & servers tab. On this machine, inside
// the desktop app, the App row follows the app's own updater (GOAT 1: ElectronUpdater autoDownload, the
// "Update downloaded" toast with Restart, desktopUpdate.toast.tsx:55-72 @ 916b5ccc1b2), never the host's reason
// text. Elsewhere (another machine, or a browser with no desktop bridge) it says in one muted line that the app
// updates itself there.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { CommandValue } from "@goat2/contracts-rs";
import type { DesktopUpdateState } from "../../../../env.d.ts";
import { HostClient } from "../../../../host/client.ts";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import type { OutboxEntry } from "../../../../host/outbox.ts";
import type { ConnectionState, Transport } from "../../../../host/transport.ts";
import type { ClientFrame, HostFrame } from "../../../../host/wire.ts";
import { setWebLocaleForTest } from "../../../../i18n/index.ts";
import { DEFAULT_HOST_SETTINGS } from "../generalSettingsHost.ts";
import { V1I18n } from "../i18n.tsx";
import { UpdateEverythingDialog } from "./UpdateEverythingDialog.tsx";
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

class ScriptedTransport implements Transport {
  state: ConnectionState = "connecting";
  sent: Array<Readonly<Record<string, unknown>>> = [];
  private frames = new Set<(f: HostFrame) => void>();
  private states = new Set<(s: ConnectionState) => void>();
  send(f: ClientFrame) { this.sent.push(f as unknown as Readonly<Record<string, unknown>>); }
  onFrame(cb: (f: HostFrame) => void) { this.frames.add(cb); return () => this.frames.delete(cb); }
  onState(cb: (s: ConnectionState) => void) { this.states.add(cb); return () => this.states.delete(cb); }
  close() { this.setState("closed"); }
  setState(next: ConnectionState) { this.state = next; for (const cb of this.states) cb(next); }
  emit(frame: unknown) { for (const cb of this.frames) cb(frame as HostFrame); }
  last(type: string) { return this.sent.filter((f) => f["type"] === type).at(-1); }
  replyToLastCheck(value: unknown) {
    const reqId = this.last("fleet_update_check")?.["reqId"];
    if (typeof reqId !== "string") throw new Error("expected a fleet_update_check frame");
    this.emit({ type: "command_result", reqId, ok: true, value: value as CommandValue });
  }
  replySettings(settings: unknown) {
    const subId = this.last("subscribe_settings")?.["subId"];
    if (typeof subId !== "string") throw new Error("expected a subscribe_settings frame");
    this.emit({ type: "settings", subId, settings });
  }
}

const INSTALLED = "0.1.0-nightly.20261205.1";
const NEXT = "0.1.0-nightly.20261206.1";
// The rows exactly as goat2-host sends them (fleet_updater.rs probe_server: the desktop app is never selectable).
const appRow = (host: string, label: string) => ({
  id: host + ":desktop", host, machineLabel: label, kind: "desktop_app", currentVersion: INSTALLED,
  availableVersion: null, updateAvailable: false, selectable: false, reason: "managed by desktop app updater",
});
const serverRow = (host: string, label: string) => ({
  id: host + ":server", host, machineLabel: label, kind: "host_server", currentVersion: INSTALLED,
  availableVersion: INSTALLED, updateAvailable: false, selectable: false, reason: "up_to_date",
});
const fleet = (appAndServers: unknown[]) => ({
  checkedAt: "2026-12-05T12:00:00.000Z", checkingMore: false, appAndServers, runtimes: [], autoUpdate: [],
});
const MAC = [appRow("local", "MacBook Pro"), serverRow("local", "MacBook Pro"), serverRow("studio", "mac-studio")];

function desktopState(over: Partial<DesktopUpdateState> = {}): DesktopUpdateState {
  return {
    installPolicy: "restart-when-idle", pendingUpdate: null, recoveryStatus: null, hostArch: "arm64", appArch: "arm64",
    runningUnderArm64Translation: false, enabled: true, status: "up-to-date", channel: "nightly", currentVersion: INSTALLED,
    availableVersion: null, downloadedVersion: null, releaseNotes: [], omittedReleaseCount: 0, downloadPercent: null,
    checkedAt: "2026-12-05T11:59:00.000Z", message: null, errorContext: null, canRetry: false, pendingRestartReason: null,
    ...over,
  };
}

function installBridge(initial: DesktopUpdateState) {
  let push: ((next: DesktopUpdateState) => void) | null = null;
  const result = (state: DesktopUpdateState) => ({ accepted: true, completed: false, state });
  const bridge = {
    getUpdateState: vi.fn(async () => initial),
    onUpdateState: vi.fn((listener: (next: DesktopUpdateState) => void) => { push = listener; return () => { push = null; }; }),
    checkForUpdate: vi.fn(async () => ({ checked: true, state: initial })),
    downloadUpdate: vi.fn(async () => result(initial)),
    installUpdate: vi.fn(async () => result(initial)),
    setInstallPolicy: vi.fn(async (installPolicy: DesktopUpdateState["installPolicy"]) => ({ ...initial, installPolicy })),
  };
  Object.defineProperty(window, "goat2Desktop", { configurable: true, value: bridge });
  cleanups.push(() => { Reflect.deleteProperty(window, "goat2Desktop"); });
  return { bridge, push: (next: DesktopUpdateState) => act(() => { push?.(next); }) };
}

const cleanups: Array<() => void> = [];
beforeEach(() => {
  setWebLocaleForTest("en");
  const origRO = globalThis.ResizeObserver;
  const origMM = window.matchMedia;
  const origGA = Element.prototype.getAnimations;
  Object.defineProperty(globalThis, "ResizeObserver", {
    configurable: true,
    value: class { observe() {} unobserve() {} disconnect() {} },
  });
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    value: vi.fn().mockReturnValue({ matches: false, addEventListener: vi.fn(), removeEventListener: vi.fn() }),
  });
  Object.defineProperty(Element.prototype, "getAnimations", { configurable: true, value: () => [] });
  cleanups.push(() => {
    Object.defineProperty(globalThis, "ResizeObserver", { configurable: true, value: origRO });
    Object.defineProperty(window, "matchMedia", { configurable: true, value: origMM });
    Object.defineProperty(Element.prototype, "getAnimations", { configurable: true, value: origGA });
  });
});
afterEach(() => {
  while (cleanups.length > 0) cleanups.pop()?.();
  document.body.innerHTML = "";
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});

const settle = () => act(async () => { await Promise.resolve(); await Promise.resolve(); await Promise.resolve(); });

async function openWith(value: unknown, settings: unknown = DEFAULT_HOST_SETTINGS) {
  const transport = new ScriptedTransport();
  let entries: OutboxEntry[] = [];
  const outbox = { load: () => entries, save: (next: OutboxEntry[]) => { entries = next; } };
  const client = new HostClient(transport, { outbox, cache: null, demo: null });
  transport.setState("open");
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  cleanups.push(() => { act(() => root.unmount()); container.remove(); client.close(); });
  act(() => {
    root.render(
      <V1I18n>
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <UpdateEverythingDialog open={true} onOpenChange={() => {}} />
        </HostProvider>
      </V1I18n>,
    );
  });
  act(() => { transport.replyToLastCheck(value); });
  await settle();
  act(() => { transport.replySettings(settings); });
  await settle();
  return transport;
}

function row(id: string): HTMLElement {
  const el = document.querySelector<HTMLElement>('[data-fleet-row="' + id + '"]');
  if (!el) throw new Error("expected row " + id);
  return el;
}
const buttonIn = (scope: ParentNode, label: string) =>
  [...scope.querySelectorAll<HTMLButtonElement>("button")].find((el) => el.textContent?.trim() === label);
const footerButton = () => document.querySelector<HTMLButtonElement>("[data-fleet-update-apply]");

/** Nothing about the row reads as a failure, nothing is a dead checkbox, and the host's reason never shows. */
function expectCalmRow(el: HTMLElement) {
  expect(el.querySelector('[data-slot="checkbox"]')).toBeNull();
  expect(el.querySelector('[role="alert"]')).toBeNull();
  expect(el.querySelector(".text-error-foreground")).toBeNull();
  expect(el.textContent).not.toContain("managed by desktop app updater");
}

describe("the GOAT desktop app row", () => {
  it("#4262: after an update the Windows installer refused, names the installer's reason and the folder", async () => {
    const folder = "C:\\Users\\Jane Doe\\AppData\\Local\\Programs\\GOAT 2 (Nightly).update-old";
    installBridge(desktopState({
      status: "downloaded", availableVersion: NEXT, downloadedVersion: NEXT, downloadPercent: 100, notAppliedVersion: NEXT,
      lastInstallFailure: { version: NEXT, installerExitCode: 6, folder },
    }));
    await openWith(fleet(MAC));
    const alert = row("local:desktop").querySelector<HTMLElement>("[data-desktop-app-failure]");
    expect(alert?.getAttribute("role")).toBe("alert");
    expect(alert?.textContent).toBe(
      "Update v" + NEXT + " did not install because a folder from an earlier update is in the way: " + folder +
        ". Move it somewhere else, then install the update again.",
    );
  });

  it("#4262: names the custom folder when the installer refused it (exit 8)", async () => {
    installBridge(desktopState({ lastInstallFailure: { version: NEXT, installerExitCode: 8, folder: "D:\\Tools\\GOAT" } }));
    await openWith(fleet(MAC));
    expect(row("local:desktop").querySelector("[data-desktop-app-failure]")?.textContent).toBe(
      "Update v" + NEXT + " did not install because GOAT is in a custom folder that an update cannot replace: D:\\Tools\\GOAT. Uninstall GOAT, then run the new installer.",
    );
  });

  it("names the process that kept GOAT's folder busy instead of offering the same restart again in silence", async () => {
    installBridge(desktopState({
      status: "downloaded", availableVersion: NEXT, downloadedVersion: NEXT, downloadPercent: 100, notAppliedVersion: NEXT,
      lastInstallFailure: { version: NEXT, installerExitCode: null, folder: null, helperExitCode: 2, reason: "blocked", blocker: "goat2-host (pid 4242)" },
    }));
    await openWith(fleet(MAC));
    const alert = row("local:desktop").querySelector<HTMLElement>("[data-desktop-app-failure]");
    expect(alert?.getAttribute("role")).toBe("alert");
    expect(alert?.textContent).toBe(
      "Update v" + NEXT + " did not install because goat2-host (pid 4242) was still running from the GOAT folder. Quit it, or end it in Task Manager, then install the update again.",
    );
  });

  it("says the downloaded version did not install when the helper left no reason", async () => {
    installBridge(desktopState({
      status: "downloaded", availableVersion: NEXT, downloadedVersion: NEXT, downloadPercent: 100, notAppliedVersion: NEXT,
    }));
    await openWith(fleet(MAC));
    expect(row("local:desktop").querySelector("[data-desktop-app-failure]")?.textContent).toBe(
      "Update v" + NEXT + " did not install, so GOAT started the version you had. GOAT will not restart for this update on its own; install it again when you are ready.",
    );
  });

  it("groups a development desktop and its unfed local server while preserving actual errors", async () => {
    setWebLocaleForTest("ko");
    installBridge(desktopState({ enabled: false, status: "disabled", channel: "dev", currentVersion: "0.0.0" }));
    await openWith(fleet([
      appRow("local", "This machine"),
      { ...serverRow("local", "This machine"), currentVersion: "0.0.0", availableVersion: null, reason: "release base URL not configured" },
      { ...serverRow("remote", "Build Mac"), availableVersion: null, reason: "network refused" },
    ]));
    const panel = document.querySelector('[data-fleet-panel="app_and_servers"]');
    expect(panel?.querySelector("[data-fleet-development-build]")?.textContent).toContain("GOAT 2 개발 빌드");
    expect(panel?.querySelector('[data-fleet-row="local:server"]')).toBeNull();
    expect(panel?.textContent).not.toMatch(/This machine|0\.0\.0|release base URL/);
    expect(row("remote:server").querySelector('[role="alert"]')?.textContent).toContain("network refused");
    expect(footerButton()).toBeNull();
    expect(document.querySelector("[data-fleet-tab-count]")).toBeNull();
  });

  it("keeps a local network error visible even in a development desktop", async () => {
    installBridge(desktopState({ enabled: false, status: "disabled", channel: "dev", currentVersion: "0.0.0" }));
    await openWith(fleet([{ ...serverRow("local", "This machine"), currentVersion: "0.0.0", availableVersion: null, reason: "network refused" }]));
    expect(row("local:server").querySelector('[role="alert"]')?.textContent).toContain("network refused");
  });
  it("in a browser, says the app updates itself on this machine, muted, with no checkbox", async () => {
    await openWith(fleet(MAC));
    const app = row("local:desktop");
    expect(app.textContent).toContain("MacBook Pro");
    expect(app.textContent).toContain("GOAT Desktop · " + INSTALLED);
    expect(app.textContent).toContain("The app updates itself on this machine.");
    expectCalmRow(app);
  });

  it("in the desktop app and up to date, shows the installed version and Up to date", async () => {
    installBridge(desktopState());
    await openWith(fleet(MAC));
    const app = row("local:desktop");
    expect(app.textContent).toContain("GOAT Desktop · " + INSTALLED);
    expect(app.textContent).toContain("Up to date");
    expectCalmRow(app);
    expect(buttonIn(app, "Restart to update")).toBeUndefined();
  });

  it("while checking and then downloading, shows the state with the download's progress", async () => {
    const { push } = installBridge(desktopState({ status: "checking" }));
    await openWith(fleet(MAC));
    expect(row("local:desktop").textContent).toContain("Checking for updates…");
    push(desktopState({ status: "downloading", availableVersion: NEXT, downloadPercent: 42.4 }));
    const app = row("local:desktop");
    expect(app.textContent).toContain(INSTALLED + " → " + NEXT);
    expect(app.textContent).toContain("Downloading… 42%");
    expect(app.querySelector('[role="progressbar"]')?.getAttribute("aria-valuenow")).toBe("42");
    expectCalmRow(app);
  });

  it("when the update is downloaded, offers a single Restart to update button in the footer", async () => {
    const { bridge } = installBridge(desktopState({ status: "downloaded", availableVersion: NEXT, downloadedVersion: NEXT, downloadPercent: 100 }));
    await openWith(fleet(MAC));
    const app = row("local:desktop");
    expect(app.textContent).toContain(INSTALLED + " → " + NEXT);
    expect(app.textContent).toContain("Downloaded. GOAT restarts to install it when no thread is running.");
    expectCalmRow(app);
    expect(document.querySelector('[data-fleet-tab-count="app_and_servers"]')?.textContent).toBe("1");
    expect(footerButton()?.textContent).toBe("Restart to update");
    expect(footerButton()?.disabled).toBe(false);
    expect(buttonIn(app, "Restart to update")).toBeUndefined();
    await act(async () => { footerButton()?.click(); });
    expect(bridge.installUpdate).toHaveBeenCalledTimes(1);
  });

  it("when downloaded but threads are running, says it waits for them", async () => {
    installBridge(desktopState({ status: "downloaded", availableVersion: NEXT, downloadedVersion: NEXT, pendingRestartReason: "running-work" }));
    await openWith(fleet(MAC));
    expect(row("local:desktop").textContent).toContain("Downloaded. GOAT restarts to install it when running threads finish.");
  });

  it("with automatic updates off, says so and offers the download by hand", async () => {
    const { bridge } = installBridge(desktopState({ status: "available", availableVersion: NEXT, installPolicy: "paused" }));
    await openWith(fleet(MAC));
    const app = row("local:desktop");
    expect(app.textContent).toContain(INSTALLED + " → " + NEXT);
    expect(app.textContent).toContain("Automatic updates are off.");
    expectCalmRow(app);
    await act(async () => { buttonIn(app, "Download")?.click(); });
    expect(bridge.downloadUpdate).toHaveBeenCalledTimes(1);
  });

  it("when a download fails, shows the error with Retry and the manual download link", async () => {
    const { bridge } = installBridge(desktopState({
      status: "error", errorContext: "download", availableVersion: NEXT, canRetry: true,
      message: "Could not download the update: connection reset",
    }));
    await openWith(fleet(MAC));
    const app = row("local:desktop");
    expect(app.querySelector('[role="alert"]')?.textContent).toContain("Could not download the update: connection reset");
    expect(app.querySelector('[data-slot="checkbox"]')).toBeNull();
    const link = app.querySelector<HTMLAnchorElement>("a");
    expect(link?.textContent).toBe("Download v" + NEXT + " from GitHub");
    expect(link?.getAttribute("href")).toBe("https://github.com/goat-si/goat2-releases/releases/tag/goat2-v" + NEXT);
    await act(async () => { buttonIn(app, "Retry")?.click(); });
    expect(bridge.downloadUpdate).toHaveBeenCalledTimes(1);
  });

  it("for another machine's app, says in a muted line that it updates itself there", async () => {
    installBridge(desktopState({ status: "downloaded", availableVersion: NEXT, downloadedVersion: NEXT }));
    await openWith(fleet([...MAC, appRow("studio", "mac-studio")]));
    const remote = row("studio:desktop");
    expect(remote.textContent).toContain("The app updates itself on that machine.");
    expect(remote.textContent).not.toContain("Restart to update");
    expectCalmRow(remote);
  });

  it("when an automatic download fails, keeps the update offered with the error, Retry and the manual link", async () => {
    // updateMachine.ts downloadFailure: the offer stays "available", with the download error beside it.
    const { bridge } = installBridge(desktopState({
      status: "available", errorContext: "download", availableVersion: NEXT, canRetry: true,
      message: "Could not download the update: connection reset",
    }));
    await openWith(fleet(MAC));
    const app = row("local:desktop");
    expect(app.querySelector('[role="alert"]')?.textContent).toContain("Could not download the update: connection reset");
    expect(app.querySelector<HTMLAnchorElement>("a")?.textContent).toBe("Download v" + NEXT + " from GitHub");
    await act(async () => { buttonIn(app, "Retry")?.click(); });
    expect(bridge.downloadUpdate).toHaveBeenCalledTimes(1);
  });

  it("shows a genuine host error on another machine's app row as an error", async () => {
    await openWith(fleet([...MAC, { ...appRow("studio", "mac-studio"), reason: "Info.plist could not be read" }]));
    const remote = row("studio:desktop");
    expect(remote.querySelector('[role="alert"]')?.textContent).toContain("Info.plist could not be read");
    expect(remote.textContent).not.toContain("updates itself");
  });

  it("in the desktop app, shows this machine's app row even when the host calls it up to date", async () => {
    installBridge(desktopState({ status: "downloaded", availableVersion: NEXT, downloadedVersion: NEXT }));
    await openWith(fleet([{ ...appRow("local", "MacBook Pro"), reason: "up_to_date" }, serverRow("local", "MacBook Pro")]));
    expect(footerButton()?.textContent).toBe("Restart to update");
  });

  it("in the desktop app, shows this machine's app row even when the host does not report the app", async () => {
    installBridge(desktopState({ status: "downloaded", availableVersion: NEXT, downloadedVersion: NEXT }));
    await openWith(fleet([serverRow("local", "MacBook Pro"), serverRow("studio", "mac-studio")]));
    const app = row("local:desktop");
    expect(app.textContent).toContain("MacBook Pro");
    expect(footerButton()?.textContent).toBe("Restart to update");
    expect(document.querySelectorAll('[data-fleet-row="local:desktop"]').length).toBe(1);
  });

  it("turning the app & server switch back on lets the app download on its own", async () => {
    const { bridge, push } = installBridge(desktopState({ status: "available", availableVersion: NEXT, installPolicy: "paused" }));
    await openWith(fleet(MAC), { ...DEFAULT_HOST_SETTINGS, automaticServerUpdates: false });
    const serverSwitch = document.querySelector<HTMLElement>("[data-fleet-auto-servers]");
    expect(serverSwitch?.getAttribute("aria-checked")).toBe("false");
    act(() => { serverSwitch?.click(); });
    expect(bridge.setInstallPolicy).toHaveBeenCalledWith("install-on-quit");
    // The desktop updater starts the download itself (DesktopUpdates.setInstallPolicy) and pushes its state.
    push(desktopState({ status: "downloading", availableVersion: NEXT, downloadPercent: 5 }));
    expect(row("local:desktop").textContent).toContain("Downloading… 5%");
    expect(bridge.downloadUpdate).not.toHaveBeenCalled();
  });
});
