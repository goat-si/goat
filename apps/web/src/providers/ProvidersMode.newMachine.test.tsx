// @vitest-environment jsdom
// #4258: what a newly joined machine's Providers screen shows. The host switches off built-ins that are not installed
// there (probe status "disabled", installed: false, cli: "missing") and keeps the person's own choices; the screen
// reads missing (blue) and signed-out providers (the amber of "needs you") as setup steps, never as red failures.
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { newMachineProviderEntries } from "../host/fakeProviders.ts";
import { HostProvider, type HostContextValue } from "../host/HostProvider.tsx";
import { DEFAULT_UI, type UiState } from "../ui-state/uiState.ts";
import { ProvidersProvider } from "./context.tsx";
import { listPort, ProviderView } from "./__tests__/providerFixtures.tsx";
import { ProvidersMode } from "./ProvidersMode.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const AT = "2026-12-07T11:55:00.000Z";
let view: ProviderView;
beforeEach(() => { view = new ProviderView(); });
afterEach(() => view.cleanup());

function mountProviders(ui: Partial<UiState> = {}): HTMLDivElement {
  const port = listPort(newMachineProviderEntries(AT), async (method) =>
    method === "server.searchAcpRegistry" ? { agents: [] } : {},
  );
  const hostValue = { client: { setDocumentHidden: () => {} }, now: () => new Date(Date.parse(AT)) } as unknown as HostContextValue;
  const state: UiState = { ...DEFAULT_UI, mode: "settings", ...ui };
  return view.mount(
    <HostProvider value={hostValue}>
      <ProvidersProvider port={port}>
        <ProvidersMode ui={state} setUi={() => {}} top={null} rail={null} nav={null} />
      </ProvidersProvider>
    </HostProvider>,
  ).container;
}

const row = (container: HTMLElement, id: string) => container.querySelector<HTMLElement>("[data-provider-row=\"" + id + "\"]");
const dot = (el: HTMLElement | null) => el?.querySelector("[data-dot]")?.getAttribute("data-dot");

describe("Providers on a newly joined machine (#4258)", () => {
  it("lists only switched-on providers and reads missing and signed-out ones as setup steps", () => {
    const container = mountProviders();
    const ids = Array.from(container.querySelectorAll("[data-provider-row]")).map((el) => el.getAttribute("data-provider-row"));
    expect(ids).toEqual(["codex", "claudeAgent"]);

    const claude = row(container, "claudeAgent");
    expect(claude?.textContent).toContain("Needs sign-in");
    expect(dot(claude)).toBe("needs");

    expect(dot(row(container, "codex"))).toBe("green");
    expect(container.querySelector("[data-dot=\"red\"]")).toBeNull();
  });

  it("shows a provider GOAT switched off as not installed, with how to install it, in Add a provider", () => {
    const container = mountProviders({ settingsSearch: { view: "add" } });
    const item = (key: string) => container.querySelector<HTMLElement>("[data-catalog-item=\"" + key + "\"]")?.textContent ?? "";
    // Every built-in provider installs from GOAT now, Antigravity included; a CLI installed by hand is found on Check.
    expect(item("antigravity")).toContain("1-click install");
    expect(item("antigravity")).toContain("Install and add");
    expect(item("antigravity")).toMatch(/Check/);
    expect(item("antigravity")).not.toContain("Not checked");
    // One-click install where GOAT can install it.
    expect(item("muse")).toContain("1-click install");
    // Switched off by the person: GOAT has not checked it, and says so.
    expect(item("opencode")).toContain("Not checked");
  });
});
