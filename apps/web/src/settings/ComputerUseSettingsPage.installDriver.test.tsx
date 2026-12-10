// @vitest-environment jsdom
// Settings > Computer use > Install driver on a Linux or Windows host whose answer says driverState "not_installed":
// the one-click install, its Installing… / installed / failed states, the re-check after it, and the Linux session
// checks the host reports before any driver is installed.
import { act, type ReactElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ComputerUsePermissions } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { ComputerUseSettingsMain } from "./ComputerUseSettingsPage.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const NOT_INSTALLED_LINUX: ComputerUsePermissions = {
  platform: "linux",
  state: "driver_unavailable",
  accessibility: "unknown",
  screenRecording: "unknown",
  nextStep:
    "The computer use driver is not installed on this host yet. Select Install driver in Settings > Computer use (or run `goat2 computer-use install-driver` on this host), then check again. Installing it does not turn computer use on.",
  panes: {
    accessibility: { url: "about:blank", name: "Desktop Accessibility" },
    screenRecording: { url: "about:blank", name: "Screen Capture" },
  },
  checkedAt: 1730000000000,
  enabled: true,
  driverState: "not_installed",
  linuxSession: {
    displayServer: "x11",
    session: "ready",
    atspi: "ready",
    capture: "ready",
    input: "limited",
    uinputWritable: false,
  },
};

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

/** Waits (bounded to 3 s) until `check` stops throwing; each turn lets React apply what arrived. */
async function until(check: () => void): Promise<void> {
  const deadline = performance.now() + 3_000;
  for (;;) {
    await act(async () => {
      await new Promise<void>((resolve) => setImmediate(resolve));
    });
    try {
      check();
      return;
    } catch (err) {
      if (performance.now() > deadline) throw err;
    }
  }
}

function makeClient(permissions: ComputerUsePermissions): { fake: FakeHost; client: HostClient } {
  const fake = new FakeHost(demoWorld(), { runStepMs: 60_000 });
  fake.enableComputerUsePermissionsScene(permissions);
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  cleanups.push(() => client.close());
  return { fake, client };
}

async function render(client: HostClient, element: ReactElement): Promise<HTMLDivElement> {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(<HostProvider value={{ client, now: () => new Date(0), desktop: false, build: null }}>{element}</HostProvider>);
  });
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  // The first permissions answer has arrived once the Windows/Linux checklist shows.
  await until(() => expect(container.querySelector("[data-cua-platform-checklist]")).not.toBeNull());
  return container;
}

function installButton(container: HTMLElement): HTMLButtonElement | null {
  return container.querySelector<HTMLButtonElement>('button[data-cua-install-driver=""]');
}

function itemStatus(container: HTMLElement, id: string): string {
  return container.querySelector(`[data-cua-readiness-item="${id}"]`)?.textContent ?? "";
}

/** Holds each install until the test releases it, so the Installing… state can be seen. */
function holdInstalls(client: HostClient) {
  const original = client.command.bind(client);
  const releases: Array<() => void> = [];
  const calls: string[] = [];
  vi.spyOn(client, "command").mockImplementation(async (body, ...rest) => {
    calls.push(body.type);
    if (body.type === "computer_use_install_driver") await new Promise<void>((resolve) => releases.push(resolve));
    return original(body, ...rest);
  });
  return { calls, release: () => releases.shift()?.() };
}

