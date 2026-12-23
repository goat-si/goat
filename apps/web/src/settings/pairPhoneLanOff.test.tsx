// @vitest-environment jsdom
// Accountless Tailscale pairing with connections on this network off (docs/design/pen-lan-off.md). A fresh install
// with no GOAT account stores the switch off (crates/goat2-host/src/pen_lan.rs settle_fresh_install), so Pen runs no
// direct listener, its invite answer names no address and create_phone_invite is refused (goat2-host-mesh phones.rs
// NoPath): "Pair a device" failed with the host's English refusal. The person now turns the switch on from the pairing
// panel (their choice, saved as the same setting as Settings › Machines), the QR follows once Pen listens, and the
// setting stays on so the phone keeps reaching this machine after pairing. Windows is relay only (rule 3): it says to
// sign in. The host is FakeHost behind a real HostClient.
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
import ko from "../i18n/translations/ko.ts";
import { DevicesSection } from "./DevicesSection.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = "2026-12-08T10:00:00.000Z";
const OFFER_TITLE = "Let your phone reach this computer";
const TURN_ON = "Turn on and pair";

const noAccount: MachineIdentity = { ownerName: "Jun Kim", machineName: "home-mac", account: "anonymous", tailscale: "running", machines: 1, needsConfirmation: false };

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
});

async function settle() {
  for (let i = 0; i < 10; i += 1) {
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0)); // discipline-allow: test-fixed-sleep zero-delay yield so the fake host's queued frames reach React, no fake child
    });
  }
}

async function mount(identity: MachineIdentity | null, setup: (fake: FakeHost) => void) {
  const fake = new FakeHost(demoWorld(), { now: () => NOW });
  if (identity !== null) fake.serveMachineIdentity(identity);
  setup(fake);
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
  const unmount = () => act(() => root.unmount());
  return { fake, client, container, unmount };
}

async function click(container: HTMLElement, label: string) {
  const found = [...container.querySelectorAll("button")].find((b) => b.textContent?.trim() === label);
  if (!found) throw new Error(`no button "${label}" in: ${container.textContent}`);
  act(() => found.click());
  await settle();
}

const qr = (c: HTMLElement) => c.querySelector<HTMLElement>("[data-phone-invite]");
const offer = (c: HTMLElement) => c.querySelector<HTMLElement>("[data-phone-lan-offer]");
const alertText = (c: HTMLElement) => c.querySelector<HTMLElement>("[role=alert]")?.textContent ?? null;

