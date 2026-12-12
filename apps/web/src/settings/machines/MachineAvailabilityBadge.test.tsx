// @vitest-environment jsdom
// Settings › Machines (P15-9): each machine says whether it stays on, as it classified its own last 72 hours.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import type { HostAvailability } from "@goat2/contracts-rs";
import { MachineAvailabilityBadge } from "./MachineAvailabilityBadge.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.body.innerHTML = "";
});

function shown(availability: HostAvailability | undefined): HTMLElement | null {
  cleanup?.();
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  act(() => root.render(<MachineAvailabilityBadge availability={availability} />));
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
  };
  return container.querySelector<HTMLElement>("[data-machine-availability]");
}

describe("Settings › Machines availability", () => {
  it("names an always-on server, a sleeping laptop and a machine still being observed, with what each means", () => {
    expect(shown("always_on")?.textContent).toBe("Always on");
    expect(shown("always_on")?.getAttribute("aria-description")).toBe("On for the last 3 days without a break");
    expect(shown("sleeps")?.textContent).toBe("Sleeps");
    expect(shown("sleeps")?.getAttribute("aria-description")).toBe("Off or asleep for 20 minutes or more in the last 3 days");
    expect(shown("learning")?.textContent).toBe("Learning");
    expect(shown("learning")?.getAttribute("aria-description")).toBe("Watching itself for its first 3 days");
  });

  it("shows nothing for a host before it and for a value a newer host sends", () => {
    expect(shown(undefined)).toBeNull();
    expect(shown("hibernates")).toBeNull();
    expect(shown("constructor")).toBeNull();
  });
});
