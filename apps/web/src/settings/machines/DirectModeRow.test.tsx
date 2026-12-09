// @vitest-environment jsdom
// Settings › Machines › On this computer: direct connections in three modes (TS-1 HostSettings.directMode, Pen op
// direct.set mode; docs/design/pen-lan-off.md "Tailscale and Pen 2 coexistence"). A host that reports
// host_status.lanConnections.mode gets the 3-option control (Off (relay only) · Tailnet direct · LAN + Tailnet) saved
// with update_settings({ directMode }); a host without it (before TS-1, or not decided yet) keeps the on/off switch.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { HostClient } from "../../host/client.ts";
import { demoWorld } from "../../host/demoWorld.ts";
import { FakeHost } from "../../host/fakeHost.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import { memoryStorage } from "../../host/outbox.ts";
import { OnThisMachineSection } from "./MachineControls.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = "2026-12-09T10:00:00.000Z";
let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.body.innerHTML = "";
});

async function settle() {
  for (let i = 0; i < 10; i += 1) {
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0)); // discipline-allow: test-fixed-sleep zero-delay yield so the fake host's queued frames reach React, no fake child
    });
  }
}

async function mount(fake: FakeHost) {
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  act(() => {
    root.render(
      <HostProvider value={{ client, now: () => new Date(NOW), desktop: true, build: null }}>
        <OnThisMachineSection />
      </HostProvider>,
    );
  });
  cleanup = () => {
    act(() => root.unmount());
    client.close();
    container.remove();
  };
  await settle();
  return { container, client };
}

const group = (c: HTMLElement) => c.querySelector<HTMLElement>('[data-machine-control="direct-mode"]');
const option = (c: HTMLElement, mode: string) => c.querySelector<HTMLButtonElement>(`[data-direct-mode-option="${mode}"]`);
const checked = (c: HTMLElement) =>
  [...c.querySelectorAll<HTMLButtonElement>("[data-direct-mode-option]")]
    .filter((b) => b.getAttribute("aria-checked") === "true")
    .map((b) => b.getAttribute("data-direct-mode-option"));
const legacySwitch = (c: HTMLElement) => c.querySelector('[data-machine-control="lan-connections"]');
const notes = (c: HTMLElement) => c.querySelector("[data-lan-connections-notes]")?.textContent ?? "";

describe("Direct connections (three modes)", () => {
  it("shows the person's mode as a radio group with the three choices and saves each one as directMode", async () => {
    const fake = new FakeHost(demoWorld(), { now: () => NOW });
    fake.serveLanConnections({ directModes: true, mode: "tailnet" });
    const { container } = await mount(fake);
    expect(legacySwitch(container)).toBeNull();
    expect(group(container)?.getAttribute("role")).toBe("radiogroup");
    expect([...container.querySelectorAll("[data-direct-mode-option]")].map((b) => b.textContent)).toEqual([
      "Off (relay only)",
      "Tailnet direct",
      "LAN + Tailnet",
    ]);
    expect(checked(container)).toEqual(["tailnet"]);
    // The live listener Pen reports for this mode.
    expect(notes(container)).toContain("100.64.0.10:47021");

    act(() => option(container, "lan")?.click());
    await settle();
    expect(checked(container)).toEqual(["lan"]);
    expect(fake.settingsSnapshot().directMode).toBe("lan");
    expect(fake.settingsSnapshot().lanConnections).toBe(true);
    expect(notes(container)).toContain("192.0.2.10:47021");

    act(() => option(container, "off")?.click());
    await settle();
    expect(checked(container)).toEqual(["off"]);
    expect(fake.settingsSnapshot().directMode).toBe("off");
    expect(fake.settingsSnapshot().lanConnections).toBe(false);
    expect(notes(container)).not.toContain(":47021");
  });

  it("says why direct stays on without a relay, in tailnet mode too", async () => {
    const fake = new FakeHost(demoWorld(), { now: () => NOW });
    fake.serveLanConnections({ directModes: true, mode: "tailnet", relayless: true });
    const { container } = await mount(fake);
    expect(notes(container)).toContain("has no relay");
  });

  it("keeps the on/off switch on a host that does not report a mode (before TS-1)", async () => {
    const fake = new FakeHost(demoWorld(), { now: () => NOW });
    fake.serveLanConnections({ setting: true });
    const { container } = await mount(fake);
    expect(group(container)).toBeNull();
    expect(legacySwitch(container)?.getAttribute("aria-checked")).toBe("true");
  });

  it("allows Off and Tailnet direct on Windows (relay only) while keeping LAN locked off", async () => {
    const fake = new FakeHost(demoWorld(), { now: () => NOW });
    fake.serveLanConnections({ directModes: true, relayOnly: true });
    const { container } = await mount(fake);
    expect(checked(container)).toEqual(["off"]);
    expect(option(container, "off")?.getAttribute("aria-disabled")).toBeNull();
    expect(option(container, "tailnet")?.getAttribute("aria-disabled")).toBeNull();
    expect(option(container, "lan")?.getAttribute("aria-disabled")).toBe("true");
    // Clicking LAN changes nothing and never turns lanConnections on.
    expect(option(container, "off")?.tabIndex).toBe(0);
    act(() => option(container, "lan")?.click());
    await settle();
    expect(checked(container)).toEqual(["off"]);
    expect(fake.settingsSnapshot().lanConnections).not.toBe(true);
    // Tailnet direct is selectable without enabling LAN.
    act(() => option(container, "tailnet")?.click());
    await settle();
    expect(checked(container)).toEqual(["tailnet"]);
    expect(fake.settingsSnapshot().directMode).toBe("tailnet");
    expect(fake.settingsSnapshot().lanConnections).not.toBe(true);
    expect(notes(container)).toContain("Windows uses your relay only");
  });

  it("drops the 'nothing listens' hint while an Add a machine lease holds the listener open", async () => {
    const fake = new FakeHost(demoWorld(), { now: () => NOW });
    fake.serveLanConnections({ directModes: true, mode: "off" });
    const { container, client } = await mount(fake);
    expect(container.querySelector("[data-direct-mode-hint]")?.textContent).toContain("Nothing listens");
    await act(async () => {
      await client.lanLease("dialog-1", false);
    });
    await settle();
    expect(checked(container)).toEqual(["off"]);
    expect(container.querySelector("[data-direct-mode-hint]")).toBeNull();
    expect(notes(container)).toContain("while Add a machine is open");
    expect(notes(container)).toContain("192.0.2.10:47021");
  });

  it("moves the choice with the arrow keys, as a radio group does", async () => {
    const fake = new FakeHost(demoWorld(), { now: () => NOW });
    fake.serveLanConnections({ directModes: true, mode: "off" });
    const { container } = await mount(fake);
    act(() => {
      option(container, "off")?.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }));
    });
    await settle();
    expect(checked(container)).toEqual(["tailnet"]);
    expect(document.activeElement).toBe(option(container, "tailnet"));
  });
});
