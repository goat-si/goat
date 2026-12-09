// @vitest-environment jsdom
// Part 10 done condition 3 (PRD part10 index.md): a person pairs a phone by QR without a GOAT account. The QR carries this
// machine's private and Tailscale addresses (host, goat2_mobile_qr_direct_default), so the screen says how to pair over
// Tailscale and, honestly, that nothing pushes to a phone without an account. GOAT 1 words it as "Open Tailscale on this phone,
// turn it on, and sign in to the same tailnet as the hub." (apps/mobile/src/features/connection/pairingDiagnosticsCopy.ts:21)
// and "Show alerts from paired computers while GOAT is running." (apps/mobile/src/features/settings/
// GoatBotLocalNotificationsSettings.tsx:51; push "unavailable in the Connect beta", SettingsNotificationsRouteScreen.tsx:86
// @ 916b5ccc1b2). The host is the FakeHost phones + identity scenes behind a real HostClient.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import type { MachineIdentity } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import de from "../i18n/translations/de.ts";
import { DevicesSection } from "./DevicesSection.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = "2026-12-05T10:00:00.000Z";
const VIA_TAILSCALE =
  "To pair over Tailscale, open Tailscale on the phone, turn it on, and sign in to the same tailnet as this machine.";
const ALERTS_WHILE_OPEN = "Without an account, your phone gets alerts only while GOAT is open on it.";

const homeMac: MachineIdentity = {
  ownerName: "Jun Kim",
  machineName: "home-mac",
  account: "anonymous",
  tailscale: "running",
  machines: 2,
  needsConfirmation: false,
};

let cleanup: (() => void) | null = null;

afterEach(() => {
  cleanup?.();
  cleanup = null;
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
});

async function settle() {
  for (let i = 0; i < 8; i += 1) {
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
  }
}

async function mount(identity: MachineIdentity) {
  const fake = new FakeHost(demoWorld(), { now: () => NOW });
  fake.servePhones();
  fake.serveMachineIdentity(identity);
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  act(() => {
    root.render(
      <HostProvider value={{ client, now: () => new Date(NOW), desktop: true, build: null }}>
        <DevicesSection unavailable={<div>unavailable</div>} />
      </HostProvider>,
    );
  });
  cleanup = () => {
    act(() => root.unmount());
    client.close();
    container.remove();
  };
  await settle();
  return { fake, container };
}

async function click(container: HTMLElement, label: string) {
  const found = [...container.querySelectorAll("button")].find((b) => b.textContent?.trim() === label);
  if (!found) throw new Error(`no button "${label}" in: ${container.textContent}`);
  act(() => found.click());
  await settle();
}

function qrPanel(container: HTMLElement): HTMLElement | null {
  return container.querySelector<HTMLElement>("[data-phone-invite]");
}

describe("pairing a phone by QR without an account", () => {
  it("says the phone comes over Tailscale and gets alerts only while GOAT is open, then pairs it", async () => {
    const { fake, container } = await mount(homeMac);
    await click(container, "Pair a device");
    const panel = qrPanel(container);
    expect(panel, "the QR is on screen").not.toBeNull();
    expect(panel!.querySelector("svg")).not.toBeNull();
    expect(panel!.textContent).toContain("Scan with GOAT on your phone");
    expect(panel!.textContent).toContain(VIA_TAILSCALE);
    expect(panel!.textContent).toContain(ALERTS_WHILE_OPEN);

    act(() => fake.scanPhoneInvite("Jun's iPhone", "iOS", "482913"));
    await settle();
    expect(qrPanel(container)).toBeNull();
    expect(container.textContent).toContain("Jun's iPhone wants to connect");
    expect(container.textContent).toContain("482 913");
    await click(container, "Accept");
    expect(container.querySelector("[data-phone]")?.textContent).toContain("Jun's iPhone");
  });

  it("says it in the person's language", async () => {
    await loadWebLocale("de");
    setWebLocaleForTest("de");
    const { container } = await mount(homeMac);
    await click(container, "Gerät koppeln");
    const lines = qrPanel(container)?.querySelector("[data-phone-invite-no-account]");
    expect(lines?.textContent).toBe(de["settings.devices.anonTailscale"] + de["settings.devices.anonAlerts"]);
  });

  it("says nothing about Tailscale or alerts once the machines have a GOAT account", async () => {
    const { container } = await mount({ ...homeMac, account: "account" });
    await click(container, "Pair a device");
    const panel = qrPanel(container);
    expect(panel).not.toBeNull();
    expect(panel!.textContent).not.toContain(VIA_TAILSCALE);
    expect(panel!.textContent).not.toContain(ALERTS_WHILE_OPEN);
  });
});