describe("Settings > Computer use > Install driver", () => {
  it("offers Install driver instead of the no-driver banner and shows the session checks before a driver exists", async () => {
    const { client } = makeClient(NOT_INSTALLED_LINUX);
    const container = await render(client, <ComputerUseSettingsMain />);

    expect(installButton(container)?.textContent).toBe("Install driver");
    expect(container.textContent).not.toContain("has no computer use driver");
    // The banner replaces the host's next step text (it says the same thing).
    expect(container.querySelector("[data-cua-non-mac-next-step]")).toBeNull();
    expect(container.querySelector('[data-cua-helper-card=""]')?.textContent).toContain("Not installed");

    expect(itemStatus(container, "display_server")).toContain("Ready");
    expect(itemStatus(container, "atspi")).toContain("Ready");
    expect(itemStatus(container, "capture")).toContain("Ready");
    expect(itemStatus(container, "input")).toContain("Limited");
    expect(container.querySelector('[data-cua-readiness-command="input"]')?.textContent).toContain(
      "/etc/udev/rules.d/60-goat-uinput.rules",
    );
    expect(container.querySelector('[data-cua-readiness-item="input"]')?.textContent).toContain("Foreground input works now");
  });

  it("installs on click, shows Installing…, then checks again and leaves only the confirmation", async () => {
    const { client } = makeClient(NOT_INSTALLED_LINUX);
    const held = holdInstalls(client);
    const container = await render(client, <ComputerUseSettingsMain />);
    const checksBefore = held.calls.filter((t) => t === "computer_use_permissions").length;

    await act(async () => {
      installButton(container)!.click();
    });
    expect(installButton(container)?.textContent).toBe("Installing…");
    expect(installButton(container)?.disabled).toBe(true);
    // A second click while installing sends nothing more.
    await act(async () => {
      installButton(container)!.click();
    });
    expect(held.calls.filter((t) => t === "computer_use_install_driver")).toHaveLength(1);

    held.release();
    await until(() => expect(container.querySelector("[data-cua-install-driver-done]")).not.toBeNull());
    expect(held.calls.filter((t) => t === "computer_use_permissions").length).toBeGreaterThan(checksBefore);
    expect(installButton(container)).toBeNull();
    expect(container.querySelector("[data-cua-install-driver-done]")?.textContent).toContain("0.73.1-goat.9");
  });

  it("keeps the host's refusal message and lets the person try again", async () => {
    const { client } = makeClient(NOT_INSTALLED_LINUX);
    const original = client.command.bind(client);
    vi.spyOn(client, "command").mockImplementation(async (body, ...rest) => {
      if (body.type === "computer_use_install_driver") {
        return {
          type: "command_result",
          reqId: "r",
          ok: false,
          error: {
            code: "internal",
            reason: "computer_use_driver_install_failed",
            message: "Downloading the pinned computer use driver failed. Check that this host can reach github.com over HTTPS.",
            retryable: true,
          },
        };
      }
      return original(body, ...rest);
    });
    const container = await render(client, <ComputerUseSettingsMain />);
    await act(async () => {
      installButton(container)!.click();
    });
    await until(() => expect(container.querySelector('[data-cua-install-driver-error=""]')).not.toBeNull());
    const alert = container.querySelector('[data-cua-install-driver-error=""]');
    expect(alert?.textContent).toContain("The driver was not installed.");
    expect(alert?.textContent).toContain("reach github.com over HTTPS");
    expect(installButton(container)?.disabled).toBe(false);
  });

  it("offers it on a Windows host too, and never where the host cannot install one", async () => {
    const windows = makeClient({ ...NOT_INSTALLED_LINUX, platform: "windows", linuxSession: undefined } as ComputerUsePermissions);
    const winContainer = await render(windows.client, <ComputerUseSettingsMain />);
    expect(installButton(winContainer)).not.toBeNull();

    const { linuxSession: _drop, ...rest } = NOT_INSTALLED_LINUX;
    const missing = makeClient({
      ...rest,
      driverState: "missing",
      nextStep: "Reinstall the complete GOAT 2 package so cua-driver and its companion files sit beside goat2-host.",
    });
    const missingContainer = await render(missing.client, <ComputerUseSettingsMain />);
    expect(installButton(missingContainer)).toBeNull();
    expect(missingContainer.querySelector("[data-cua-non-mac-next-step]")?.textContent).toContain("Reinstall");
  });
});
