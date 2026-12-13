// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import { formatFleetErrorMessage } from "./fleetErrorFormat.ts";
import { FleetScreen } from "./FleetScreen.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

afterEach(() => {
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
});

describe("formatFleetErrorMessage", () => {
  it("localizes Fleet HTTP, malformed, host-error, and raw snake_case messages in en, ko, and ja", async () => {
    await Promise.all([loadWebLocale("ko"), loadWebLocale("ja")]);
    expect(formatFleetErrorMessage("runtime status failed (503)", "en")).toBe(
      "Could not check runtime status (HTTP 503).",
    );
    expect(formatFleetErrorMessage("runtime status failed (503)", "ko")).toBe(
      "런타임 상태를 확인할 수 없습니다 (HTTP 503).",
    );
    expect(formatFleetErrorMessage("routing update failed (500)", "ko")).toBe(
      "라우팅 설정을 저장할 수 없습니다 (HTTP 500).",
    );
    expect(formatFleetErrorMessage("remote mcp status failed (502)", "ja")).toBe(
      "リモート MCP リクエストに失敗しました (HTTP 502)。",
    );
    expect(formatFleetErrorMessage("revoke-all failed (500)", "en")).toBe(
      "Remote MCP request failed (HTTP 500).",
    );
    expect(formatFleetErrorMessage("malformed runtime status payload", "ko")).toBe(
      "호스트가 예상치 못한 응답을 반환했습니다.",
    );
    expect(formatFleetErrorMessage("Host HTTP transport unavailable", "ko")).toBe(
      "호스트 연결을 사용할 수 없습니다.",
    );
    expect(formatFleetErrorMessage("Local host is not connected.", "ko")).toBe(
      "로컬 호스트가 연결되지 않았습니다.",
    );
    expect(formatFleetErrorMessage("quorum_not_established", "en")).toBe("Quorum not established");
    expect(formatFleetErrorMessage("Custom host explanation stays readable.", "en")).toBe(
      "Custom host explanation stays readable.",
    );
  });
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

  it("renders localized recoverable alert card with Retry button when unavailable", async () => {
    await loadWebLocale("ko");
    setWebLocaleForTest("ko");
    const onRetry = vi.fn();
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    await act(async () => {
      root.render(
        <FleetScreen
          {...baseProps}
          live
          unavailable="runtime status failed (503)"
          onRetryControlPlane={onRetry}
        />,
      );
    });
    const alert = host.querySelector("[data-fleet-unavailable]");
    expect(alert?.getAttribute("role")).toBe("alert");
    expect(alert?.textContent).toContain("런타임 상태를 확인할 수 없습니다 (HTTP 503).");
    const retryBtn = host.querySelector<HTMLButtonElement>("[data-fleet-unavailable-retry]");
    expect(retryBtn).not.toBeNull();
    await act(async () => retryBtn?.click());
    expect(onRetry).toHaveBeenCalledTimes(1);
    await act(async () => root.unmount());
  });
});
