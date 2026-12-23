// @vitest-environment jsdom
// Settings › Machines › Details: the copy buttons say when the clipboard refused or is missing.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { FleetMachine } from "@goat2/contracts-rs";
import { MachineDetailsDisclosure } from "./MachineControls.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const machine = (nodeId: string): FleetMachine => ({
  status: { machine: { nodeId, name: nodeId }, state: "online", version: "2.1.0" },
  sample: null,
});

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
  Reflect.deleteProperty(navigator, "clipboard");
});

function setClipboard(value: unknown) {
  Object.defineProperty(navigator, "clipboard", { configurable: true, value });
}

function mount() {
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  const show = (nodeId: string) => act(() => root.render(<MachineDetailsDisclosure machine={machine(nodeId)} current />));
  show("node-a");
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
  };
  act(() => container.querySelector<HTMLButtonElement>("[data-machine-details] button")?.click());
  const copy = async (field: string) => {
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-machine-copy="' + field + '"]')?.click();
    });
  };
  const alerts = () => [...container.querySelectorAll('[role="alert"]')].map((el) => el.getAttribute("data-machine-copy-failed"));
  return { container, show, copy, alerts };
}

describe("MachineDetailsDisclosure copy", () => {
  it("shows an alert at the field when the clipboard refuses, and clears it on the next copy", async () => {
    const writeText = vi.fn().mockRejectedValueOnce(new Error("denied")).mockResolvedValue(undefined);
    setClipboard({ writeText });
    const view = mount();
    await view.copy("mcpUrl");
    expect(view.alerts()).toEqual(["mcpUrl"]);
    expect(view.container.querySelector('[role="alert"]')?.textContent).toBe("Could not copy. Select the text and copy it yourself.");
    await view.copy("nodeId");
    expect(view.alerts()).toEqual([]);
    expect(view.container.querySelector('[data-machine-copy="nodeId"]')?.textContent).toBe("Copied");
  });

  it("shows the alert when the page has no Clipboard API, and only on the machine it happened on", async () => {
    setClipboard(undefined);
    const view = mount();
    await view.copy("nodeId");
    expect(view.alerts()).toEqual(["nodeId"]);
    view.show("node-b");
    expect(view.alerts()).toEqual([]);
  });

  it("ignores an older copy that fails after a newer one worked", async () => {
    let refuse: (reason: Error) => void = () => {};
    const writeText = vi
      .fn()
      .mockImplementationOnce(() => new Promise((_resolve, reject) => { refuse = reject; }))
      .mockResolvedValue(undefined);
    setClipboard({ writeText });
    const view = mount();
    await view.copy("nodeId");
    await view.copy("nodeId");
    await act(async () => refuse(new Error("late")));
    expect(view.alerts()).toEqual([]);
    expect(view.container.querySelector('[data-machine-copy="nodeId"]')?.textContent).toBe("Copied");
  });
});
