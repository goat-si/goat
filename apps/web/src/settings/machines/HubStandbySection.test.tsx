// @vitest-environment jsdom
// Settings › Machines › Home › Standby backup: off by default and quiet, details only while on, the Home machine's own
// settings are changed, and the status never claims a copy the host did not confirm.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import type { FleetSnapshot } from "@goat2/contracts-rs";
import { HostClient } from "../../host/client.ts";
import { demoWorld } from "../../host/demoWorld.ts";
import { FakeHost } from "../../host/fakeHost.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import { memoryStorage } from "../../host/outbox.ts";
import { HubStandbySection, standbyStatus } from "./HubStandbySection.tsx";
import { parseMachinesSubpage } from "./MachinesSubpages.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = "2026-12-22T10:00:00.000Z";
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

const fleet = (copies: string[]): FleetSnapshot => ({
  machines: [
    { status: { machine: { nodeId: "home", name: "Studio" }, state: "online" } },
    { status: { machine: { nodeId: "mini", name: "Mini" }, state: "online" } },
    { status: { machine: { nodeId: "book", name: "Book" }, state: "offline" } },
  ],
  controlPlane: {
    state: "healthy",
    homeNodeId: "home",
    voterNodeIds: ["home"],
    learnerNodeIds: ["book", "mini"],
    switchableNodeIds: ["mini"],
    standbyCopyNodeIds: copies,
  },
  home: { nodeId: "home", voterCount: 1, voterNodeIds: ["home"], healthy: true },
}) as unknown as FleetSnapshot;

async function mount(snapshot: FleetSnapshot) {
  const fake = new FakeHost(demoWorld(), { now: () => NOW });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  const draw = (next: FleetSnapshot) =>
    act(() =>
      root.render(
        <HostProvider value={{ client, now: () => new Date(NOW), desktop: true, build: null }}>
          <HubStandbySection snapshot={next} live />
        </HostProvider>,
      ),
    );
  draw(snapshot);
  cleanup = () => {
    act(() => root.unmount());
    client.close();
    container.remove();
  };
  await settle();
  return { container, fake, draw };
}

const query = <T extends HTMLElement>(container: HTMLElement, selector: string) => container.querySelector<T>(selector);

describe("Standby backup", () => {
  it("is off and shows only its switch until a person turns it on", async () => {
    const { container, fake, draw } = await mount(fleet([]));
    const toggle = query<HTMLButtonElement>(container, '[data-machine-control="hub-standby"]')!;
    expect(toggle.getAttribute("aria-checked")).toBe("false");
    expect(query(container, "[data-hub-standby-status]")).toBeNull();
    expect(query(container, "[data-hub-standby-mode]")).toBeNull();

    act(() => toggle.click());
    await settle();
    expect(fake.received).toContainEqual(expect.objectContaining({ type: "update_settings", hubStandbyReplication: true }));
    expect(query(container, "[data-hub-standby-status]")?.dataset.hubStandbyStatus).toBe("copying");
    expect(query(container, "[data-hub-standby-takeover]")).not.toBeNull();

    draw(fleet(["mini"]));
    expect(query(container, "[data-hub-standby-status]")?.textContent).toContain("Up to date on Mini.");
  });

  it("saves the chosen machines and never empties the list by unchecking the last one", async () => {
    const { container, fake } = await mount(fleet([]));
    act(() => query<HTMLButtonElement>(container, '[data-machine-control="hub-standby"]')!.click());
    await settle();
    const mode = query<HTMLSelectElement>(container, "[data-hub-standby-mode]")!;
    act(() => {
      mode.value = "choose";
      mode.dispatchEvent(new Event("change", { bubbles: true }));
    });
    const box = () => query<HTMLInputElement>(container, '[data-hub-standby-machine="book"] input')!;
    act(() => box().click());
    await settle();
    expect(fake.received).toContainEqual(expect.objectContaining({ type: "update_settings", hubStandbyMachines: ["book"] }));
    expect(box().checked).toBe(true);
    expect(box().disabled).toBe(true);
    expect(query(container, "[data-hub-standby-status]")?.dataset.hubStandbyStatus).toBe("chosen_offline");
  });

  it("reports only what the host confirmed", () => {
    const base = { live: true, chosen: [], online: ["mini"], copies: [] };
    expect(standbyStatus(base).kind).toBe("copying");
    expect(standbyStatus({ ...base, copies: ["mini"] })).toEqual({ kind: "ready", nodeIds: ["mini"] });
    expect(standbyStatus({ ...base, online: [] }).kind).toBe("no_machine");
    expect(standbyStatus({ ...base, chosen: ["book"] }).kind).toBe("chosen_offline");
    expect(standbyStatus({ ...base, live: false, copies: ["mini"] }).kind).toBe("reconnecting");
  });

  it("opens the Home page from its search link", () => {
    expect(parseMachinesSubpage(null, "#machines-standby")).toBe("home");
  });
});
