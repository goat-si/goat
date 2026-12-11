// @vitest-environment jsdom
// Part 10 done condition 2 (PRD part10 index.md): a person adds a second Mac without a GOAT account. Machines then reach
// each other across networks over Tailscale, so Add a machine says so while Tailscale is off on this Mac (as an option:
// the same network still connects) and stops saying it once Tailscale is on; the Mac that joins shows up in the fleet. The host is
// the FakeHost scene (identity_read with its Tailscale state, ssh_hosts_list / ssh_connect, the fleet feed) behind a real
// HostClient. GOAT 1 shows no such line in its UI; its CLI says "Could not talk to Tailscale. Is tailscaled running?"
// (apps/server/src/cli/pair.ts:110 @ 916b5ccc1b2).
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, beforeAll } from "vitest";
import type { MachineIdentity } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { loadWebLocale, setWebLocaleForTest, useWebT } from "../i18n/index.ts";
import ko from "../i18n/translations/ko.ts";
import { useAddMachine, prefetchAddMachineDialog } from "./useAddMachine.tsx";
import { useFleetFeed } from "./useFleetFeed.ts";
// The surface is a deferred chunk (Perf-R6): load it once so the test renders it synchronously.
beforeAll(() => prefetchAddMachineDialog(), 30_000);

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = "2026-12-05T10:00:00.000Z";
const TAILSCALE_OFF = "Tailscale is off on this machine. Turn it on to connect machines over your tailnet.";
const homeMac: MachineIdentity = {
  ownerName: "Jun Kim",
  machineName: "home-mac",
  account: "anonymous",
  tailscale: "stopped",
  machines: 1,
  needsConfirmation: false,
};

let cleanup: (() => void) | null = null;

afterEach(() => {
  cleanup?.();
  cleanup = null;
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
});

/** The Fleet header as a person uses it: the machines the fleet feed lists and the Add a machine button. */
function FleetHeader() {
  const webT = useWebT();
  const add = useAddMachine();
  const feed = useFleetFeed();
  return (
    <div>
      <ul data-fleet-machines="">
        {(feed.snapshot?.machines ?? []).map((m) => (
          <li key={m.status.machine.nodeId}>{m.status.machine.name}</li>
        ))}
      </ul>
      {add.available ? <button type="button" onClick={add.open}>{webT("fleet.add.open")}</button> : null}
      {add.dialog}
    </div>
  );
}

async function settle() {
  for (let i = 0; i < 8; i += 1) {
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
  }
}

async function mount(identity: MachineIdentity) {
  const fake = new FakeHost(demoWorld(), { now: () => NOW });
  fake.serveMachineIdentity(identity);
  fake.serveSshConnect([{ target: "office-mac", source: "ssh_config" }], { "office-mac": { nodeId: "office-mac-node", name: "office-mac" } });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  act(() => {
    root.render(
      <HostProvider value={{ client, now: () => new Date(NOW), desktop: true, build: null }}>
        <FleetHeader />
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

function button(container: HTMLElement, label: string): HTMLButtonElement {
  const found = [...container.querySelectorAll("button")].find((b) => b.textContent?.trim() === label);
  if (!found) throw new Error(`no button "${label}" in: ${container.textContent}`);
  return found;
}

async function click(container: HTMLElement, label: string) {
  act(() => button(container, label).click());
  await settle();
}

function machines(container: HTMLElement): string[] {
  return [...container.querySelectorAll("[data-fleet-machines] li")].map((li) => li.textContent ?? "");
}

function dialog(container: HTMLElement): HTMLElement | null {
  return container.querySelector<HTMLElement>('[role="dialog"]');
}

function typeHost(container: HTMLElement, value: string) {
  const input = container.querySelector<HTMLInputElement>('input[name="ssh-host"]');
  if (!input) throw new Error("no host field");
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  act(() => {
    setter?.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

describe("adding a second Mac without an account", () => {
  it("says to turn on Tailscale while it is off, drops the line once it is on, and the Mac joins the fleet", async () => {
    const { fake, container } = await mount(homeMac);
    expect(machines(container)).toEqual(["This device"]);

    await click(container, "Add a machine");
    expect(dialog(container)?.textContent).toContain("Add a machine");
    const note = dialog(container)?.querySelector('[role="note"]');
    expect(note?.textContent).toBe(TAILSCALE_OFF);

    await click(container, "Cancel");
    expect(dialog(container)).toBeNull();

    // The person turns Tailscale on and opens the dialog again: the host is asked again and the line is gone.
    fake.setTailscale("running");
    await click(container, "Add a machine");
    expect(dialog(container)?.textContent).toContain("Connect another machine over SSH.");
    expect(dialog(container)?.textContent).not.toContain(TAILSCALE_OFF);
    expect(dialog(container)?.querySelector('[role="note"]')).toBeNull();

    typeHost(container, "office-mac");
    await click(container, "Connect");
    expect(dialog(container)?.textContent).toContain("Trust this SSH host?");
    await click(container, "Approve");
    expect(dialog(container)?.textContent).toContain("office-mac joined your fleet.");
    await click(container, "Done");
    expect(machines(container)).toEqual(["This device", "office-mac"]);
  });

  it("says to install Tailscale when it is missing, in the person's language", async () => {
    await loadWebLocale("ko");
    setWebLocaleForTest("ko");
    const { container } = await mount({ ...homeMac, tailscale: "missing" });
    await click(container, ko["fleet.add.open"]);
    const note = dialog(container)?.querySelector('[role="note"]');
    expect(note?.textContent).toBe(ko["fleet.add.tailscaleMissing"]);
  });

  it("says nothing about Tailscale once the machines have a GOAT account", async () => {
    const { container } = await mount({ ...homeMac, account: "account" });
    await click(container, "Add a machine");
    expect(dialog(container)?.textContent).toContain("Connect another machine over SSH.");
    expect(dialog(container)?.querySelector('[role="note"]')).toBeNull();
  });

  it("lists the computers Tailscale found and adds one with a click", async () => {
    const { fake, container } = await mount({ ...homeMac, tailscale: "running" });
    fake.serveTailnetPeers({ tailscale: "running", peers: [{ name: "office-mac", address: "100.64.0.20", goat: true, os: "macos" }] });
    fake.serveSshConnect([], { "100.64.0.20": { nodeId: "office-mac-node", name: "office-mac" } });
    await settle();
    await click(container, "Add a machine");
    const peer = dialog(container)?.querySelector<HTMLButtonElement>('[data-add-machine-tailnet-peer="100.64.0.20"]');
    expect(peer?.textContent).toContain("office-mac");
    act(() => peer?.click());
    await settle();
    expect(dialog(container)?.textContent).toContain("Trust this SSH host?");
    await click(container, "Approve");
    expect(dialog(container)?.textContent).toContain("office-mac joined your fleet.");
    await click(container, "Done");
    expect(machines(container)).toEqual(["This device", "office-mac"]);
  });
});
