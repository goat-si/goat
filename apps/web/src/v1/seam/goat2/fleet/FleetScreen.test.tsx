// @vitest-environment jsdom
import { act, useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { FleetSnapshot, HostSample } from "@goat2/contracts-rs";
import { ProviderDriverKind } from "@goat/contracts";
import { setWebLocaleForTest } from "../../../../i18n/index.ts";
import { ProvidersProvider } from "../../../../providers/context.tsx";
import type { HostProviderPort } from "../../../../providers/hostProviderPort.ts";
import type { ServerProviderEntry } from "../../../../providers/wire.ts";
import { providerClients } from "../../../components/settings/providerDriverMeta";
import { V1I18n } from "../i18n.tsx";
import { FleetScreen, FleetSidebar } from "./FleetScreen.tsx";
import { installGraphJsdomShims, keyDownEvent } from "./fleetTestShims.ts";

const since = "2026-11-29T00:00:00.000Z";
const sample: HostSample = {
  cpuPercent: 18,
  memoryUsedBytes: 8,
  memoryTotalBytes: 16,
  loadPerCore: 0.3,
  disk: { level: "ok", since, availableBytes: 50, totalBytes: 100 },
  maxThreads: null,
  heavySlots: 0,
  pressure: { level: "ok", since, reasons: [], loadPerCore: 0.3, eventLoopDelayMs: null },
  admission: { running: 2, waiting: 0, waitingThreadIds: [], maxRuns: null },
};

const snapshot: FleetSnapshot = {
  machines: [
    {
      status: { machine: { nodeId: "dev-1", name: "Mac Studio" }, state: "online", version: "1" },
      sample,
    },
  ],
};

const multiMachineSnapshot: FleetSnapshot = {
  machines: [
    {
      status: { machine: { nodeId: "dev-1", name: "Mac Studio" }, state: "online", version: "1" },
      sample,
    },
    {
      status: { machine: { nodeId: "dev-2", name: "Build Mini" }, state: "online", version: "1" },
      sample,
    },
  ],
};

function makeDenseSnapshot(count: number): FleetSnapshot {
  return {
    machines: Array.from({ length: count }, (_, index) => ({
      status: {
        machine: { nodeId: `node-${index + 1}`, name: `Worker ${String(index + 1).padStart(2, "0")}` },
        state: "online" as const,
        version: "1",
      },
      sample,
    })),
  };
}

let cleanupShims: (() => void) | null = null;

const activeUnmounts: Array<() => void> = [];

afterEach(() => {
  while (activeUnmounts.length > 0) {
    const unmount = activeUnmounts.pop();
    unmount?.();
  }
  cleanupShims?.();
  cleanupShims = null;
  setWebLocaleForTest(null);
  document.querySelectorAll("body > [data-v1-portal]").forEach((el) => el.remove());
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

describe("FleetSidebar stub cleanup", () => {
  it("omits Cloud machines coming-soon stub and renders settings icon on Machine settings button", () => {
    Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    const onOpenSettings = vi.fn();
    const onSelectMachine = vi.fn();

    act(() => {
      root.render(
        <FleetSidebar
          snapshot={snapshot}
          live={true}
          selectedMachineId={null}
          onSelectMachine={onSelectMachine}
          onOpenSettings={onOpenSettings}
        />,
      );
    });

    expect(container.textContent).not.toContain("Cloud machines");
    expect(container.textContent).not.toContain("coming soon");
    expect(container.textContent).toContain("This machine");
    expect(container.textContent).not.toContain("This Mac");

    const buttons = [...container.querySelectorAll("button")];
    const settingsButton = buttons.find((button) => button.textContent?.includes("Machine settings"));
    expect(settingsButton).toBeDefined();

    const settingsSvg = settingsButton?.querySelector("svg");
    expect(settingsSvg).not.toBeNull();
    expect(settingsSvg?.getAttribute("data-icon")).toBe("settings");
    expect(settingsSvg?.innerHTML).not.toContain("M12 5v14M5 12h14");

    act(() => {
      settingsButton?.click();
    });
    expect(onOpenSettings).toHaveBeenCalledTimes(1);

    act(() => {
      root.unmount();
    });
    container.remove();
  });
});

describe("Fleet graph fullscreen", () => {
  function mountFleetScreen(options: {
    readonly data?: FleetSnapshot;
    readonly onSelectMachine?: (id: string | null) => void;
    readonly onOpenSettings?: (id: string) => void;
    readonly onNewThread?: (id: string) => void;
  } = {}) {
    Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
    const shims = installGraphJsdomShims();
    cleanupShims = shims.restore;
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    const onSelectMachine = options.onSelectMachine ?? vi.fn();
    const onOpenSettings = options.onOpenSettings ?? vi.fn();

    function Harness() {
      const [selected, setSelected] = useState<string | null>(null);
      return (
        <V1I18n>
          <FleetScreen
            snapshot={options.data ?? multiMachineSnapshot}
            unavailable={null}
            live={true}
            tab="table"
            onTab={vi.fn()}
            selectedMachineId={selected}
            onSelectMachine={(id) => {
              setSelected(id);
              onSelectMachine(id);
            }}
            onOpenSettings={onOpenSettings}
            onNewThread={options.onNewThread}
          />
        </V1I18n>
      );
    }

    act(() => {
      root.render(<Harness />);
    });
    act(() => {
      shims.flushResize();
    });

    let unmounted = false;
    const unmount = () => {
      if (unmounted) return;
      unmounted = true;
      act(() => {
        root.unmount();
      });
      container.remove();
    };
    activeUnmounts.push(unmount);

    return {
      container,
      flushResize: () => {
        act(() => {
          shims.flushResize();
        });
      },
      onSelectMachine,
      onOpenSettings,
      unmount,
    };
  }

  it("expands into a modal fullscreen dialog and exits via close button while restoring focus", () => {
    const { container, flushResize, unmount } = mountFleetScreen();
    const expandButton = container.querySelector<HTMLButtonElement>('button[aria-label="Expand fleet graph"]');
    expect(expandButton).not.toBeNull();
    expect(expandButton?.getAttribute("aria-expanded")).toBe("false");
    expect(document.querySelector('[data-fleet-graph-fullscreen="true"]')).toBeNull();

    act(() => {
      expandButton?.click();
    });
    flushResize();

    const dialog = document.querySelector<HTMLElement>('[data-fleet-graph-fullscreen="true"]');
    expect(dialog).not.toBeNull();
    expect(dialog?.getAttribute("role")).toBe("dialog");
    expect(dialog?.getAttribute("aria-modal")).toBe("true");
    expect(expandButton?.getAttribute("aria-expanded")).toBe("true");
    expect(document.activeElement).toBe(dialog);

    // Legend and machine count summary stay visible in fullscreen.
    expect(dialog?.textContent).toContain("2 machines");
    expect(dialog?.textContent).toContain("Running");
    expect(dialog?.textContent).toContain("Needs you");
    expect(dialog?.textContent).toContain("Reported");
    expect(dialog?.textContent).toContain("Connected");

    // Fullscreen SVG fills the 1440x820 viewport height instead of staying capped at 420px.
    const svg = dialog?.querySelector('[data-fleet-graph-fullscreen-canvas] svg[role="group"]');
    expect(svg?.getAttribute("viewBox")).toBe("0 0 1440 820");

    const exitButton = dialog?.querySelector<HTMLButtonElement>('button[aria-label="Exit fullscreen"]');
    expect(exitButton).not.toBeNull();

    act(() => {
      exitButton?.click();
    });

    expect(document.querySelector('[data-fleet-graph-fullscreen="true"]')).toBeNull();
    expect(document.activeElement).toBe(expandButton);
    unmount();
  });

  it("ignores Escape during IME composition and closes on regular Escape", () => {
    const { container, flushResize, unmount } = mountFleetScreen();
    const expandButton = container.querySelector<HTMLButtonElement>('button[aria-label="Expand fleet graph"]');

    act(() => {
      expandButton?.click();
    });
    flushResize();
    expect(document.querySelector('[data-fleet-graph-fullscreen="true"]')).not.toBeNull();

    act(() => {
      window.dispatchEvent(keyDownEvent("Escape", { isComposing: true, keyCode: 27 }));
    });
    expect(document.querySelector('[data-fleet-graph-fullscreen="true"]')).not.toBeNull();

    act(() => {
      window.dispatchEvent(keyDownEvent("Escape", { isComposing: false, keyCode: 229 }));
    });
    expect(document.querySelector('[data-fleet-graph-fullscreen="true"]')).not.toBeNull();

    act(() => {
      window.dispatchEvent(keyDownEvent("Escape", { isComposing: false, keyCode: 27 }));
    });
    expect(document.querySelector('[data-fleet-graph-fullscreen="true"]')).toBeNull();
    expect(document.activeElement).toBe(expandButton);
    unmount();
  });

  it("supports F shortcut outside inputs and ignores F inside editable elements or IME", () => {
    const { container, flushResize, unmount } = mountFleetScreen();
    const input = document.createElement("input");
    container.append(input);
    input.focus();

    act(() => {
      input.dispatchEvent(keyDownEvent("f"));
    });
    expect(document.querySelector('[data-fleet-graph-fullscreen="true"]')).toBeNull();

    input.blur();
    act(() => {
      window.dispatchEvent(keyDownEvent("f", { isComposing: true }));
    });
    expect(document.querySelector('[data-fleet-graph-fullscreen="true"]')).toBeNull();

    act(() => {
      window.dispatchEvent(keyDownEvent("f"));
    });
    flushResize();
    expect(document.querySelector('[data-fleet-graph-fullscreen="true"]')).not.toBeNull();

    act(() => {
      window.dispatchEvent(keyDownEvent("f"));
    });
    expect(document.querySelector('[data-fleet-graph-fullscreen="true"]')).toBeNull();
    unmount();
  });

  it("triggers machine selection cleanly inside fullscreen and opens settings from selected chip", () => {
    const onSelectMachine = vi.fn();
    const onOpenSettings = vi.fn();
    const { container, flushResize, unmount } = mountFleetScreen({ onSelectMachine, onOpenSettings });

    act(() => {
      container.querySelector<HTMLButtonElement>('button[aria-label="Expand fleet graph"]')?.click();
    });
    flushResize();

    const dialog = document.querySelector<HTMLElement>('[data-fleet-graph-fullscreen="true"]');
    expect(dialog).not.toBeNull();

    const machineNode = dialog?.querySelector<SVGGElement>('[role="button"][aria-label^="Build Mini"]');
    expect(machineNode).not.toBeNull();

    act(() => {
      machineNode?.dispatchEvent(
        new PointerEvent("pointerdown", { button: 0, clientX: 100, clientY: 100, bubbles: true }),
      );
      machineNode?.dispatchEvent(
        new PointerEvent("pointerup", { button: 0, clientX: 100, clientY: 100, bubbles: true }),
      );
    });

    expect(onSelectMachine).toHaveBeenCalledWith("dev-2");

    const chip = dialog?.querySelector<HTMLElement>("[data-fleet-graph-selected-chip]");
    expect(chip).not.toBeNull();
    expect(chip?.textContent).toContain("Build Mini");

    const settingsButton = [...(chip?.querySelectorAll("button") ?? [])].find((btn) =>
      btn.textContent?.includes("Settings"),
    );
    expect(settingsButton).toBeDefined();

    act(() => {
      settingsButton?.click();
    });

    expect(onOpenSettings).toHaveBeenCalledWith("dev-2");
    expect(document.querySelector('[data-fleet-graph-fullscreen="true"]')).toBeNull();
    unmount();
  });

  it("offers a new thread on the selected remote machine", () => {
    const onNewThread = vi.fn();
    const { container, flushResize } = mountFleetScreen({ onNewThread });
    act(() => container.querySelector<HTMLButtonElement>('button[aria-label="Expand fleet graph"]')?.click());
    flushResize();
    const dialog = document.querySelector<HTMLElement>('[data-fleet-graph-fullscreen="true"]');
    const node = dialog?.querySelector<SVGGElement>('[role="button"][aria-label^="Build Mini"]');
    act(() => {
      node?.dispatchEvent(new PointerEvent("pointerdown", { button: 0, clientX: 100, clientY: 100, bubbles: true }));
      node?.dispatchEvent(new PointerEvent("pointerup", { button: 0, clientX: 100, clientY: 100, bubbles: true }));
    });
    const button = [...(dialog?.querySelectorAll("button") ?? [])].find((item) => item.textContent?.includes("New thread in Build Mini"));
    expect(button).toBeDefined();
    act(() => button?.click());
    expect(onNewThread).toHaveBeenCalledWith("dev-2");
  });

  it("expands dense 20-machine fleet generously across the fullscreen viewport", () => {
    const { container, flushResize, unmount } = mountFleetScreen({ data: makeDenseSnapshot(20) });

    act(() => {
      container.querySelector<HTMLButtonElement>('button[aria-label="Expand fleet graph"]')?.click();
    });
    flushResize();

    const dialog = document.querySelector<HTMLElement>('[data-fleet-graph-fullscreen="true"]');
    expect(dialog?.textContent).toContain("20 machines");

    const svg = dialog?.querySelector('[data-fleet-graph-fullscreen-canvas] svg[role="group"]');
    const [, , widthStr, heightStr] = (svg?.getAttribute("viewBox") ?? "").split(" ");
    expect(Number(widthStr)).toBeGreaterThanOrEqual(1440);
    expect(Number(heightStr)).toBeGreaterThanOrEqual(820);
    expect(dialog?.querySelectorAll('[role="button"][aria-label^="Worker "]').length).toBe(20);
    unmount();
  });

  it("yields Escape to a higher modal dialog mounted above fullscreen and traps Tab focus", () => {
    const { container, flushResize, unmount } = mountFleetScreen();
    act(() => {
      container.querySelector<HTMLButtonElement>('button[aria-label="Expand fleet graph"]')?.click();
    });
    flushResize();

    const dialog = document.querySelector<HTMLElement>('[data-fleet-graph-fullscreen="true"]');
    expect(dialog).not.toBeNull();

    // A topmost modal (e.g. Command Palette) mounted later receives Escape without closing the graph underneath.
    const topDialog = document.createElement("div");
    topDialog.setAttribute("role", "dialog");
    topDialog.setAttribute("aria-modal", "true");
    document.body.append(topDialog);

    act(() => {
      window.dispatchEvent(keyDownEvent("Escape", { keyCode: 27 }));
    });
    expect(document.querySelector('[data-fleet-graph-fullscreen="true"]')).not.toBeNull();

    topDialog.remove();

    // Tab wraps within the fullscreen dialog instead of escaping to background app controls.
    const exitButton = dialog?.querySelector<HTMLButtonElement>('button[aria-label="Exit fullscreen"]');
    expect(exitButton).not.toBeNull();
    act(() => {
      dialog?.dispatchEvent(keyDownEvent("Tab", { shiftKey: true }));
    });
    expect(dialog?.contains(document.activeElement)).toBe(true);

    unmount();
  });

  it("supports Korean KeyF physical key and ignores key repeat", () => {
    const { flushResize, unmount } = mountFleetScreen();

    act(() => {
      window.dispatchEvent(keyDownEvent("f", { code: "KeyF", repeat: true }));
    });
    expect(document.querySelector('[data-fleet-graph-fullscreen="true"]')).toBeNull();

    act(() => {
      window.dispatchEvent(keyDownEvent("ㄹ", { code: "KeyF", isComposing: false }));
    });
    flushResize();
    expect(document.querySelector('[data-fleet-graph-fullscreen="true"]')).not.toBeNull();

    act(() => {
      window.dispatchEvent(keyDownEvent("ㄹ", { code: "KeyF", isComposing: false }));
    });
    expect(document.querySelector('[data-fleet-graph-fullscreen="true"]')).toBeNull();
    unmount();
  });
});

describe("Fleet fluid wide-screen layout, summary strip, overflow actions, filtering, and virtualization", () => {
  function makeMixedSnapshot(count: number): FleetSnapshot {
    return {
      machines: Array.from({ length: count }, (_, index) => ({
        status: {
          machine: {
            nodeId: `node-${index + 1}`,
            name: index === 0 ? "Studio Home" : index === 1 ? "Build Linux" : index === 2 ? "GPU Runner" : `Worker ${String(index + 1).padStart(2, "0")}`,
          },
          state: index === 1 ? ("offline" as const) : index === 2 ? ("update_needed" as const) : ("online" as const),
          version: "1",
        },
        sample: index === 1 ? null : sample,
      })),
    };
  }

  function mountFluidFleet(options: {
    readonly data?: FleetSnapshot;
    readonly onOpenSettings?: (id: string) => void;
    readonly onCordonMachine?: ((id: string, cordoned: boolean) => void) | undefined;
    readonly onDrainMachine?: ((id: string, draining: boolean) => void) | undefined;
  } = {}) {
    Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
    const shims = installGraphJsdomShims();
    cleanupShims = shims.restore;
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    const onOpenSettings = options.onOpenSettings ?? vi.fn();

    const richSnapshot = (options.data ?? {
      home: { nodeId: "dev-1", name: "Studio Home", voterCount: 3, healthy: true },
      machines: [
        {
          status: { machine: { nodeId: "dev-1", name: "Studio Home" }, state: "online" as const, version: "1" },
          sample,
          relayBytesToday: 2 * 1024 * 1024,
        },
        {
          status: { machine: { nodeId: "dev-2", name: "Build Linux" }, state: "offline" as const, version: "1" },
          sample: null,
          relayBytesToday: 512 * 1024,
        },
        {
          status: { machine: { nodeId: "dev-3", name: "GPU Runner" }, state: "update_needed" as const, version: "1" },
          sample,
        },
      ],
    }) as unknown as FleetSnapshot;

    act(() => {
      root.render(
        <V1I18n>
          <FleetScreen
            snapshot={richSnapshot}
            unavailable={null}
            live={true}
            tab="table"
            onTab={vi.fn()}
            selectedMachineId={null}
            onSelectMachine={vi.fn()}
            onOpenSettings={onOpenSettings}
            onCordonMachine={options.onCordonMachine}
            onDrainMachine={options.onDrainMachine}
          />
        </V1I18n>,
      );
    });
    act(() => {
      shims.flushResize();
    });

    const unmount = () => {
      act(() => {
        root.unmount();
      });
      container.remove();
    };
    activeUnmounts.push(unmount);
    return { container, onOpenSettings, unmount };
  }

  function setInputValue(input: HTMLInputElement, value: string) {
    const descriptor = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
    descriptor?.set?.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  }

  it("hides unreported Home and Relay summary rows on 1-machine hosts, exposes ARIA rowgroups, and localizes in Korean", () => {
    const { container, unmount } = mountFluidFleet({ data: snapshot });
    expect(container.querySelector("[data-fleet-summary-strip]")).toBeNull();

    const table = container.querySelector<HTMLElement>('[role="table"][data-fleet-machines-table]');
    expect(table).not.toBeNull();
    const rowgroups = table?.querySelectorAll(':scope > [role="rowgroup"]') ?? [];
    expect(rowgroups.length).toBe(2);
    // Machine, Running, Load, Memory, Disk, Version, Providers, Relay, actions.
    expect(rowgroups[0]?.querySelectorAll('[role="columnheader"]').length).toBe(9);
    expect(rowgroups[1]?.querySelectorAll('[role="row"]').length).toBe(1);

    act(() => setWebLocaleForTest("ko"));
    expect(container.textContent).toContain("플릿");
    expect(container.textContent).toContain("테이블");
    expect(container.textContent).toContain("분석");
    expect(container.textContent).toContain("기기");
    expect(container.textContent).toContain("설정…");
    unmount();
  });

  it("never fabricates Home or Relay values when the host does not report them", () => {
    const { container, unmount } = mountFluidFleet({ data: multiMachineSnapshot });

    const summaryStrip = container.querySelector<HTMLElement>("[data-fleet-summary-strip]");
    expect(summaryStrip?.querySelector("[data-fleet-relay-today]")?.textContent).toContain("—");
    expect(summaryStrip?.querySelector("[data-fleet-home-summary]")?.textContent).toContain("Not reported");
    expect(container.querySelector("[data-fleet-home-tag]")).toBeNull();
    expect(container.querySelector('[data-fleet-host-relay="dev-1"]')?.textContent).toBe("—");
    expect(container.querySelector('[data-fleet-host-relay="dev-2"]')?.textContent).toBe("—");
    // Filter bar stays hidden for <= 12 hosts.
    expect(container.querySelector("[data-fleet-filter-bar]")).toBeNull();
    unmount();
  });

  it("renders full-width fluid layout, host-reported summary strip, Home tag, direct Settings button, and right-aligned relay bytes", () => {
    const onOpenSettings = vi.fn();
    const { container, unmount } = mountFluidFleet({ onOpenSettings });

    const content = container.querySelector<HTMLElement>("[data-fleet-screen-content]");
    expect(content).not.toBeNull();
    expect(content?.className).toContain("fleet-screen-content");
    expect(content?.style.width).toBe("100%");
    expect(content?.style.maxWidth).toBe("");

    const graphCard = container.querySelector<HTMLElement>("[data-fleet-graph-card]");
    expect(graphCard?.style.width).toBe("100%");

    const summaryStrip = container.querySelector<HTMLElement>("[data-fleet-summary-strip]");
    expect(summaryStrip?.textContent).toContain("Relay today");
    expect(summaryStrip?.textContent).toContain("2.5 MB");
    expect(summaryStrip?.textContent).toContain("Home:");
    expect(summaryStrip?.textContent).toContain("Studio Home");

    const homeRow = container.querySelector<HTMLElement>('[data-fleet-machine-row="dev-1"]');
    expect(homeRow?.querySelector("[data-fleet-home-tag]")?.textContent).toBe("Home · fires routines");
    const nonHomeRow = container.querySelector<HTMLElement>('[data-fleet-machine-row="dev-2"]');
    expect(nonHomeRow?.querySelector("[data-fleet-home-tag]")).toBeNull();

    const relayCell = container.querySelector<HTMLElement>('[data-fleet-host-relay="dev-1"]');
    expect(relayCell?.textContent).toBe("2 MB");
    expect(relayCell?.style.textAlign).toBe("right");
    expect(relayCell?.style.fontVariantNumeric).toBe("tabular-nums");
    expect(container.querySelector<HTMLElement>('[data-fleet-host-relay="dev-3"]')?.textContent).toBe("—");

    // Direct row Settings… button remains clickable alongside the ⋯ menu.
    const rowSettings = [...(homeRow?.querySelectorAll("button") ?? [])].find((btn) => btn.textContent?.trim() === "Settings…");
    expect(rowSettings).toBeDefined();
    act(() => {
      rowSettings?.click();
    });
    expect(onOpenSettings).toHaveBeenCalledWith("dev-1");

    unmount();
  });

  it("renders Cordon and Drain honestly disabled in the portaled menu when no host callbacks are wired", () => {
    const { container, unmount } = mountFluidFleet();

    const trigger = container.querySelector<HTMLButtonElement>('[data-fleet-host-menu-trigger="dev-1"]');
    act(() => {
      trigger?.click();
    });

    // Menu is portaled to v1PortalRoot() outside the table container so overflow never clips it.
    const menu = document.body.querySelector<HTMLElement>('[role="menu"][data-fleet-host-menu="dev-1"]');
    expect(menu).not.toBeNull();
    expect(container.contains(menu)).toBe(false);

    const cordonItem = menu?.querySelector<HTMLButtonElement>('[role="menuitem"][data-fleet-action="cordon"]');
    const drainItem = menu?.querySelector<HTMLButtonElement>('[role="menuitem"][data-fleet-action="drain"]');
    expect(cordonItem?.disabled).toBe(true);
    expect(cordonItem?.textContent).toContain("Host command unavailable");
    expect(drainItem?.disabled).toBe(true);
    expect(drainItem?.textContent).toContain("Host command unavailable");

    act(() => {
      cordonItem?.click();
      drainItem?.click();
    });
    expect(container.querySelector("[data-fleet-control-tag]")).toBeNull();
    expect(container.querySelector("[data-fleet-action-feedback]")).toBeNull();
    unmount();
  });

  it("wires portaled Cordon and Drain actions with keyboard navigation and focus restoration when host callbacks are provided", () => {
    const onOpenSettings = vi.fn();
    const onCordonMachine = vi.fn();
    const onDrainMachine = vi.fn();
    const { container, unmount } = mountFluidFleet({ onOpenSettings, onCordonMachine, onDrainMachine });

    // Never inline Cordon or Drain buttons in the table before opening the overflow menu.
    const inlineButtons = [...container.querySelectorAll("button")].map((btn) => btn.textContent?.trim());
    expect(inlineButtons).not.toContain("Cordon");
    expect(inlineButtons).not.toContain("Drain");

    const menuTrigger = container.querySelector<HTMLButtonElement>('[data-fleet-host-menu-trigger="dev-1"]');
    expect(menuTrigger).not.toBeNull();
    act(() => {
      menuTrigger?.click();
    });

    const menu = document.body.querySelector<HTMLElement>('[role="menu"][data-fleet-host-menu="dev-1"]');
    expect(menu).not.toBeNull();
    const cordonItem = menu?.querySelector<HTMLButtonElement>('[role="menuitem"][data-fleet-action="cordon"]');
    const drainItem = menu?.querySelector<HTMLButtonElement>('[role="menuitem"][data-fleet-action="drain"]');
    const settingsItem = menu?.querySelector<HTMLButtonElement>('[role="menuitem"][data-fleet-action="settings"]');
    expect(document.activeElement).toBe(cordonItem);

    // ArrowDown, End, Home move focus across enabled menuitems; Escape closes and restores trigger focus.
    act(() => {
      menu?.dispatchEvent(keyDownEvent("ArrowDown"));
    });
    expect(document.activeElement).toBe(drainItem);
    act(() => {
      menu?.dispatchEvent(keyDownEvent("End"));
    });
    expect(document.activeElement).toBe(settingsItem);
    act(() => {
      menu?.dispatchEvent(keyDownEvent("Home"));
    });
    expect(document.activeElement).toBe(cordonItem);
    act(() => {
      document.dispatchEvent(keyDownEvent("Escape"));
    });
    expect(document.body.querySelector('[role="menu"][data-fleet-host-menu="dev-1"]')).toBeNull();
    expect(document.activeElement).toBe(menuTrigger);

    // Trigger Cordon.
    act(() => {
      menuTrigger?.click();
    });
    act(() => {
      document.body.querySelector<HTMLButtonElement>('[role="menuitem"][data-fleet-action="cordon"]')?.click();
    });
    expect(onCordonMachine).toHaveBeenCalledWith("dev-1", true);
    expect(container.querySelector('[data-fleet-control-tag="cordoned"]')?.textContent).toBe("Cordoned");
    expect(container.querySelector("[data-fleet-action-feedback]")?.textContent).toContain("Studio Home cordoned");

    // Re-open menu and trigger Drain.
    act(() => {
      menuTrigger?.click();
    });
    act(() => {
      document.body.querySelector<HTMLButtonElement>('[role="menuitem"][data-fleet-action="drain"]')?.click();
    });
    expect(onDrainMachine).toHaveBeenCalledWith("dev-1", true);
    expect(container.querySelector('[data-fleet-control-tag="draining"]')?.textContent).toBe("Draining");

    // Re-open menu and trigger Settings…
    act(() => {
      menuTrigger?.click();
    });
    act(() => {
      document.body.querySelector<HTMLButtonElement>('[role="menuitem"][data-fleet-action="settings"]')?.click();
    });
    expect(onOpenSettings).toHaveBeenCalledWith("dev-1");
    unmount();
  });

  it("shows filter bar above 12 hosts and filters by search query and status (All, Online, Offline, Attention)", () => {
    const { container, unmount } = mountFluidFleet({ data: makeMixedSnapshot(15) });
    expect(container.querySelector("[data-fleet-filter-bar]")).not.toBeNull();

    act(() => {
      container.querySelector<HTMLButtonElement>('[data-fleet-status-filter="offline"]')?.click();
    });
    expect(container.querySelectorAll("[data-fleet-machine-row]").length).toBe(1);
    expect(container.querySelector('[data-fleet-machine-row="node-2"]')).not.toBeNull();

    act(() => {
      container.querySelector<HTMLButtonElement>('[data-fleet-status-filter="attention"]')?.click();
    });
    expect(container.querySelectorAll("[data-fleet-machine-row]").length).toBe(1);
    expect(container.querySelector('[data-fleet-machine-row="node-3"]')).not.toBeNull();

    act(() => {
      container.querySelector<HTMLButtonElement>('[data-fleet-status-filter="all"]')?.click();
    });
    const search = container.querySelector<HTMLInputElement>("[data-fleet-host-search]");
    expect(search).not.toBeNull();
    act(() => {
      if (search) setInputValue(search, "GPU");
    });
    expect(container.querySelectorAll("[data-fleet-machine-row]").length).toBe(1);
    expect(container.querySelector('[data-fleet-machine-row="node-3"]')).not.toBeNull();

    unmount();
  });

  it("virtualizes rows when more than 12 hosts match", () => {
    const { container, unmount } = mountFluidFleet({ data: makeDenseSnapshot(25) });
    const viewport = container.querySelector<HTMLElement>("[data-fleet-virtual-viewport]");
    expect(viewport).not.toBeNull();
    expect(viewport?.getAttribute("data-fleet-virtualized")).toBe("true");
    expect(viewport?.getAttribute("data-fleet-total-count")).toBe("25");

    const renderedCount = container.querySelectorAll("[data-fleet-machine-row]").length;
    expect(renderedCount).toBeGreaterThan(0);
    expect(renderedCount).toBeLessThan(25);

    // Scrolling updates the virtualized slice toward later hosts.
    act(() => {
      if (viewport) {
        viewport.scrollTop = 720;
        viewport.dispatchEvent(new Event("scroll"));
      }
    });
    expect(container.querySelector('[data-fleet-machine-row="node-25"]')).not.toBeNull();
    expect(container.querySelector('[data-fleet-machine-row="node-1"]')).toBeNull();
    unmount();
  });

  it("hydrates drainState from host snapshots and reconciles optimistic toggles on snapshot updates", () => {
    Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
    const shims = installGraphJsdomShims();
    cleanupShims = shims.restore;
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    activeUnmounts.push(() => {
      act(() => root.unmount());
      container.remove();
    });
    const onCordonMachine = vi.fn();
    const onDrainMachine = vi.fn();

    const makeSnap = (dev1Drain: string, dev2Drain: string): FleetSnapshot =>
      ({
        machines: [
          {
            status: { machine: { nodeId: "dev-1", name: "Mac Studio" }, state: "online", version: "1", drainState: dev1Drain },
            sample,
          },
          {
            status: { machine: { nodeId: "dev-2", name: "Build Mini" }, state: "online", version: "1" },
            drainState: dev2Drain,
            sample,
          },
        ],
      }) as unknown as FleetSnapshot;

    const renderSnap = (snap: FleetSnapshot) => {
      act(() => {
        root.render(
          <V1I18n>
            <FleetScreen
              snapshot={snap}
              unavailable={null}
              live={true}
              tab="table"
              onTab={vi.fn()}
              selectedMachineId={null}
              onSelectMachine={vi.fn()}
              onOpenSettings={vi.fn()}
              onCordonMachine={onCordonMachine}
              onDrainMachine={onDrainMachine}
            />
          </V1I18n>,
        );
      });
    };

    renderSnap(makeSnap("cordoned", "drained"));
    act(() => shims.flushResize());

    expect(container.querySelector('[data-fleet-machine-row="dev-1"] [data-fleet-control-tag="cordoned"]')?.textContent).toBe("Cordoned");
    expect(container.querySelector('[data-fleet-machine-row="dev-2"] [data-fleet-control-tag="drained"]')?.textContent).toBe("Drained");
    expect(container.querySelector("[data-fleet-control-summary]")?.textContent).toContain("1 cordoned");
    expect(container.querySelector("[data-fleet-control-summary]")?.textContent).toContain("1 drained");

    // Optimistic uncordon on dev-1 transitions locally while awaiting host confirmation.
    act(() => {
      container.querySelector<HTMLButtonElement>('[data-fleet-host-menu-trigger="dev-1"]')?.click();
    });
    act(() => {
      document.body.querySelector<HTMLButtonElement>('[role="menuitem"][data-fleet-action="cordon"]')?.click();
    });
    expect(onCordonMachine).toHaveBeenCalledWith("dev-1", false);
    expect(container.querySelector('[data-fleet-machine-row="dev-1"] [data-fleet-control-tag]')).toBeNull();

    // Authoritative host snapshot reconciles immediately even if host reports draining / active.
    renderSnap(makeSnap("draining", "active"));
    expect(container.querySelector('[data-fleet-machine-row="dev-1"] [data-fleet-control-tag="draining"]')?.textContent).toBe("Draining");
    expect(container.querySelector('[data-fleet-machine-row="dev-2"] [data-fleet-control-tag]')).toBeNull();
  });

  it("renders Raft cluster recovery banner on quorum loss or degraded state and hides it when healthy", () => {
    const onRetry = vi.fn();
    const onDetails = vi.fn();
    const degradedSnapshot = {
      home: { nodeId: "dev-1", name: "Studio Home", voterCount: 3, healthy: false },
      controlPlane: {
        state: "quorum_lost",
        hasQuorum: false,
        leaderNodeId: "dev-1",
        voters: ["dev-1", "dev-2", "dev-3"],
        error: "Only 1 of 3 voters reachable",
      },
      machines: [
        {
          status: { machine: { nodeId: "dev-1", name: "Studio Home" }, state: "online", version: "1" },
          sample,
        },
      ],
    } as unknown as FleetSnapshot;

    Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
    const shims = installGraphJsdomShims();
    cleanupShims = shims.restore;
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);

    const mount = (snap: FleetSnapshot) => {
      act(() => {
        root.render(
          <V1I18n>
            <FleetScreen
              snapshot={snap}
              unavailable={null}
              live={true}
              tab="table"
              onTab={vi.fn()}
              selectedMachineId={null}
              onSelectMachine={vi.fn()}
              onOpenSettings={vi.fn()}
              onRetryControlPlane={onRetry}
              onOpenControlPlaneDetails={onDetails}
            />
          </V1I18n>,
        );
      });
    };

    mount(degradedSnapshot);
    act(() => shims.flushResize());

    const banner = container.querySelector<HTMLElement>("[data-fleet-raft-recovery-banner]");
    expect(banner).not.toBeNull();
    expect(banner?.getAttribute("role")).toBe("alert");
    expect(banner?.textContent).toContain("Cluster quorum lost");
    expect(banner?.textContent).toContain("Studio Home");
    expect(banner?.textContent).toContain("3 voters");
    expect(banner?.textContent).toContain("Only 1 of 3 voters reachable");

    act(() => {
      banner?.querySelector<HTMLButtonElement>("[data-fleet-raft-retry]")?.click();
      banner?.querySelector<HTMLButtonElement>("[data-fleet-raft-details]")?.click();
    });
    expect(onRetry).toHaveBeenCalledTimes(1);
    expect(onDetails).toHaveBeenCalledTimes(1);

    // Korean locale switches banner copy cleanly.
    act(() => {
      setWebLocaleForTest("ko");
    });
    expect(container.querySelector("[data-fleet-raft-recovery-banner]")?.textContent).toContain("클러스터 정족수 손실");

    // Healthy snapshot hides the recovery banner completely.
    const healthySnapshot = {
      home: { nodeId: "dev-1", name: "Studio Home", voterCount: 3, healthy: true },
      controlPlane: { state: "healthy", hasQuorum: true, leaderNodeId: "dev-1", voterCount: 3, raftServiceHealthy: true },
      machines: degradedSnapshot.machines,
    } as unknown as FleetSnapshot;
    mount(healthySnapshot);
    expect(container.querySelector("[data-fleet-raft-recovery-banner]")).toBeNull();

    activeUnmounts.push(() => {
      act(() => root.unmount());
      container.remove();
    });
  });
});

describe("Fleet graph provider nodes (owner report 2026-12-04: codex drawn as '?')", () => {
  // v1 buildFleet (packages/client-runtime/src/state/fleet.ts:617-690) draws one node per provider instance with counted
  // threads, its logo from the instance's driver; a ready provider without work gets no node.
  const providers = [
    { instanceId: "codex", driver: "codex", displayName: "Codex", enabled: true, capabilities: {}, probe: { status: "ready" } },
    { instanceId: "antigravity", driver: "antigravity", displayName: "Antigravity", enabled: true, capabilities: {}, probe: { status: "ready" } },
  ] as unknown as ServerProviderEntry[];
  const port = {
    subscribe: (cb: (list: ServerProviderEntry[]) => void) => {
      cb(providers);
      return () => {};
    },
    onRefused: () => () => {},
    watchState: () => () => {},
  } as unknown as HostProviderPort;
  const working: FleetSnapshot = {
    machines: [
      {
        status: { machine: { nodeId: "dev-1", name: "Mac Studio" }, state: "online", version: "1" },
        sample,
        work: { running: 1, attention: 0, agents: [{ instanceId: "codex", running: 1, attention: 0 }] },
      },
    ],
  };

  it("draws the Codex logo for a running codex thread and no node for an idle ready Antigravity", () => {
    Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
    const shims = installGraphJsdomShims();
    cleanupShims = shims.restore;
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    act(() => {
      root.render(
        <ProvidersProvider port={port}>
          <V1I18n>
            <FleetScreen snapshot={working} unavailable={null} live tab="table" onTab={vi.fn()}
              selectedMachineId={null} onSelectMachine={vi.fn()} onOpenSettings={vi.fn()} />
          </V1I18n>
        </ProvidersProvider>,
      );
    });
    act(() => shims.flushResize());
    activeUnmounts.push(() => {
      act(() => root.unmount());
      container.remove();
    });

    const agentNodes = [...container.querySelectorAll("svg g > title")]
      .filter((title) => title.textContent?.includes(" · ") && !title.textContent.startsWith("Mac Studio"))
      .map((title) => title.parentElement!);
    expect(agentNodes.map((node) => node.querySelector("title")?.textContent?.split(" · ")[0])).toEqual(["Codex"]);
    const codex = agentNodes[0]!;
    const glyph = codex.querySelector(":scope > svg");
    const codexIcon = providerClients.get(ProviderDriverKind.make("codex"))?.icon;
    expect(glyph?.getAttribute("viewBox")).toBe(codexIcon ? codexIcon.viewBox : "100 100 411 411");
    expect([...codex.querySelectorAll(":scope > text")].map((t) => t.textContent)).not.toContain("?");
  });
});
