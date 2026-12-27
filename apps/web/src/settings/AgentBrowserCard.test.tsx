// @vitest-environment jsdom
// Settings > Computer use > Agent browser (Track 6A-2): the switch and the blocked hosts editor write the person-only
// patches the host enforces in both browsers; a bad entry is refused before anything is sent.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { HostSettings } from "@goat2/contracts-rs";
import { AgentBrowserCard } from "./AgentBrowserCard.tsx";
import { normalizeBlockedBrowserHost } from "@goat2/contracts";
import { addBlockedBrowserHost } from "./blockedBrowserHosts.ts";
import { DEFAULT_HOST_SETTINGS } from "./scopedHostSettings.ts";
import type { HostSettingsUpdatePatch } from "./scopedHostSettings.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const flush = async () => { for (let i = 0; i < 10; i += 1) await Promise.resolve(); };
const ends: Array<() => void> = [];
afterEach(() => { for (const end of ends.splice(0)) end(); });

async function mount(settings: HostSettings, props: { allEnvironments?: boolean } = {}) {
  const patches: HostSettingsUpdatePatch[] = [];
  let current = settings;
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const render = () =>
    root.render(createElement(AgentBrowserCard, {
      hostSettings: current,
      settingsStatus: "live",
      unavailableReason: null,
      isAllEnvironments: props.allEnvironments ?? false,
      scopeGeneration: 1,
      currentScopeGeneration: () => 1,
      savePatch: async (patch) => { patches.push(patch); return { ok: true }; },
      onSaved: (apply) => { current = apply(current); render(); },
    }));
  await act(async () => { render(); await flush(); });
  ends.push(() => { act(() => root.unmount()); container.remove(); });
  return { container, patches };
}

async function act2(run: () => void) {
  await act(async () => { run(); await flush(); });
}

function type(input: HTMLInputElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  setter?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

describe("Settings > Computer use > Agent browser", () => {
  it("turns agent browser access off with one person-only patch", async () => {
    const { container, patches } = await mount(DEFAULT_HOST_SETTINGS);
    const toggle = container.querySelector<HTMLButtonElement>("[data-agent-browser-card] [role=switch]");
    expect(toggle?.getAttribute("aria-checked")).toBe("true");
    await act2(() => toggle?.click());
    expect(patches).toEqual([{ enableAgentBrowserAccess: false }]);
    expect(toggle?.getAttribute("aria-checked")).toBe("false");
  });

  it("adds a normalized host, removes one, and refuses an entry that is not a host without sending", async () => {
    const { container, patches } = await mount({ ...DEFAULT_HOST_SETTINGS, blockedBrowserHosts: ["old.test"] });
    const input = container.querySelector<HTMLInputElement>("[data-agent-browser-blocked] input")!;
    const form = container.querySelector<HTMLFormElement>("[data-agent-browser-blocked] form")!;
    await act2(() => type(input, "https://example.com/path"));
    await act2(() => form.requestSubmit());
    expect(patches).toEqual([]);
    expect(container.querySelector("[role=alert]")?.textContent).toContain("example.com");

    await act2(() => type(input, " News.Example.COM:8443 "));
    await act2(() => form.requestSubmit());
    expect(patches).toEqual([{ blockedBrowserHosts: ["old.test", "news.example.com"] }]);
    expect(container.textContent).toContain("news.example.com");

    const remove = container.querySelector<HTMLButtonElement>('[aria-label="Remove old.test"]');
    await act2(() => remove?.click());
    expect(patches.at(-1)).toEqual({ blockedBrowserHosts: ["news.example.com"] });
  });

  const option = (container: HTMLElement, mode: string) =>
    container.querySelector<HTMLInputElement>('[data-agent-browser-capture] input[value="' + mode + '"]')!;

  it("keeps localhost out of capture redaction by default, asks before turning it off and never before turning it on", async () => {
    const { container, patches } = await mount(DEFAULT_HOST_SETTINGS);
    expect(option(container, "skip-localhost").checked).toBe(true);
    const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
    await act2(() => option(container, "off").click());
    expect(confirm).toHaveBeenCalledOnce();
    expect(confirm.mock.calls[0]?.[0]).toContain("Stop hiding passwords");
    expect(patches).toEqual([]);
    expect(option(container, "skip-localhost").checked).toBe(true);

    confirm.mockReturnValue(true);
    await act2(() => option(container, "off").click());
    expect(patches).toEqual([{ browserCaptureRedaction: "off" }]);
    expect(option(container, "off").checked).toBe(true);

    confirm.mockClear();
    await act2(() => option(container, "skip-localhost").click());
    await act2(() => option(container, "all").click());
    expect(confirm).not.toHaveBeenCalled();
    expect(patches.slice(1)).toEqual([{ browserCaptureRedaction: "skip-localhost" }, { browserCaptureRedaction: "all" }]);
    confirm.mockRestore();
  });

  it("claims no capture mode for a machine whose GOAT does not have the setting", async () => {
    const { browserCaptureRedaction: _absent, ...older } = DEFAULT_HOST_SETTINGS;
    const { container, patches } = await mount(older);
    const options = [...container.querySelectorAll<HTMLInputElement>("[data-agent-browser-capture] input")];
    expect(options.map((input) => [input.checked, input.disabled])).toEqual([[false, true], [false, true], [false, true]]);
    expect(container.querySelector("[data-agent-browser-capture]")?.textContent).toContain("Update GOAT on this machine");
    expect(patches).toEqual([]);
  });

  it("is read only with all environments selected, since each machine keeps its own list", async () => {
    const { container } = await mount(DEFAULT_HOST_SETTINGS, { allEnvironments: true });
    expect(container.querySelector<HTMLButtonElement>("[role=switch]")?.disabled).toBe(true);
    expect(container.querySelector<HTMLInputElement>("[data-agent-browser-blocked] input")?.disabled).toBe(true);
  });
});

describe("blocked browser host normalization (v1 rule)", () => {
  it("keeps bare hosts as their hostname and refuses anything else", () => {
    expect(normalizeBlockedBrowserHost(" Example.COM. ")).toBe("example.com");
    expect(normalizeBlockedBrowserHost("[::1]:80")).toBe("[::1]");
    expect(normalizeBlockedBrowserHost("bücher.de")).toBe("xn--bcher-kva.de");
    for (const bad of ["", "http://x.org", "x.org/a", "u@x.org", "a b", "x.org:port"]) {
      expect(normalizeBlockedBrowserHost(bad)).toBeNull();
    }
    expect(addBlockedBrowserHost(["a.org"], "A.org")).toEqual(["a.org"]);
  });
});
