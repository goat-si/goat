// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import { FleetScreen } from "./FleetScreen.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

afterEach(() => {
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
});

describe("FleetScreen UX-STATE-01 loading, offline, and unavailable states", () => {
  const baseProps = {
    snapshot: null,
    tab: "table" as const,
    onTab: () => {},
    selectedMachineId: null,
    onSelectMachine: () => {},
    onOpenSettings: () => {},
    updateCheck: null,
  };

  it("renders matched-geometry delayed loading skeleton only when live=true and snapshot=null", async () => {
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    await act(async () => {
      root.render(<FleetScreen {...baseProps} live unavailable={null} />);
    });
    const loading = host.querySelector("[data-fleet-loading]");
    expect(loading).not.toBeNull();
    expect(loading?.getAttribute("aria-busy")).toBe("true");
    expect(loading?.querySelector("[data-goat-skeleton-delay]")).not.toBeNull();
    expect(host.querySelector("[data-fleet-offline]")).toBeNull();
    await act(async () => root.unmount());
  });

  it("renders calm offline card (never loading skeleton) when live=false and snapshot=null", async () => {
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    await act(async () => {
      root.render(<FleetScreen {...baseProps} live={false} unavailable={null} />);
    });
    expect(host.querySelector("[data-fleet-offline]")).not.toBeNull();
    expect(host.querySelector("[data-fleet-loading]")).toBeNull();
    await act(async () => root.unmount());
  });

  it("renders localized alert card without duplicate status live region when unavailable", async () => {
    await loadWebLocale("ko");
    setWebLocaleForTest("ko");
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    await act(async () => {
      root.render(
        <FleetScreen
          {...baseProps}
          live
          unavailable="runtime status failed (503)"
        />,
      );
    });
    const alert = host.querySelector("[data-fleet-unavailable]");
    expect(alert?.getAttribute("role")).toBe("alert");
    expect(alert?.textContent).toContain("런타임 상태를 확인할 수 없습니다 (HTTP 503).");
    expect(host.querySelectorAll('[role="status"]').length).toBe(0);
    await act(async () => root.unmount());
  });
});
