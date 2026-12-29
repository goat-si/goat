// @vitest-environment jsdom
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { click } from "./__tests__/accountsTestHost.tsx";
import { defaultInstanceConfig, DetailView, driverEntry } from "./__tests__/providerFixtures.tsx";
import type { ServerProviderEntry } from "./wire.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = Date.parse("2026-12-01T12:00:00.000Z");
const AT = "2026-12-01T11:55:00.000Z";

let view: DetailView;
beforeEach(() => { view = new DetailView(NOW); });
afterEach(() => view.cleanup());

function entryFor(
  driver: "claudeAgent" | "codex",
  patch: Partial<Pick<ServerProviderEntry, "codeMode" | "codeModeNote">> = {},
): ServerProviderEntry {
  return { ...driverEntry(AT, driver), ...patch };
}

describe("ProviderDetail Code Mode", () => {
  it("defaults to auto when codeMode is absent and shows helper description", () => {
    const call = vi.fn().mockResolvedValue(undefined);
    const { container: dom } = view.mountDetail(entryFor("claudeAgent"), call);

    const autoBtn = dom.querySelector<HTMLButtonElement>('button[data-code-mode-option="auto"]');
    const offBtn = dom.querySelector<HTMLButtonElement>('button[data-code-mode-option="off"]');
    expect(autoBtn).not.toBeNull();
    expect(offBtn).not.toBeNull();
    expect(autoBtn!.getAttribute("aria-pressed")).toBe("true");
    expect(offBtn!.getAttribute("aria-pressed")).toBe("false");
    expect(dom.textContent).toContain("Auto enables GOAT Code Mode when this provider has no native Code Mode.");
    expect(dom.querySelector("[data-code-mode-note]")).toBeNull();
    // The shared segmented control, still a named group of pressed buttons.
    const group = autoBtn!.parentElement!;
    expect([group.className, group.getAttribute("role"), group.getAttribute("aria-label")]).toEqual(["goat2-segmented", "group", "Code Mode"]);
    expect([autoBtn!.className, offBtn!.className]).toEqual(["goat2-segment", "goat2-segment"]);

    // Clicking the already-selected Auto button does not emit a redundant host command.
    act(() => {
      autoBtn!.click();
    });
    expect(call).not.toHaveBeenCalled();
  });

  it("sends goat2.setProviderInstance with config.codeMode = 'off' when switched to Off", async () => {
    const call = vi.fn().mockResolvedValue(undefined);
    const { container: dom } = view.mountDetail(entryFor("claudeAgent"), call);

    const offBtn = dom.querySelector<HTMLButtonElement>('button[data-code-mode-option="off"]')!;
    await click(offBtn);

    expect(call).toHaveBeenCalledTimes(1);
    expect(call).toHaveBeenCalledWith(
      "goat2.setProviderInstance",
      expect.objectContaining({
        instanceId: "claudeAgent",
        driver: "claudeAgent",
        enabled: true,
        config: { codeMode: "off" },
      }),
    );
  });

  it("sends goat2.setProviderInstance with config.codeMode = 'auto' when switched back to Auto", async () => {
    const call = vi.fn().mockResolvedValue(undefined);
    const { container: dom } = view.mountDetail(entryFor("claudeAgent", { codeMode: "off" }), call);

    const autoBtn = dom.querySelector<HTMLButtonElement>('button[data-code-mode-option="auto"]')!;
    const offBtn = dom.querySelector<HTMLButtonElement>('button[data-code-mode-option="off"]')!;
    expect(autoBtn.getAttribute("aria-pressed")).toBe("false");
    expect(offBtn.getAttribute("aria-pressed")).toBe("true");

    await click(autoBtn);

    expect(call).toHaveBeenCalledTimes(1);
    expect(call).toHaveBeenCalledWith("goat2.setProviderInstance", defaultInstanceConfig("claudeAgent", { codeMode: "auto" }));
  });

  it("renders codeModeNote when provided (probe_failed and native Code Mode)", () => {
    const call = vi.fn().mockResolvedValue(undefined);

    const { container: degradedDom } = view.mountDetail(
      entryFor("claudeAgent", { codeMode: "auto", codeModeNote: "Auto (currently Off: probe_failed)" }),
      call,
    );
    const degradedNote = degradedDom.querySelector("[data-code-mode-note]");
    expect(degradedNote).not.toBeNull();
    expect(degradedNote!.textContent).toBe("Auto (currently Off: probe_failed)");

    view.cleanup();

    const { container: nativeDom } = view.mountDetail(
      entryFor("codex", { codeMode: "auto", codeModeNote: "Native Code Mode active" }),
      call,
    );
    const nativeNote = nativeDom.querySelector("[data-code-mode-note]");
    expect(nativeNote).not.toBeNull();
    expect(nativeNote!.textContent).toBe("Native Code Mode active");
  });

  it("surfaces host errors when setProviderInstance rejects", async () => {
    const call = vi.fn().mockRejectedValue(new Error("codeMode update refused"));
    const { container: dom } = view.mountDetail(entryFor("claudeAgent"), call);

    const offBtn = dom.querySelector<HTMLButtonElement>('button[data-code-mode-option="off"]')!;
    await click(offBtn);

    expect(dom.textContent).toContain("codeMode update refused");
  });
});
