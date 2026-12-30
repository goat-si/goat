// @vitest-environment jsdom
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { click } from "./__tests__/accountsTestHost.tsx";
import { defaultInstanceConfig, DetailView, AT, NOW, setInputValue, driverEntry } from "./__tests__/providerFixtures.tsx";
import { validateAutoCompactWindow } from "./ProviderDetail.tsx";
import type { ServerProviderEntry } from "./wire.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let view: DetailView;
beforeEach(() => { view = new DetailView(NOW, true); });
afterEach(() => view.cleanup());

const entryFor = (driver: "claudeAgent" | "codex", config: string[] = []): ServerProviderEntry =>
  ({ ...driverEntry(AT, driver), config });

function compactControls(dom: HTMLElement) {
  const input = dom.querySelector<HTMLInputElement>('input[aria-label="Auto-compact after"]')!;
  const row = input.closest("div")!.parentElement!.parentElement!;
  const setButton = Array.from(row.querySelectorAll("button")).find((b) => b.textContent === "Set")!;
  return { input, setButton };
}

describe("ProviderDetail autoCompactWindow", () => {
  it("validates 100000..=1000000 token bounds locally", () => {
    expect(validateAutoCompactWindow("")).toBeNull();
    expect(validateAutoCompactWindow("100000")).toBeNull();
    expect(validateAutoCompactWindow("300000")).toBeNull();
    expect(validateAutoCompactWindow("1000000")).toBeNull();
    expect(validateAutoCompactWindow("99999")).toContain("100000");
    expect(validateAutoCompactWindow("1000001")).toContain("1000000");
    expect(validateAutoCompactWindow("300000.5")).not.toBeNull();
    expect(validateAutoCompactWindow("-200000")).not.toBeNull();
  });

  it("renders Auto-compact after row for claudeAgent only", () => {
    const call = vi.fn().mockResolvedValue(undefined);
    const { container: claudeDom } = view.mountDetail(entryFor("claudeAgent"), call);
    expect(claudeDom.textContent).toContain("Auto-compact after");
    const input = claudeDom.querySelector<HTMLInputElement>('input[aria-label="Auto-compact after"]');
    expect(input).not.toBeNull();
    expect(input!.placeholder).toBe("100000–1000000 (tokens)");

    view.cleanup();

    const { container: codexDom } = view.mountDetail(entryFor("codex"), call);
    expect(codexDom.textContent).not.toContain("Auto-compact after");
    expect(codexDom.querySelector('input[aria-label="Auto-compact after"]')).toBeNull();
  });

  it("rejects out-of-range locally without calling host and submits valid values", async () => {
    const call = vi.fn().mockResolvedValue(undefined);
    const { container: dom } = view.mountDetail(entryFor("claudeAgent"), call);
    const { input, setButton } = compactControls(dom);

    act(() => setInputValue(input, "99999"));
    expect(dom.textContent).toContain("Enter an integer between 100000 and 1000000 tokens.");
    await click(setButton);
    expect(call).not.toHaveBeenCalled();

    act(() => setInputValue(input, "300000"));
    await click(setButton);
    expect(call).toHaveBeenCalledTimes(1);
    expect(call).toHaveBeenCalledWith("goat2.setProviderInstance", defaultInstanceConfig("claudeAgent", { autoCompactWindow: "300000" }));
  });

  it("renders Configured + Clear button sending null when autoCompactWindow is present", async () => {
    const call = vi.fn().mockResolvedValue(undefined);
    const { container: dom } = view.mountDetail(entryFor("claudeAgent", ["autoCompactWindow"]), call);
    expect(dom.textContent).toContain("Auto-compact after");
    expect(dom.textContent).toContain("Configured");
    const clearButton = Array.from(dom.querySelectorAll("button")).find((b) => b.textContent === "Clear")!;
    await click(clearButton);
    expect(call).toHaveBeenCalledTimes(1);
    expect(call).toHaveBeenCalledWith("goat2.setProviderInstance", defaultInstanceConfig("claudeAgent", { autoCompactWindow: null }));
  });

  it("surfaces host error when setProviderInstance rejects", async () => {
    const call = vi.fn().mockRejectedValue(new Error("config key autoCompactWindow: invalid"));
    const { container: dom } = view.mountDetail(entryFor("claudeAgent"), call);
    const { input, setButton } = compactControls(dom);

    act(() => setInputValue(input, "300000"));
    await click(setButton);
    expect(dom.textContent).toContain("config key autoCompactWindow: invalid");
  });

  it("saves a preset, shows a custom value without pressing a preset, and clears with Auto", async () => {
    const call = vi.fn().mockResolvedValue(undefined);
    const entry = { ...entryFor("claudeAgent", ["autoCompactWindow"]), displayName: "Work", autoCompactWindow: 300_000 };
    const { container: dom } = view.mountDetail(entry, call);
    const preset = (id: string) => dom.querySelector<HTMLButtonElement>('[data-auto-compact-preset="' + id + '"]')!;
    expect(dom.textContent).toContain("Configured · 300k");
    expect(dom.querySelectorAll('[data-auto-compact-preset][aria-pressed="true"]')).toHaveLength(0);
    await click(preset("400000"));
    expect(call).toHaveBeenLastCalledWith("goat2.setProviderInstance", {
      instanceId: "claudeAgent", driver: "claudeAgent", enabled: entry.enabled, displayName: "Work",
      config: { autoCompactWindow: "400000" },
    });
    await click(preset("auto"));
    expect(call).toHaveBeenLastCalledWith("goat2.setProviderInstance", expect.objectContaining({ config: { autoCompactWindow: null } }));
  });

  it("renders Auto-compact after row for non-claudeAgent providers when host entry advertises autoCompactWindow", () => {
    const call = vi.fn().mockResolvedValue(undefined);
    const entry: ServerProviderEntry = {
      ...entryFor("codex", ["autoCompactWindow"]),
      autoCompactWindow: 400_000,
    };
    const { container: dom } = view.mountDetail(entry, call);
    expect(dom.textContent).toContain("Auto-compact after");
    expect(dom.textContent).toContain("Configured · 400k");
  });
});
