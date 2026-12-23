// @vitest-environment jsdom
// Pair a device (#5622, #5642): the pairing panel offers the QR's link as a copy action without ever showing it, and a
// QR whose invite the host ended (goat2 connect invite replaced it, it was cancelled elsewhere, the connection dropped)
// leaves the screen instead of counting down for a code no phone can use. FakeHost serves the phones scene behind a
// real HostClient.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { MachineIdentity } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import ko from "../i18n/translations/ko.ts";
import { DevicesSection } from "./DevicesSection.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = "2026-12-05T10:00:00.000Z";
const machine: MachineIdentity = { ownerName: "Jun Kim", machineName: "home-mac", account: "anonymous", tailscale: "running", machines: 2, needsConfirmation: false };

let cleanup: (() => void) | null = null;
const clipboardBefore = Object.getOwnPropertyDescriptor(navigator, "clipboard");

afterEach(() => {
  cleanup?.();
  cleanup = null;
  setWebLocaleForTest(null);
  vi.useRealTimers();
  if (clipboardBefore) Object.defineProperty(navigator, "clipboard", clipboardBefore);
  else delete (navigator as { clipboard?: unknown }).clipboard;
  document.body.innerHTML = "";
});

function useClipboard(writeText: ((text: string) => Promise<void>) | null) {
  Object.defineProperty(navigator, "clipboard", { configurable: true, value: writeText ? { writeText } : undefined });
}

async function settle() {
  for (let i = 0; i < 8; i += 1) {
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0)); // discipline-allow: test-fixed-sleep 0 ms macrotask turn so FakeHost's frames reach React under act(), no fake child
    });
  }
}

async function mount() {
  const fake = new FakeHost(demoWorld(), { now: () => NOW });
  fake.servePhones();
  fake.serveMachineIdentity(machine);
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
  return { fake, client, container };
}

async function click(container: HTMLElement, label: string) {
  const found = [...container.querySelectorAll("button")].find((b) => b.textContent?.trim() === label);
  if (!found) throw new Error("no button \"" + label + "\" in: " + container.textContent);
  act(() => found.click());
  await settle();
}

const panel = (container: HTMLElement) => container.querySelector<HTMLElement>("[data-phone-invite]");

describe("copyable pairing link (#5622)", () => {
  it("copies exactly the QR's link, never shows it, and goes away with the QR", async () => {
    const writeText = vi.fn(async (_text: string) => {});
    useClipboard(writeText);
    const { container } = await mount();
    await click(container, "Pair a device");
    expect(panel(container)).not.toBeNull();
    await click(container, "Copy pairing link");
    expect(writeText).toHaveBeenCalledTimes(1);
    expect(writeText).toHaveBeenCalledWith("goat-pair-demo");
    expect(container.textContent).not.toContain("goat-pair-demo");
    expect(panel(container)?.querySelector("[role=status]")?.textContent).toBe("Link copied. Open it on your phone before the code expires.");
    await click(container, "Cancel");
    expect(panel(container)).toBeNull();
    expect([...container.querySelectorAll("button")].some((b) => b.textContent?.trim() === "Copy pairing link")).toBe(false);
  });

  it("says so when the clipboard cannot take it, in the person's language", async () => {
    setWebLocaleForTest("ko");
    useClipboard(null);
    const { container } = await mount();
    await click(container, ko["settings.devices.pairDevice"]);
    await click(container, ko["settings.devices.copyLink"]);
    expect(panel(container)?.querySelector("[role=status]")?.textContent).toBe(ko["settings.devices.copyLinkFailed"]);
  });
});