describe("pairing a phone without an account while connections on this network are off", () => {
  it("offers to turn them on, shows the QR once Pen listens, and keeps them on after the phone is paired", async () => {
    const { fake, container } = await mount(noAccount, (f) => {
      f.servePhones({ relay: false });
      f.serveLanConnections({ setting: false, relayless: true });
    });
    await click(container, "Pair a device");
    expect(alertText(container), "no host refusal: the panel says what is needed").toBeNull();
    expect(qr(container)).toBeNull();
    expect(offer(container)?.textContent).toContain(OFFER_TITLE);
    expect(offer(container)?.textContent).toContain("Connections on this network");
    expect(fake.phoneInviteCalls, "no invite is made before the person chooses").toBe(0);

    await click(container, TURN_ON);
    expect(fake.settingsSnapshot().lanConnections, "the person's choice is the saved setting").toBe(true);
    expect(offer(container)).toBeNull();
    expect(qr(container), "the QR now carries this machine's Tailscale and private addresses").not.toBeNull();

    act(() => fake.scanPhoneInvite("Jun's iPhone", "iOS", "482913"));
    await settle();
    await click(container, "Accept");
    expect(container.querySelector("[data-phone]")?.textContent).toContain("Jun's iPhone");
    expect(fake.settingsSnapshot().lanConnections, "after pairing the phone still reaches this machine").toBe(true);
  });

  it("cancels the offer without changing anything", async () => {
    const { fake, container } = await mount(noAccount, (f) => {
      f.servePhones({ relay: false });
      f.serveLanConnections({ setting: false });
    });
    await click(container, "Pair a device");
    const cancel = offer(container)?.querySelector<HTMLButtonElement>("[data-phone-lan-offer-cancel]");
    expect(cancel).toBeTruthy();
    act(() => cancel!.click());
    await settle();
    expect(offer(container)).toBeNull();
    expect(fake.settingsSnapshot().lanConnections).toBe(false);
    expect(fake.phoneInviteCalls).toBe(0);
  });

  it("says why when Pen cannot open its listener, and makes no QR", async () => {
    const { fake, container } = await mount(noAccount, (f) => {
      f.servePhones({ relay: false });
      f.serveLanConnections({ setting: false, bindError: "address already in use" });
    });
    await click(container, "Pair a device");
    await click(container, TURN_ON);
    expect(qr(container)).toBeNull();
    expect(alertText(container)).toBe("This computer couldn't accept connections on this network: address already in use");
    expect(fake.phoneInviteCalls).toBe(0);
  });

  it("asks again from an expired code's button when connections were turned off meanwhile, and makes no invite", async () => {
    const { fake, container } = await mount(noAccount, (f) => {
      f.servePhones();
      f.serveLanConnections({ setting: true });
    });
    await click(container, "Pair a device");
    expect(qr(container)).not.toBeNull();
    const inviteId = fake["phoneInvite"]!.inviteId;
    act(() => {
      fake.serveLanConnections({ setting: false });
      fake["endPhoneInvite"](inviteId, "expired");
    });
    await settle();
    const made = fake.phoneInviteCalls;
    await click(container, "Generate new code");
    expect(offer(container)?.textContent).toContain(OFFER_TITLE);
    expect(container.querySelector("[data-phone-invite-notice]")).toBeNull();
    expect(fake.phoneInviteCalls).toBe(made);
  });

  it("on Windows (relay only) says to sign in instead of offering the switch", async () => {
    const { fake, container } = await mount(noAccount, (f) => {
      f.servePhones({ relay: false });
      f.serveLanConnections({ relayOnly: true });
    });
    await click(container, "Pair a device");
    expect(offer(container)).toBeNull();
    expect(container.querySelector("[data-phone-windows-sign-in]")?.textContent).toBe(
      "Windows computers connect to phones through a GOAT account. Sign in on this computer to pair a phone.",
    );
    expect(fake.phoneInviteCalls).toBe(0);
  });

  it("pairs at once when connections are already on", async () => {
    const { container } = await mount(noAccount, (f) => {
      f.servePhones({ relay: false });
      f.serveLanConnections({ setting: true });
    });
    await click(container, "Pair a device");
    expect(offer(container)).toBeNull();
    expect(qr(container)).not.toBeNull();
  });

  it("pairs at once on a signed-in machine (the phone comes over its relay)", async () => {
    const { container } = await mount({ ...noAccount, account: "account" }, (f) => {
      f.servePhones();
      f.serveLanConnections({ setting: false });
    });
    await click(container, "Pair a device");
    expect(offer(container)).toBeNull();
    expect(qr(container)).not.toBeNull();
  });

  it("says it in the person's language", async () => {
    await loadWebLocale("ko");
    setWebLocaleForTest("ko");
    const { container } = await mount(noAccount, (f) => {
      f.servePhones({ relay: false });
      f.serveLanConnections({ setting: false });
    });
    await click(container, ko["settings.devices.pairDevice"]);
    expect(offer(container)?.textContent).toContain(ko["settings.devices.lanOfferTitle"]);
    expect(offer(container)?.textContent).toContain(ko["settings.devices.lanOfferAction"]);
  });
});

