// @vitest-environment jsdom
// Settings > Providers lists one row per provider: which account a row opens, which row an account marks, and what stays on
// the page while accounts are switched off, removed, deleted or added.
import { act, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { DEFAULT_UI, type UiState } from "../ui-state/uiState.ts";
import { accountsTestHost, buttonNamed, click, type } from "./__tests__/accountsTestHost.tsx";
import { ProvidersMode } from "./ProvidersMode.tsx";
import type { ServerProviderEntry } from "./wire.ts";

vi.mock("../surfaces.ts", () => ({ confirmDialog: async () => true, projectSettingsToast: () => {} }));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: ReturnType<typeof accountsTestHost>;
let ui: UiState;
let change: (patch: Partial<UiState>) => void;
function Page({ search }: { search: Record<string, string> }) {
  const [state, setState] = useState<UiState>({ ...DEFAULT_UI, mode: "settings", settingsSearch: search });
  ui = state;
  change = (patch) => setState((s) => ({ ...s, ...patch }));
  return <ProvidersMode ui={state} setUi={(patch) => setState((s) => ({ ...s, ...(typeof patch === "function" ? patch(s) : patch) }))} top={null} rail={null} nav={null} />;
}
const open = (search: Record<string, string> = {}, entries?: ServerProviderEntry[], options: { readonly keepsAccounts?: boolean } = { keepsAccounts: true }) => {
  host.unmount();
  host = accountsTestHost(entries, options);
  host.render(<Page search={search} />);
};
beforeEach(() => { host = accountsTestHost(); });
afterEach(() => { host.unmount(); vi.restoreAllMocks(); });

const $ = (selector: string) => document.querySelector<HTMLElement>(selector);
const row = (key: string) => $('[data-provider-row="' + key + '"]');
const rows = () => [...document.querySelectorAll<HTMLElement>("[data-provider-row]")].map((r) => r.dataset.providerRow);
const current = () => [...document.querySelectorAll<HTMLElement>('[data-provider-row][aria-current="page"]')].map((r) => r.dataset.providerRow);
const detail = () => $("[data-provider-detail]")?.dataset.providerDetail;
const detailShown = () => $("[data-settings-list-detail]")?.dataset.settingsDetailOpen === "true";
const cardName = (id: string) => $('[data-account-card="' + id + '"] [data-account-name]');
const action = (id: string) => $('[data-provider-action="' + id + '"]');
const demo = () => demoProviderEntries("2026-12-22T00:00:00.000Z");
const only = (...ids: string[]) => ids.flatMap((id) => demo().filter((e) => e.instanceId === id));
const unnamed = (list: ServerProviderEntry[], id: string) => list.map((e) => { if (e.instanceId !== id) return e; const { displayName: _name, ...rest } = e; return rest; });
/** Holds a command back until the returned function is called. */
const hold = (method: string) => { let release = () => {}; host.gate(method, new Promise<void>((resolve) => { release = resolve; })); return async () => { await act(async () => { release(); }); }; };

describe("one row per provider", () => {
  it("shows a provider's accounts as one row, with its state and how many there are", () => {
    open();
    expect(rows()).toEqual(["codex", "claudeAgent", "opencode", "antigravity", "pi", "omo", "acp-kimi-code", "acp-kilo"]);
    expect(row("codex")?.textContent).toBe("CodexReady \u00b7 2 accounts");
    expect(row("codex")?.querySelector("[data-dot]")?.getAttribute("data-dot")).toBe("green");
    expect(row("opencode")?.textContent).toBe("OpenCodeReady \u00b7 3 providers");
    expect(document.querySelectorAll("[data-account-card]")).toHaveLength(2);
  });

  it("marks the row for an account opened by link, by its card and by adding it", async () => {
    open({ instanceId: "codex-2" });
    expect([detail(), current()]).toEqual(["codex-2", ["codex"]]);
    await click(cardName("codex"));
    expect([detail(), current(), ui.settingsSearch]).toEqual(["codex", ["codex"], { instanceId: "codex" }]);
    await act(async () => { host.fake.run({ type: "set_provider_instance", instanceId: "claudeAgent-2", driver: "claudeAgent", enabled: true, displayName: "Side" }); });
    await act(async () => { change({ settingsSearch: { instanceId: "claudeAgent-2" } }); });
    expect([detail(), current()]).toEqual(["claudeAgent-2", ["claudeAgent"]]);
    expect(row("claudeAgent")?.textContent).toContain("2 accounts");
    expect(rows()).toHaveLength(8);
  });

  it("opens the account by its card even when it was removed from the list", async () => {
    open({ instanceId: "codex-2" }, only("codex", "codex-2"));
    await act(async () => { host.fake.run({ type: "set_provider_instance", instanceId: "codex", driver: "codex", enabled: false, displayName: "Personal" }); change({ providersHidden: ["codex"] }); });
    expect(row("codex")?.textContent).toContain("Codex \u00b7 Work");
    await click(cardName("codex"));
    expect([detail(), current()]).toEqual(["codex", ["codex"]]);
  });

  it("keeps the open account when its row is clicked, and opens the default from another provider or the catalog", async () => {
    open({ instanceId: "codex-2" });
    await click(row("codex"));
    expect(detail()).toBe("codex-2");
    await click(row("opencode"));
    await click(row("codex"));
    expect(detail()).toBe("codex");
    await click(cardName("codex-2"));
    await click($("[data-add-provider-row]"));
    expect(current()).toEqual([]);
    await click(row("codex"));
    expect(detail()).toBe("codex");
  });

  it("opens the chosen default, and passes over a paused one", async () => {
    open({ instanceId: "codex" });
    await click($('[data-account-card="codex-2"] [data-account-set-default]'));
    expect(detail()).toBe("codex");
    await click(row("opencode"));
    await click(row("codex"));
    expect(detail()).toBe("codex-2");
    await click(buttonNamed(document, "Pause Work"));
    await click(row("opencode"));
    await click(row("codex"));
    expect(detail()).toBe("codex");
  });

  it("finds the provider by the name of its second account", async () => {
    open();
    await type($("[data-providers-sidebar] input"), "work");
    expect(rows()).toEqual(["codex"]);
    await type($("[data-providers-sidebar] input"), "Codex \u00b7 Work");
    expect(rows()).toEqual(["codex"]);
    expect($("[data-search-add-custom]")?.textContent).toBe("Add custom provider");
  });

  it("offers no grip when the only provider has two accounts", () => {
    open({}, only("codex", "codex-2"));
    expect(rows()).toEqual(["codex"]);
    expect(document.querySelectorAll("[data-provider-grip]")).toHaveLength(0);
  });

  it("moves the accounts together and changes no account setting", async () => {
    open();
    const grip = $('[data-provider-grip="codex"]');
    expect(grip?.getAttribute("aria-label")).toBe("Reorder Codex");
    await act(async () => { grip?.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true })); });
    expect(host.updateSettings).toHaveBeenCalledExactlyOnceWith({ providerOrder: ["claudeAgent", "codex", "codex-2", "opencode", "antigravity", "pi", "omo", "acp-kimi-code", "acp-kilo"] });
    expect(host.patches).toEqual([]);
    expect(rows().slice(0, 3)).toEqual(["claudeAgent", "codex", "opencode"]);
    expect($("[data-providers-order-status]")?.textContent).toBe("Codex moved to position 2 of 8.");
    expect(document.activeElement).toBe($('[data-provider-grip="codex"]'));
  });
});

