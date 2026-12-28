// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { ProvidersProvider } from "./context.tsx";
import type { HostProviderPort } from "./hostProviderPort.ts";
import { ProviderDetail, validateAutoCompactWindow } from "./ProviderDetail.tsx";
import type { ServerProviderEntry } from "./wire.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = Date.parse("2026-11-30T12:00:00.000Z");
const AT = "2026-11-30T11:55:00.000Z";

function makePort(callImpl: (method: string, payload: unknown) => Promise<unknown>): HostProviderPort {
  return {
    subscribe: () => () => {},
    onRefused: () => () => {},
    watchState: () => () => {},
    call: callImpl as HostProviderPort["call"],
  } as unknown as HostProviderPort;
}

function entryFor(driver: "claudeAgent" | "codex", config?: string[]): ServerProviderEntry {
  const base = demoProviderEntries(AT).find((entry) => entry.driver === driver)!;
  return {
    ...base,
    ...(config ? { config } : { config: [] }),
  };
}

let activeRoot: Root | null = null;
let activeHost: HTMLDivElement | null = null;

afterEach(() => {
  if (activeRoot) {
    act(() => activeRoot!.unmount());
    activeRoot = null;
  }
  if (activeHost) {
    activeHost.remove();
    activeHost = null;
  }
});

function mountDetail(entry: ServerProviderEntry, port: HostProviderPort) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  activeHost = container;
  activeRoot = root;
  act(() => {
    root.render(
      <ProvidersProvider port={port}>
        <ProviderDetail
          entry={entry}
          now={NOW}
          onKeptOff={() => {}}
          onRemoved={() => {}}
          onSelect={() => {}}
        />
      </ProvidersProvider>,
    );
  });
  const detailsButton = Array.from(container.querySelectorAll("button")).find((btn) =>
    btn.textContent?.includes("Details"),
  )!;
  act(() => {
    detailsButton.click();
  });
  return container;
}

function setInputValue(input: HTMLInputElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value")?.set;
  setter?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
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
    const claudeDom = mountDetail(entryFor("claudeAgent"), makePort(call));
    expect(claudeDom.textContent).toContain("Auto-compact after");
    const input = claudeDom.querySelector<HTMLInputElement>('input[aria-label="Auto-compact after"]');
    expect(input).not.toBeNull();
    expect(input!.placeholder).toBe("100000–1000000 (tokens)");

    act(() => activeRoot!.unmount());
    activeRoot = null;
    activeHost!.remove();
    activeHost = null;

    const codexDom = mountDetail(entryFor("codex"), makePort(call));
    expect(codexDom.textContent).not.toContain("Auto-compact after");
    expect(codexDom.querySelector('input[aria-label="Auto-compact after"]')).toBeNull();
  });

  it("rejects out-of-range locally without calling host and submits valid values", async () => {
    const call = vi.fn().mockResolvedValue(undefined);
    const dom = mountDetail(entryFor("claudeAgent"), makePort(call));
    const input = dom.querySelector<HTMLInputElement>('input[aria-label="Auto-compact after"]')!;
    const row = input.closest("div")!.parentElement!.parentElement!;
    const setButton = Array.from(row.querySelectorAll("button")).find((b) => b.textContent === "Set")!;

    act(() => {
      setInputValue(input, "99999");
    });
    expect(dom.textContent).toContain("Enter an integer between 100000 and 1000000 tokens.");
    await act(async () => {
      setButton.click();
    });
    expect(call).not.toHaveBeenCalled();

    act(() => {
      setInputValue(input, "300000");
    });
    await act(async () => {
      setButton.click();
    });
    expect(call).toHaveBeenCalledTimes(1);
    expect(call).toHaveBeenCalledWith(
      "goat2.setProviderInstance",
      expect.objectContaining({
        instanceId: "claudeAgent",
        driver: "claudeAgent",
        config: { autoCompactWindow: "300000" },
      }),
    );
  });

  it("renders Configured + Clear button sending null when autoCompactWindow is present", async () => {
    const call = vi.fn().mockResolvedValue(undefined);
    const dom = mountDetail(entryFor("claudeAgent", ["autoCompactWindow"]), makePort(call));
    expect(dom.textContent).toContain("Auto-compact after");
    expect(dom.textContent).toContain("Configured");
    const clearButton = Array.from(dom.querySelectorAll("button")).find((b) => b.textContent === "Clear")!;
    await act(async () => {
      clearButton.click();
    });
    expect(call).toHaveBeenCalledTimes(1);
    expect(call).toHaveBeenCalledWith(
      "goat2.setProviderInstance",
      expect.objectContaining({
        instanceId: "claudeAgent",
        driver: "claudeAgent",
        config: { autoCompactWindow: null },
      }),
    );
  });

  it("surfaces host error when setProviderInstance rejects", async () => {
    const call = vi.fn().mockRejectedValue(new Error("config key autoCompactWindow: invalid"));
    const dom = mountDetail(entryFor("claudeAgent"), makePort(call));
    const input = dom.querySelector<HTMLInputElement>('input[aria-label="Auto-compact after"]')!;
    const row = input.closest("div")!.parentElement!.parentElement!;
    const setButton = Array.from(row.querySelectorAll("button")).find((b) => b.textContent === "Set")!;

    act(() => {
      setInputValue(input, "300000");
    });
    await act(async () => {
      setButton.click();
    });
    expect(dom.textContent).toContain("config key autoCompactWindow: invalid");
  });

  it("saves a preset, shows a custom value without pressing a preset, and clears with Auto", async () => {
    const call = vi.fn().mockResolvedValue(undefined);
    const entry = { ...entryFor("claudeAgent", ["autoCompactWindow"]), displayName: "Work", autoCompactWindow: 300_000 };
    const dom = mountDetail(entry, makePort(call));
    const preset = (id: string) => dom.querySelector<HTMLButtonElement>('[data-auto-compact-preset="' + id + '"]')!;
    expect(dom.textContent).toContain("Configured · 300k");
    expect(dom.querySelectorAll('[data-auto-compact-preset][aria-pressed="true"]')).toHaveLength(0);
    await act(async () => preset("400000").click());
    expect(call).toHaveBeenLastCalledWith("goat2.setProviderInstance", {
      instanceId: "claudeAgent", driver: "claudeAgent", enabled: entry.enabled, displayName: "Work",
      config: { autoCompactWindow: "400000" },
    });
    await act(async () => preset("auto").click());
    expect(call).toHaveBeenLastCalledWith("goat2.setProviderInstance", expect.objectContaining({ config: { autoCompactWindow: null } }));
  });

  it("renders Auto-compact after row for non-claudeAgent providers when host entry advertises autoCompactWindow", () => {
    const call = vi.fn().mockResolvedValue(undefined);
    const entry: ServerProviderEntry = {
      ...entryFor("codex", ["autoCompactWindow"]),
      autoCompactWindow: 400_000,
    };
    const dom = mountDetail(entry, makePort(call));
    expect(dom.textContent).toContain("Auto-compact after");
    expect(dom.textContent).toContain("Configured · 400k");
  });
});