describe("pairing never rides a temporary opening or an unanswered state (review r1)", () => {
  it("asks before pairing while only an Add a machine lease keeps Pen listening, even before the identity is known", async () => {
    const { fake, client, container } = await mount(null, (f) => {
      f.servePhones({ relay: false });
      f.serveLanConnections({ setting: false });
    });
    await client.lanLease("add-machine-dialog", false);
    await settle();
    await click(container, "Pair a device");
    expect(offer(container), "a lease ends within 10 minutes and the phone would lose this machine").not.toBeNull();
    expect(fake.phoneInviteCalls).toBe(0);
  });

  it("asks while the setting is still undecided (an existing node migrating)", async () => {
    const { fake, container } = await mount(noAccount, (f) => {
      f.servePhones({ relay: false });
      f.serveLanConnections({});
    });
    await click(container, "Pair a device");
    expect(offer(container)).not.toBeNull();
    expect(fake.phoneInviteCalls).toBe(0);
  });

  it("makes no invite when the person cancels while Pen is still opening its listener", async () => {
    const { fake, container } = await mount(noAccount, (f) => {
      f.servePhones({ relay: false });
      f.serveLanConnections({ setting: false, holdListener: true });
    });
    await click(container, "Pair a device");
    await click(container, TURN_ON);
    expect(qr(container), "no QR before Pen listens").toBeNull();
    expect(fake.phoneInviteCalls).toBe(0);
    const cancel = offer(container)?.querySelector<HTMLButtonElement>("[data-phone-lan-offer-cancel]");
    act(() => cancel!.click());
    await settle();
    act(() => fake.openLanListener());
    await settle();
    expect(fake.phoneInviteCalls, "a cancelled offer never makes an invite").toBe(0);
    expect(qr(container)).toBeNull();
  });

  it("makes the invite only once Pen reports its listener address", async () => {
    const { fake, container } = await mount(noAccount, (f) => {
      f.servePhones({ relay: false });
      f.serveLanConnections({ setting: false, holdListener: true });
    });
    await click(container, "Pair a device");
    await click(container, TURN_ON);
    expect(fake.phoneInviteCalls).toBe(0);
    act(() => fake.openLanListener());
    await settle();
    expect(fake.phoneInviteCalls).toBe(1);
    expect(qr(container)).not.toBeNull();
  });
});
describe("pairing waits for this connection's status and runs one at a time (review r2)", () => {
  it("after a reconnect, waits for the host's status before pairing, and asks while only a lease keeps Pen listening", async () => {
    const { fake, client, container } = await mount(noAccount, (f) => {
      f.servePhones({ relay: false });
      f.serveLanConnections({ setting: false });
    });
    await client.lanLease("add-machine-dialog", false);
    await settle();
    fake.holdHostStatus();
    act(() => fake.drop());
    await settle();
    act(() => fake.reconnect());
    await settle();
    const pairButton = container.querySelector<HTMLButtonElement>("[data-devices-pair]");
    expect(pairButton, "the phone list keeps its capacity across the reconnect").not.toBeNull();
    act(() => pairButton!.click());
    await settle();
    expect(fake.phoneInviteCalls, "no invite while the switch's state is unknown").toBe(0);
    act(() => fake.releaseHostStatus());
    await settle();
    expect(offer(container)).not.toBeNull();
    expect(fake.phoneInviteCalls).toBe(0);
  });

  it("keeps Pair a device disabled while turning connections on and waiting for Pen", async () => {
    const { fake, container } = await mount(noAccount, (f) => {
      f.servePhones({ relay: false });
      f.serveLanConnections({ setting: false, holdListener: true });
    });
    await click(container, "Pair a device");
    await click(container, TURN_ON);
    expect(container.querySelector<HTMLButtonElement>("[data-devices-pair]")?.disabled).toBe(true);
    act(() => fake.openLanListener());
    await settle();
    expect(fake.phoneInviteCalls).toBe(1);
    expect(container.querySelector<HTMLButtonElement>("[data-devices-pair]")?.disabled).toBe(false);
  });
});
describe("leaving the page ends a pairing in progress (review r3 P2)", () => {
  it("makes no invite when the status arrives after the page is gone", async () => {
    const { fake, container, unmount } = await mount({ ...noAccount, account: "account" }, (f) => {
      f.servePhones();
      f.serveLanConnections({ setting: true });
    });
    fake.holdHostStatus();
    act(() => fake.drop());
    await settle();
    act(() => fake.reconnect());
    await settle();
    act(() => container.querySelector<HTMLButtonElement>("[data-devices-pair]")!.click());
    await settle();
    unmount();
    act(() => fake.releaseHostStatus());
    await settle();
    expect(fake.phoneInviteCalls, "nothing would show its QR").toBe(0);
  });
});