describe("the page stays with the person", () => {
  it("lands on the default account and stays there when the default changes", async () => {
    open();
    expect(detail()).toBe("codex");
    await click($('[data-account-card="codex-2"] [data-account-set-default]'));
    expect(detail()).toBe("codex");
    await click(buttonNamed(document, "Pause Personal"));
    expect(detail()).toBe("codex");
  });

  it("lands on the default account when the host says late that it keeps account settings", async () => {
    host.unmount();
    host = accountsTestHost(undefined, { keepsAccounts: true, late: true });
    await host.updateSettings({ driverDefaultAccounts: { codex: "codex-2" } });
    host.render(<Page search={{}} />);
    host.arrive("settings");
    host.arrive("status");
    expect([detail(), current()]).toEqual(["codex-2", ["codex"]]);
  });

  for (const ids of [["codex", "codex-2", "opencode"], ["codex", "opencode"]]) {
    it("keeps an unnamed built-in it landed on while it is switched off (" + ids.join(", ") + ")", async () => {
      open({}, unnamed(only(...ids), "codex"), {});
      expect(detail()).toBe("codex");
      // The host's list says off before the command is answered, and only then is the account marked as kept.
      const answer = hold("goat2.setProviderInstance");
      await click($('[data-provider-detail] [role="switch"]'));
      await act(async () => { host.fake.run({ type: "set_provider_instance", instanceId: "codex", driver: "codex", enabled: false }); });
      expect(ui.providersKeptOff ?? []).toEqual([]);
      expect(detail()).toBe("codex");
      await answer();
      expect(ui.providersKeptOff).toEqual(["codex"]);
      expect([detail(), current()]).toEqual(["codex", ["codex"]]);
    });
  }

  it("hands a deleted account over to the same provider, also when the list comes first", async () => {
    const entries = only("opencode", "codex", "codex-2");
    open({ instanceId: "codex-2" }, entries);
    await act(async () => { await host.updateSettings({ providerOrder: ["opencode", "codex", "codex-2"] }); });
    expect(rows()).toEqual(["opencode", "codex"]);
    await act(async () => { action("delete")?.click(); });
    expect(host.sent("goat2.deleteProviderInstance")).toEqual([{ instanceId: "codex-2" }]);
    expect([detail(), current(), detailShown()]).toEqual(["codex", ["codex"], true]);
  });

  it("keeps the page when another account's card is deleted, and hands over when its own is", async () => {
    const third = { ...only("codex-2")[0]!, instanceId: "codex-3", displayName: "Side" };
    open({ instanceId: "codex-2" }, [...only("opencode", "codex", "codex-2"), third]);
    const remove = async (id: string) => { const button = $('[data-account-card="' + id + '"] [data-provider-action="delete-account"]'); button?.focus(); await click(button); };
    await remove("codex-3");
    expect(host.sent("goat2.deleteProviderInstance")).toEqual([{ instanceId: "codex-3" }]);
    expect([detail(), current(), detailShown(), ui.settingsSearch]).toEqual(["codex-2", ["codex"], true, { instanceId: "codex-2" }]);
    expect(document.activeElement).toBe(cardName("codex-2"));
    await remove("codex-2");
    expect([detail(), current(), detailShown()]).toEqual(["codex", ["codex"], true]);
    expect(document.activeElement).toBe($("[data-provider-detail] h1"));
  });

  it("hands a removed account over to the same provider", async () => {
    open({ instanceId: "codex" }, only("opencode", "codex", "codex-2"));
    await click(action("remove"));
    expect([detail(), current(), detailShown()]).toEqual(["codex-2", ["codex"], true]);
    expect(row("codex")?.textContent).toBe("Codex \u00b7 WorkReady \u00b7 ChatGPT Team");
    expect(ui.settingsSearch).toEqual({ instanceId: "codex-2" });
  });

  it("hands a removed account over to one that is still there and takes work", async () => {
    const third = { ...only("codex-2")[0]!, instanceId: "codex-3", displayName: "Side" };
    open({ instanceId: "codex" }, [...only("opencode", "codex", "codex-2"), third]);
    const answer = hold("goat2.setProviderInstance");
    await click(action("remove"));
    // Another window deletes the next account before this one's answer.
    await act(async () => { host.fake.entries.splice(host.fake.entries.findIndex((e) => e.instanceId === "codex-2"), 1); host.fake.run({ type: "refresh_providers" }); });
    await answer();
    expect([detail(), ui.settingsSearch]).toEqual(["codex-3", { instanceId: "codex-3" }]);
  });

  it("stays on the list when the person went back while the account was being removed", async () => {
    open({ instanceId: "codex" }, only("opencode", "codex", "codex-2"));
    const answer = hold("goat2.setProviderInstance");
    await click(action("remove"));
    await click($("[data-settings-ld-back]"));
    expect(detailShown()).toBe(false);
    await answer();
    expect(ui.settingsSearch).toEqual({ instanceId: "codex-2", list: "1" });
    expect([current(), detailShown()]).toEqual([["codex"], false]);
  });

  it("returns to the list when the only account of a provider is deleted", async () => {
    open({ instanceId: "acp-kilo" });
    expect(detailShown()).toBe(true);
    await act(async () => { action("delete")?.click(); });
    expect(rows()).not.toContain("acp-kilo");
    expect(detailShown()).toBe(false);
  });
});
