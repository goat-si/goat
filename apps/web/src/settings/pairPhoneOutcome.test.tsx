// @vitest-environment jsdom
// How a pairing ended, under the Devices list: the note names the outcome of a pairing this view showed (here declined),
// and an ending this view never showed stays quiet (a second view mounted afterwards). The host is FakeHost behind a
// real HostClient.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import type { MachineIdentity } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { DevicesSection } from "./DevicesSection.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = "2026-12-08T10:00:00.000Z";
const DECLINED = "Declined. The phone was not paired.";
const signedIn: MachineIdentity = { ownerName: "Jun Kim", machineName: "home-mac", account: "account", tailscale: "running", machines: 1, needsConfirmation: false };

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  document.body.innerHTML = "";
});

async function settle() {
  for (let i = 0; i < 10; i += 1) {
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0)); // discipline-allow: test-fixed-sleep zero-delay yield so the fake host's queued frames reach React, no fake child
    });
  }
}

async function mountView(client: HostClient) {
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
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  await settle();
  return container;
}

async function click(container: HTMLElement, label: string) {
  const found = [...container.querySelectorAll("button")].find((b) => b.textContent?.trim() === label);
  if (!found) throw new Error(`no button "${label}" in: ${container.textContent}`);
  act(() => found.click());
  await settle();
}

describe("the pairing outcome note", () => {
  it("names how a pairing this view showed ended, and stays quiet in a view that never showed it", async () => {
    const fake = new FakeHost(demoWorld(), { now: () => NOW });
    fake.serveMachineIdentity(signedIn);
    fake.servePhones();
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    cleanups.push(() => client.close());
    const first = await mountView(client);

    await click(first, "Pair a device");
    act(() => fake.scanPhoneInvite("Jun's iPhone", "iOS", "482913"));
    await settle();
    expect(first.textContent).toContain("wants to connect");
    expect(first.textContent).not.toContain(DECLINED);

    await click(first, "Decline");
    expect(first.textContent).toContain(DECLINED);

    // The same ending is the feed's last one when a second view opens; that view never showed the pairing.
    const second = await mountView(client);
    expect(second.textContent).not.toContain(DECLINED);
    expect(first.textContent).toContain(DECLINED);
  });
});
