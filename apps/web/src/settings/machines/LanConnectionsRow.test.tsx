// @vitest-environment jsdom
// Settings › Machines › "Connections on this network" (docs/design/pen-lan-off.md, owner decision 2026-12-07): the switch
// follows the person's setting and saves it, says why it is on when this machine has no relay and others reach it
// directly, says when an Add a machine dialog holds it open, is fixed off on Windows, and is absent on a host without it
// (and with it the whole "On this machine" section, which has no other switch).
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

const NOW = "2026-12-07T10:00:00.000Z";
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

const toggle = (container: HTMLElement) => container.querySelector<HTMLButtonElement>('[data-machine-control="lan-connections"]');
const notes = (container: HTMLElement) => container.querySelector("[data-lan-connections-notes]")?.textContent ?? "";

describe("Connections on this network", () => {
  it("is absent on a host that does not report it", async () => {
    const { container } = await mount(new FakeHost(demoWorld(), { now: () => NOW }));
    expect(toggle(container)).toBeNull();
    expect(container.querySelector("section")).toBeNull();
  });

  it("follows the setting, saves a change and says why it is on without a relay", async () => {
    const fake = new FakeHost(demoWorld(), { now: () => NOW });
    fake.serveLanConnections({ relayless: true });
    const { container, client } = await mount(fake);
    await act(async () => {
      await client.updateSettings({ lanConnections: true });
    });
    await settle();
    expect(toggle(container)?.getAttribute("aria-checked")).toBe("true");
    expect(notes(container)).toContain("has no relay");
    act(() => toggle(container)?.click());
    await settle();
    expect(toggle(container)?.getAttribute("aria-checked")).toBe("false");
    expect(notes(container)).not.toContain("has no relay");
  });

  it("says when an Add a machine dialog holds it open", async () => {
    const fake = new FakeHost(demoWorld(), { now: () => NOW });
    fake.serveLanConnections();
    const { container, client } = await mount(fake);
    await act(async () => {
      await client.updateSettings({ lanConnections: false });
      await client.lanLease("dialog-1", false);
    });
    await settle();
    expect(toggle(container)?.getAttribute("aria-checked")).toBe("false");
    expect(notes(container)).toContain("while Add a machine is open");
    await act(async () => {
      await client.lanLease("dialog-1", true);
    });
    await settle();
    expect(notes(container)).toBe("");
  });

  it("is off and cannot turn on on Windows", async () => {
    const fake = new FakeHost(demoWorld(), { now: () => NOW });
    fake.serveLanConnections({ relayOnly: true });
    const { container, client } = await mount(fake);
    expect(toggle(container)?.getAttribute("aria-checked")).toBe("false");
    expect(toggle(container)?.disabled).toBe(true);
    expect(notes(container)).toContain("Windows uses your relay only");
    const answer = await client.lanLease("dialog-1", false);
    expect(answer.ok).toBe(false);
  });
});

