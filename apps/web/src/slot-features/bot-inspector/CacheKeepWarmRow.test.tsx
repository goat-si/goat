// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import type { CacheKeepWarmStatus } from "@goat2/contracts-rs";
import "../../i18n/groups/bot.ts";
import { CacheKeepWarmRow } from "./CacheKeepWarmRow.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;
afterEach(() => { cleanup?.(); cleanup = null; });

function mount() {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  const render = (status: CacheKeepWarmStatus | null | undefined) => act(() => root.render(<CacheKeepWarmRow status={status} />));
  cleanup = () => { act(() => root.unmount()); host.remove(); };
  return { host, render };
}

const status = (state: CacheKeepWarmStatus["state"], stoppedReason?: CacheKeepWarmStatus["stoppedReason"]): CacheKeepWarmStatus => ({
  state, action: "keepwarm", pingsSent: 1, ...(stoppedReason ? { stoppedReason } : {}),
});

describe("Bot inspector cache keepwarm row", () => {
  it("renders nothing for armed, ended, absent and null statuses", () => {
    const { host, render } = mount();
    for (const value of [status("armed"), status("ended"), undefined, null]) {
      render(value);
      expect(host.querySelector("[data-cache-keepwarm-state]")).toBeNull();
      expect(host.textContent).toBe("");
    }
  });

  it("shows human text only for a stopped status", () => {
    const { host, render } = mount();
    render(status("stopped", "cache_ttl_expired"));
    expect(host.querySelector('[data-cache-keepwarm-state="stopped"]')).not.toBeNull();
    expect(host.textContent).toContain("Cache keepwarm stopped");
    expect(host.textContent).toContain("The cache expired before the next keepwarm request.");
    expect(host.textContent).not.toContain("cache_ttl_expired");
    render(status("armed", "cache_ttl_expired"));
    expect(host.textContent).toBe("");
  });

  it.each([
    "clock_regression_detected", "sleep_or_clock_drift_skipped", "cache_ttl_expired", "ping_was_cold",
    "busy_retry_exhausted", "budget_exhausted", "engine_unsupported", "request_failed",
  ])("explains the %s stop reason", (reason) => {
    const { host, render } = mount();
    render(status("stopped", reason));
    expect(host.querySelector("[data-cache-keepwarm-reason]")?.getAttribute("data-cache-keepwarm-reason")).toBe(reason);
    expect(host.textContent).toContain("Cache keepwarm stopped");
    expect(host.textContent).not.toContain(reason);
  });

  it("uses generic text for a missing or future reason", () => {
    const { host, render } = mount();
    for (const value of [status("stopped"), status("stopped", "future_host_reason")]) {
      render(value);
      expect(host.textContent).toContain("The host stopped cache keepwarm before the window ended.");
    }
  });
});
