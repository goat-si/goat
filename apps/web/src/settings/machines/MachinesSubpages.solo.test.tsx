// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { FleetMachine, FleetSnapshot } from "@goat2/contracts-rs";
import { setWebLocaleForTest } from "../../i18n/index.ts";
import { FleetTopologySummaryCard, MachinesHomeSubpage } from "./MachinesSubpages.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

function makeMachine(nodeId: string, name: string): FleetMachine {
  return {
    status: {
      machine: { nodeId, name },
      state: "online",
      version: "0.2.0",
    },
    sample: null,
  };
}

const roots: Array<{ unmount: () => void; container: HTMLElement }> = [];

function mount(element: React.ReactElement) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => {
    root.render(element);
  });
  roots.push({ unmount: () => act(() => root.unmount()), container });
  return container;
}

beforeEach(() => {
  setWebLocaleForTest("en");
});

afterEach(() => {
  while (roots.length > 0) {
    const item = roots.pop()!;
    item.unmount();
    item.container.remove();
  }
});

describe("MachinesSubpages solo-machine Home display", () => {
  it("shows honest solo-machine Home summary and subpage without fabricating quorum when control plane is disabled", () => {
    const soloSnapshot: FleetSnapshot = {
      machines: [makeMachine("local-0", "Studio Box")],
    };
    const onOpenSubpage = vi.fn();
    const card = mount(
      createElement(FleetTopologySummaryCard, { snapshot: soloSnapshot, live: true, onOpenSubpage }),
    );
    const homeRow = card.querySelector<HTMLButtonElement>('[data-machines-summary-row="home"]');
    expect(homeRow?.textContent).toContain("Home · Studio Box");
    expect(homeRow?.textContent).not.toContain("Not reported by host");

    const subpage = mount(
      createElement(MachinesHomeSubpage, { snapshot: soloSnapshot, live: true, onBack: vi.fn() }),
    );
    expect(subpage.querySelector("[data-home-single-device]")).not.toBeNull();
    expect(subpage.querySelector("[data-home-not-reported]")).toBeNull();
    expect(subpage.querySelector("[data-home-voter-controls]")).toBeNull();
    expect(subpage.textContent).toContain("Studio Box");
    expect(subpage.textContent).not.toContain("healthy");
  });

  it("keeps Not reported by host when a multi-machine fleet omits Home metadata", () => {
    const fleetSnapshot: FleetSnapshot = {
      machines: [makeMachine("local-0", "Studio Box"), makeMachine("remote-1", "Worker")],
    };
    const card = mount(
      createElement(FleetTopologySummaryCard, { snapshot: fleetSnapshot, live: true, onOpenSubpage: vi.fn() }),
    );
    expect(card.querySelector('[data-machines-summary-row="home"]')?.textContent).toContain(
      "Home · Not reported by host",
    );
  });
});