describe("a QR whose invite ended leaves the screen (#5642)", () => {
  it("drops the QR the CLI replaced and says a newer code replaced it", async () => {
    const { fake, container } = await mount();
    await click(container, "Pair a device");
    expect(panel(container)).not.toBeNull();
    act(() => fake.replacePhoneInviteElsewhere());
    await settle();
    expect(panel(container)).toBeNull();
    expect(container.textContent).toContain("A newer pairing code replaced this one. Choose Pair a device to show a new code.");
    await click(container, "Pair a device");
    expect(panel(container), "a new QR shows").not.toBeNull();
    expect(container.textContent).not.toContain("A newer pairing code replaced this one.");
  });

  it("drops a QR made before the connection dropped", async () => {
    const { fake, container } = await mount();
    await click(container, "Pair a device");
    expect(panel(container)).not.toBeNull();
    act(() => fake.drop());
    await settle();
    act(() => fake.reconnect());
    await settle();
    expect(panel(container)).toBeNull();
    expect(container.textContent).toContain("The connection to GOAT dropped, so this pairing code may no longer work.");
  });

  it("drops a QR whose create answer came back after a reconnect", async () => {
    const { fake, client, container } = await mount();
    const command = client.command.bind(client);
    let answer!: () => void;
    const held = new Promise<void>((resolve) => (answer = resolve));
    // the host makes the invite while connected; its answer reaches the page only after a drop and a reconnect
    vi.spyOn(client, "command").mockImplementation((async (frame: Parameters<typeof command>[0]) => {
      const result = await command(frame);
      if (frame.type === "create_phone_invite") await held;
      return result;
    }) as typeof client.command);
    await click(container, "Pair a device");
    act(() => fake.drop());
    await settle();
    act(() => fake.reconnect());
    await settle();
    act(() => answer());
    await settle();
    expect(panel(container)).toBeNull();
    expect(container.textContent).toContain("The connection to GOAT dropped, so this pairing code may no longer work.");
  });
});

const EXPIRED = "This pairing code expired.";
const AGAIN = "Generate new code";
const notice = (container: HTMLElement) => container.querySelector<HTMLElement>("[data-phone-invite-notice]");
const again = (container: HTMLElement) => container.querySelector<HTMLButtonElement>("[data-phone-invite-again]");
const sentTypes = (fake: FakeHost) => fake.received.map((frame) => frame.type).filter((type) => type === "create_phone_invite");

/** The page's clock only: the fake host's frames keep their real macrotask turns. */
function holdPageClock() {
  vi.useFakeTimers({ toFake: ["Date", "setInterval", "clearInterval"] });
}

async function passTenMinutes() {
  act(() => {
    vi.advanceTimersByTime(601_000);
  });
  await settle();
}

/** The host says the invite on screen expired, as goat2-host does when its own clock ends it. */
async function hostExpires(fake: FakeHost) {
  const inviteId = fake["phoneInvite"]?.inviteId;
  if (inviteId === undefined) throw new Error("no live invite");
  act(() => fake["endPhoneInvite"](inviteId, "expired"));
  await settle();
  return inviteId;
}

