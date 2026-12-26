// @vitest-environment jsdom
// The model picker for a provider with several accounts: one rail icon, the header switcher, "Set default" and the bar.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { accountsTestHost, buttonNamed, click } from "./__tests__/accountsTestHost.tsx";
import { ModelChip } from "./ModelChip.tsx";
import { ModelPicker } from "./ModelPickerPanel.tsx";
import type { Selection } from "./defaultSelection.ts";
import type { ServerProviderEntry } from "./wire.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const AT = "2026-12-22T00:00:00.000Z";
let host: ReturnType<typeof accountsTestHost>;
beforeEach(() => { host = accountsTestHost(); });
afterEach(() => { host.unmount(); });

const $ = (selector: string) => document.querySelector<HTMLElement>(selector);
function show(selection: Selection, entries: ServerProviderEntry[] = demoProviderEntries(AT), extra: { remote?: boolean; machine?: { nodeId: string; name: string } } = {}) {
  const onPick = vi.fn();
  host.render(<ModelPicker entries={entries} selection={selection} width={420} accountScope="thread" onPick={onPick} onClose={vi.fn()} {...extra} />);
  return onPick;
}
const PERSONAL: Selection = { instanceId: "codex", model: "gpt-6.1-sol" };
const WORK: Selection = { instanceId: "codex-2", model: "gpt-6.1-sol" };

describe("model picker accounts", () => {
  it("shows one rail icon per provider with no number on it, and one per registry agent", () => {
    show(WORK);
    const rail = [...document.querySelectorAll<HTMLElement>("[data-rail-provider]")].map((b) => b.dataset.railProvider);
    expect(rail.filter((id) => id?.startsWith("codex"))).toEqual(["codex"]);
    expect(rail).toEqual(expect.arrayContaining(["acp-kimi-code", "acp-kilo"]));
    expect($("[data-model-rail] [data-provider-account-index]")).toBeNull();
  });

  it("keeps the sign-in badge for one account and shows the switcher for two", async () => {
    show(PERSONAL);
    expect($("[data-account-pill]")?.textContent).toBe("Personal");
    expect($("[data-provider-login-badge]")).toBeNull();
    await click($('[data-rail-provider="opencode"]'));
    expect($("[data-account-pill]")).toBeNull();
    expect($("[data-provider-login-badge]")).not.toBeNull();
  });

  it("moves only this thread when a row is clicked, with no dialog and no settings write", async () => {
    const onPick = show(PERSONAL);
    await click($("[data-account-pill]"));
    await click($('[data-account-menu-row="codex-2"] [role="menuitemradio"]'));
    expect(onPick).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ instanceId: "codex-2", model: "gpt-6.1-sol" }));
    expect(host.updateSettings).not.toHaveBeenCalled();
    expect($("[data-account-menu]")).toBeNull();
    expect($('[role="alertdialog"]')).toBeNull();
  });

  it("sets the provider default in one click and does not move the thread", async () => {
    const onPick = show(PERSONAL);
    await click($("[data-account-pill]"));
    expect($('[data-account-menu-row="codex"] [data-account-set-default]')).toBeNull();
    await click($('[data-account-menu-row="codex-2"] [data-account-set-default]'));
    expect(host.updateSettings).toHaveBeenCalledTimes(1);
    expect(host.updateSettings.mock.calls[0]?.[0].providerOrder?.slice(0, 2)).toEqual(["codex-2", "codex"]);
    expect(onPick).not.toHaveBeenCalled();
  });

  it("offers no default for an API key account or for another machine's accounts", async () => {
    const entries = demoProviderEntries(AT).map((e) => (e.instanceId === "codex-2" ? { ...e, probe: { ...e.probe, auth: { ...e.probe.auth, type: "apiKey" } } } : e));
    show(PERSONAL, entries);
    await click($("[data-account-pill]"));
    expect($("[data-account-menu] [data-account-set-default]")).toBeNull();
    host.unmount();
    host = accountsTestHost();
    show(PERSONAL, undefined, { remote: true });
    await click($("[data-account-pill]"));
    expect($('[data-account-menu-row="codex-2"]')).not.toBeNull();
    expect($("[data-account-menu] [data-account-set-default]")).toBeNull();
    // A page scoped to another machine passes that machine and no "remote": its accounts must never land in this one's order.
    host.unmount();
    host = accountsTestHost();
    show(WORK, undefined, { machine: { nodeId: "studio-node", name: "Mac Studio" } });
    expect($("[data-account-save-default]")).toBeNull();
    await click($("[data-account-pill]"));
    expect($("[data-account-menu] [data-account-set-default]")).toBeNull();
  });

  it("shows the bar under the footer only for an account other than the default, and keeps the panel's size", async () => {
    show(PERSONAL);
    expect($("[data-account-override-bar]")).toBeNull();
    const tray = $("[data-model-tray]")?.getAttribute("style");
    const onPick = show(WORK);
    const bar = $("[data-account-override-bar]");
    expect(bar?.previousElementSibling?.hasAttribute("data-model-footer")).toBe(true);
    expect(bar?.textContent).toContain("This thread only: Work");
    expect($("[data-model-tray]")?.getAttribute("style")).toBe(tray);
    await click($("[data-account-revert]"));
    expect(onPick).toHaveBeenCalledWith(expect.objectContaining({ instanceId: "codex", model: "gpt-6.1-sol" }));
    await click($("[data-account-save-default]"));
    expect(host.updateSettings.mock.calls[0]?.[0].providerOrder?.[0]).toBe("codex-2");
    expect($("[data-account-override-bar]")).toBeNull();
  });

  it("reaches Set default with the arrow keys", async () => {
    show(PERSONAL);
    await click($("[data-account-pill]"));
    const { act } = await import("react");
    const press = (key: string) => act(async () => { document.activeElement?.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true })); });
    await press("ArrowDown");
    await press("ArrowRight");
    expect(document.activeElement).toBe($('[data-account-menu-row="codex-2"] [data-account-set-default]'));
    await press("ArrowLeft");
    expect(document.activeElement).toBe($('[data-account-menu-row="codex-2"] [data-choice-row]'));
  });

  it("closes the menu on Escape without closing the picker and returns focus to the switcher", async () => {
    show(PERSONAL);
    await click($("[data-account-pill]"));
    const event = new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true });
    const { act } = await import("react");
    await act(async () => { document.activeElement?.dispatchEvent(event); });
    expect(event.defaultPrevented).toBe(true);
    expect($("[data-account-menu]")).toBeNull();
    expect(document.activeElement).toBe($("[data-account-pill]"));
  });
});

describe("the number beside an Antigravity account", () => {
  const LATER = new Date(Date.now() + 86_400_000).toISOString();
  const agy = (instanceId: string, windows: ReadonlyArray<readonly [string, number]>, driver = "antigravity"): ServerProviderEntry => {
    const base = demoProviderEntries(AT).find((e) => e.instanceId === "codex")!;
    const { displayName: _name, ...rest } = base;
    return { ...rest, instanceId, driver, usage: { providerInstanceId: instanceId, checkedAt: new Date().toISOString(),
      windows: windows.map(([id, usedPercent]) => ({ id, kind: id.endsWith("weekly") ? "weekly" as const : "session" as const, label: id, usedPercent, resetsAt: LATER })) } };
  };
  const FOUR = [["gemini-weekly", 14], ["gemini-5h", 57], ["3p-weekly", 96], ["3p-5h", 98]] as const;
  const SELECTED: Selection = { instanceId: "antigravity", model: "gpt-6.1-sol" };

  it("is the Gemini week in the pill and in every row of its menu", async () => {
    show(SELECTED, [agy("antigravity", FOUR), agy("antigravity-2", [["3p-weekly", 96], ["gemini-weekly", 30], ["gemini-5h", 90]]), agy("antigravity-3", [["3p-weekly", 96]])]);
    expect($("[data-account-pill] [data-account-left]")?.textContent).toBe("86%");
    expect($("[data-account-pill]")?.getAttribute("aria-label")).toContain("86%");
    await click($("[data-account-pill]"));
    const left = (id: string) => $('[data-account-menu-row="' + id + '"] [data-account-left]')?.textContent;
    expect([left("antigravity"), left("antigravity-2"), left("antigravity-3")]).toEqual(["86%", "70%", ""]);
  });

  it("stays the tightest window for another provider", () => {
    show({ ...SELECTED, instanceId: "codex" }, [agy("codex", FOUR, "codex"), agy("codex-2", FOUR, "codex")]);
    expect($("[data-account-pill] [data-account-left]")?.textContent).toBe("2%");
  });
});

describe("composer chip account number", () => {
  const chip = (selection: Selection) => host.render(<ModelChip selection={selection} onChange={vi.fn()} label="Thread" variant="composer" />);

  it("keeps the plain mark on the default account and numbers another one, naming it for screen readers", () => {
    chip(PERSONAL);
    expect($("[data-model-chip-logo] [data-provider-account-index]")).toBeNull();
    expect($("[data-model-chip-trigger]")?.getAttribute("aria-label")).toBe("Thread model: gpt-6.1-sol");
    chip(WORK);
    expect($("[data-model-chip-logo] [data-provider-account-index]")?.getAttribute("data-provider-account-index")).toBe("2");
    expect(buttonNamed(document, "Thread model: gpt-6.1-sol · Work")).toBeDefined();
  });
});