describe("an expired QR says so and offers a new code", () => {
  it("when this page's countdown ends first, and the host's own expiry after it changes nothing", async () => {
    holdPageClock();
    const { fake, container } = await mount();
    await click(container, "Pair a device");
    expect(panel(container)).not.toBeNull();
    await passTenMinutes();
    expect(panel(container)).toBeNull();
    expect(notice(container)?.getAttribute("data-phone-invite-notice")).toBe("expired");
    expect(notice(container)?.querySelector("[role=status]")?.textContent).toBe(EXPIRED);
    expect(again(container)?.textContent).toBe(AGAIN);
    await hostExpires(fake);
    expect(notice(container)?.querySelector("[role=status]")?.textContent).toBe(EXPIRED);
    expect(again(container)?.disabled).toBe(false);
  });

  it("when the host's expiry comes first, and the button shows a new QR without losing keyboard focus", async () => {
    holdPageClock();
    const { fake, container } = await mount();
    await click(container, "Pair a device");
    await hostExpires(fake);
    expect(panel(container)).toBeNull();
    expect(notice(container)?.textContent).toContain(EXPIRED);
    await passTenMinutes();
    expect(notice(container)?.textContent, "the old countdown adds nothing").toContain(EXPIRED);
    again(container)!.focus();
    await click(container, AGAIN);
    expect(panel(container), "a new QR shows").not.toBeNull();
    expect(notice(container)).toBeNull();
    expect(sentTypes(fake)).toHaveLength(2);
    expect(document.activeElement).toBe(container.querySelector("[data-phones]"));
  });

  it("when the host's expiry arrives before the answer to the create", async () => {
    const { fake, client, container } = await mount();
    const command = client.command.bind(client);
    let answer!: () => void;
    const held = new Promise<void>((resolve) => (answer = resolve));
    vi.spyOn(client, "command").mockImplementation((async (frame: Parameters<typeof command>[0]) => {
      const result = await command(frame);
      if (frame.type === "create_phone_invite") await held;
      return result;
    }) as typeof client.command);
    await click(container, "Pair a device");
    await hostExpires(fake);
    expect(notice(container)).toBeNull();
    act(() => answer());
    await settle();
    expect(panel(container)).toBeNull();
    expect(notice(container)?.textContent).toContain(EXPIRED);
  });

  it("goes away when the person presses Pair a device instead", async () => {
    const { fake, container } = await mount();
    await click(container, "Pair a device");
    await hostExpires(fake);
    expect(notice(container)).not.toBeNull();
    await click(container, "Pair a device");
    expect(notice(container)).toBeNull();
    expect(panel(container)).not.toBeNull();
  });

  it("goes away when the last place is taken, since no new code can be made", async () => {
    const { fake, container } = await mount();
    await click(container, "Pair a device");
    await hostExpires(fake);
    expect(notice(container)).not.toBeNull();
    act(() => {
      for (let i = fake["phoneList"].length; i < 8; i += 1) {
        fake["phoneList"].push({ id: "phone-" + i, name: "Phone " + i, platform: "ios", pairedAt: NOW, connected: false });
      }
      fake["emitPhones"]();
    });
    await settle();
    expect(container.textContent).toContain("8 of 8");
    expect(notice(container)).toBeNull();
    expect(container.querySelector<HTMLButtonElement>("[data-devices-pair]")?.disabled).toBe(true);
  });

  it("goes away when a phone that scanned in the last second is waiting after all", async () => {
    holdPageClock();
    const { fake, container } = await mount();
    await click(container, "Pair a device");
    await passTenMinutes();
    expect(notice(container)?.textContent).toContain(EXPIRED);
    act(() => fake.scanPhoneInvite("Jun's iPhone", "iOS", "482913"));
    await settle();
    expect(container.textContent).toContain("Jun's iPhone wants to connect");
    expect(notice(container)).toBeNull();
    await click(container, "Decline");
    expect(notice(container), "it does not come back").toBeNull();
  });

  it("keeps its button off while another pairing is starting", async () => {
    const { fake, client, container } = await mount();
    await click(container, "Pair a device");
    const command = client.command.bind(client);
    let answer!: () => void;
    const held = new Promise<void>((resolve) => (answer = resolve));
    vi.spyOn(client, "command").mockImplementation((async (frame: Parameters<typeof command>[0]) => {
      if (frame.type === "create_phone_invite") await held;
      return command(frame);
    }) as typeof client.command);
    // Pair a device again with a QR still showing; that QR expires while the new one is on its way.
    await click(container, "Pair a device");
    await hostExpires(fake);
    expect(again(container)?.disabled).toBe(true);
    act(() => answer());
    await settle();
    expect(panel(container)).not.toBeNull();
    expect(notice(container)).toBeNull();
  });

  it("follows the person's language, also when it changes while the line shows", async () => {
    const { fake, container } = await mount();
    await click(container, "Pair a device");
    await hostExpires(fake);
    act(() => setWebLocaleForTest("ko"));
    await settle();
    expect(notice(container)?.querySelector("[role=status]")?.textContent).toBe(ko["settings.devices.inviteExpired"]);
    expect(again(container)?.textContent).toBe(ko["settings.devices.inviteGenerateNew"]);
  });

  // A guard for the other reasons: their sentence already names the Pair a device button.
  it("offers its button for an expired code only", async () => {
    const { fake, container } = await mount();
    await click(container, "Pair a device");
    act(() => fake.replacePhoneInviteElsewhere());
    await settle();
    expect(notice(container)?.getAttribute("data-phone-invite-notice")).toBe("replaced");
    expect(again(container)).toBeNull();
  });
});
