// @vitest-environment jsdom
// Settings > Providers with several accounts: the cards' one-click actions, signing one account out, and adding one.
import { act, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { accountsTestHost, buttonNamed, click, type } from "./__tests__/accountsTestHost.tsx";
import { holdAccountId } from "./accountRequests.ts";
import { useProviderEntries } from "./context.tsx";
import type { Selection } from "./defaultSelection.ts";
import { ModelChip } from "./ModelChip.tsx";
import { ProviderDetail } from "./ProviderDetail.tsx";
import { useProviderOrder } from "./providerOrder.ts";
import { RateLimitRecoveryBar, ThreadRateLimitRecovery } from "./RateLimitRecoveryBar.tsx";

const confirm = vi.hoisted(() => vi.fn<(message: string, options?: unknown) => Promise<boolean>>());
vi.mock("../surfaces.ts", () => ({ confirmDialog: confirm, projectSettingsToast: () => {} }));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: ReturnType<typeof accountsTestHost>;
const spies = { onKeptOff: vi.fn(), onRemoved: vi.fn(), onDeleted: vi.fn(), onSelect: vi.fn() };
function Page({ id }: { id: string }) {
  const entry = useProviderEntries()?.find((e) => e.instanceId === id);
  const providerOrder = useProviderOrder({ scoped: true });
  return entry ? <ProviderDetail entry={entry} now={Date.parse("2026-12-23T00:00:00.000Z")} providerOrder={providerOrder} {...spies} /> : null;
}
beforeEach(() => { host = accountsTestHost(); for (const s of Object.values(spies)) s.mockClear(); confirm.mockReset().mockResolvedValue(true); });
afterEach(() => { host.unmount(); vi.restoreAllMocks(); });

const $ = (selector: string) => document.querySelector<HTMLElement>(selector);
const card = (id: string) => { const c = $('[data-account-card="' + id + '"]'); if (!c) throw new Error("no card " + id); return c; };
const cardIds = () => [...document.querySelectorAll<HTMLElement>("[data-account-card]")].map((c) => c.dataset.accountCard);
const dialog = () => { const d = $('[role="dialog"], [role="alertdialog"]'); if (!d) throw new Error("no dialog"); return d; };
const submit = async () => { await act(async () => { dialog().querySelector("form")?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); }); };

describe("account cards", () => {
  it("lists an Antigravity account's Gemini windows only", () => {
    const window = (id: string, label: string, usedPercent: number) => ({ id, kind: "weekly" as const, label, usedPercent });
    const accounts = demoProviderEntries("2026-12-22T00:00:00.000Z").filter((e) => e.driver === "codex").map((e, i) => {
      const instanceId = i === 0 ? "antigravity" : "antigravity-" + (i + 1);
      return { ...e, instanceId, driver: "antigravity", usage: { providerInstanceId: instanceId, checkedAt: "2026-12-22T23:59:00.000Z",
        windows: [window("gemini-weekly", "Gemini Models · Weekly", 14), window("3p-weekly", "Claude and GPT models · Weekly", 96)] } };
    });
    host.unmount();
    host = accountsTestHost(accounts);
    host.render(<Page id="antigravity" />);
    expect(card("antigravity").textContent).toContain("Gemini Models · Weekly");
    expect(card("antigravity").textContent).toContain("86% left");
    expect(document.body.textContent).not.toContain("Claude and GPT");
  });

  it("lists a provider's accounts only when it has more than one", () => {
    host.render(<Page id="codex" />);
    expect(cardIds()).toEqual(["codex", "codex-2"]);
    expect(card("codex").textContent).toContain("Default");
    host.render(<Page id="opencode" />);
    expect(cardIds()).toEqual([]);
  });

  it("changes the default in one click and shows the new order at once", async () => {
    host.updateSettings.mockImplementation(() => new Promise(() => {}));
    host.render(<Page id="codex" />);
    await click(card("codex-2").querySelector("[data-account-set-default]"));
    expect(cardIds()).toEqual(["codex-2", "codex"]);
    expect(host.updateSettings.mock.calls[0]?.[0].providerOrder?.slice(0, 2)).toEqual(["codex-2", "codex"]);
  });

  it("moves an account with the arrows and stops at the ends", async () => {
    host.render(<Page id="codex" />);
    expect(card("codex").querySelector<HTMLButtonElement>('[data-account-move="up"]')?.disabled).toBe(true);
    await click(card("codex").querySelector('[data-account-move="down"]'));
    expect(cardIds()).toEqual(["codex-2", "codex"]);
    expect(card("codex").querySelector<HTMLButtonElement>('[data-account-move="down"]')?.disabled).toBe(true);
  });

  it("pauses in one click before the host answers, and undoes it with the reason when the host refuses", async () => {
    host.refuse.set("goat2.setProviderInstance", "hold");
    host.render(<Page id="codex" />);
    await click(buttonNamed(card("codex-2"), "Pause Work"));
    expect(card("codex-2").textContent).toContain("Paused");
    expect(host.sent("goat2.setProviderInstance")).toEqual([expect.objectContaining({ instanceId: "codex-2", enabled: false, displayName: "Work" })]);
    host.unmount();
    host = accountsTestHost();
    host.refuse.set("goat2.setProviderInstance", "The host is busy.");
    host.render(<Page id="codex" />);
    await click(buttonNamed(card("codex-2"), "Pause Work"));
    expect(card("codex-2").textContent).not.toContain("Paused");
    expect($('[role="alert"]')?.textContent).toContain("The host is busy.");
  });

  it("turns a paused built-in account back on, from its card and from the header switch", async () => {
    await act(async () => { host.fake.run({ type: "set_provider_instance", instanceId: "codex-3", driver: "codex", enabled: true, displayName: "Third" }); });
    host.render(<Page id="codex" />);
    await click(buttonNamed(card("codex"), "Pause Personal"));
    // The host reports no sign-in for an account that is off.
    expect(host.fake.entries.find((e) => e.instanceId === "codex")).toMatchObject({ enabled: false, probe: { auth: { status: "unknown" } } });
    expect(cardIds()).toEqual(["codex-2", "codex-3", "codex"]);
    await click(buttonNamed(card("codex"), "Resume Personal"));
    expect(host.fake.entries.find((e) => e.instanceId === "codex")?.enabled).toBe(true);
    await click(buttonNamed(card("codex"), "Pause Personal"));
    await click($('[role="switch"]'));
    expect(host.fake.entries.find((e) => e.instanceId === "codex")?.enabled).toBe(true);
  });

  it("keeps a rename and a pause made right after each other", async () => {
    host.render(<Page id="codex" />);
    await click(buttonNamed(card("codex-2"), "Rename Work"));
    await type(card("codex-2").querySelector("input"), "Team");
    await act(async () => {
      card("codex-2").querySelector("form")?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
    });
    await click(buttonNamed(card("codex-2"), "Pause Team"));
    expect(host.sent("goat2.setProviderInstance").at(-1)).toMatchObject({ instanceId: "codex-2", displayName: "Team", enabled: false });
    expect(host.fake.entries.find((e) => e.instanceId === "codex-2")).toMatchObject({ displayName: "Team", enabled: false });
  });

  it("renames in place: Enter saves, Escape leaves the name alone", async () => {
    host.render(<Page id="codex" />);
    await click(buttonNamed(card("codex-2"), "Rename Work"));
    await type(card("codex-2").querySelector("input"), "Team");
    await act(async () => { card("codex-2").querySelector("form")?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
    expect(card("codex-2").querySelector("[data-account-name]")?.textContent).toBe("Team");
    expect(host.sent("goat2.setProviderInstance")).toEqual([expect.objectContaining({ instanceId: "codex-2", enabled: true, displayName: "Team" })]);
    await click(buttonNamed(card("codex-2"), "Rename Team"));
    await act(async () => { card("codex-2").querySelector("input")?.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })); });
    expect(card("codex-2").querySelector("form")).toBeNull();
    expect(document.activeElement).toBe(buttonNamed(card("codex-2"), "Rename Team"));
    expect(host.sent("goat2.setProviderInstance")).toHaveLength(1);
  });

  it("clears a name through the older full-instance write", async () => {
    host.render(<Page id="codex" />);
    await click(buttonNamed(card("codex-2"), "Rename Work"));
    await type(card("codex-2").querySelector("input"), "");
    await act(async () => { card("codex-2").querySelector("form")?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
    expect(host.sent("goat2.setProviderInstance").at(-1)).toEqual({ instanceId: "codex-2", driver: "codex", enabled: true });
    expect(card("codex-2").textContent).toContain("y•••@example.com");
  });
});

describe("signing one account out", () => {
  it("signs out only that account, with Cancel focused first", async () => {
    host.render(<Page id="codex" />);
    await click(buttonNamed(card("codex-2"), "Sign out of Work only"));
    expect(dialog().getAttribute("role")).toBe("alertdialog");
    expect(dialog().textContent).toContain("Only Work is signed out. Your other Codex accounts stay signed in.");
    await vi.waitFor(() => expect(document.activeElement?.textContent).toBe("Cancel"));
    await click(buttonNamed(dialog(), "Sign out"));
    expect(host.sent("providerAuth.logout")).toEqual([{ instanceId: "codex-2" }]);
    expect(host.sent("goat2.deleteProviderInstance")).toEqual([]);
    expect(host.fake.entries.find((e) => e.instanceId === "codex")?.probe.auth.status).toBe("authenticated");
  });

  it("deletes an added account on request, and never offers that for the built-in one", async () => {
    host.render(<Page id="codex" />);
    await click(buttonNamed(card("codex"), "Sign out of Personal only"));
    expect(buttonNamed(dialog(), "Delete account")).toBeUndefined();
    await click(buttonNamed(dialog(), "Cancel"));
    await click(buttonNamed(card("codex-2"), "Sign out of Work only"));
    await click(buttonNamed(document.querySelector('[data-account-logout]') ?? document, "Delete account"));
    expect(host.sent("goat2.deleteProviderInstance")).toEqual([{ instanceId: "codex-2" }]);
    expect(spies.onDeleted).toHaveBeenCalledWith("codex-2");
  });
});

describe("deleting an account from its card", () => {
  const add = (instanceId: string, displayName?: string) => act(async () => {
    host.fake.run({ type: "set_provider_instance", instanceId, driver: "codex", enabled: true, ...(displayName ? { displayName } : {}) });
  });
  const press = async (id: string, name: string) => {
    const button = buttonNamed(card(id), "Delete " + name);
    button?.focus();
    await click(button);
  };

  it("offers it on a paused, signed-out account, and deletes that account only once confirmed", async () => {
    host.render(<Page id="codex" />);
    await click(buttonNamed(card("codex-2"), "Pause Work"));
    // The host reports no sign-in for an account that is off, so Sign out is gone.
    expect(buttonNamed(card("codex-2"), "Sign out of Work only")).toBeUndefined();
    expect(buttonNamed(card("codex-2"), "Delete Work")?.textContent).toBe("Delete");
    confirm.mockResolvedValueOnce(false);
    await press("codex-2", "Work");
    expect(confirm).toHaveBeenCalledExactlyOnceWith(expect.stringContaining("Delete Codex · Work?"), { variant: "destructive", initialFocus: "cancel" });
    expect(host.sent("goat2.deleteProviderInstance")).toEqual([]);
    expect(spies.onDeleted).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(buttonNamed(card("codex-2"), "Delete Work"));
    await press("codex-2", "Work");
    expect(host.sent("goat2.deleteProviderInstance")).toEqual([{ instanceId: "codex-2" }]);
    expect(spies.onDeleted).toHaveBeenCalledExactlyOnceWith("codex-2");
  });

  it("offers it on a signed-in account beside Pause and Sign out, and never on the built-in one", async () => {
    host.render(<Page id="codex" />);
    const names = (id: string) => [...card(id).querySelectorAll("[data-account-actions] button")].map((b) => b.getAttribute("aria-label"));
    expect(names("codex-2")).toEqual(["Pause Work", "Sign out of Work only", "Delete Work"]);
    expect(names("codex")).toEqual(["Pause Personal", "Sign out of Personal only"]);
    await click(buttonNamed(card("codex"), "Pause Personal"));
    expect(names("codex")).toEqual(["Resume Personal"]);
    host.render(<Page id="codex-2" />);
    expect(names("codex")).toEqual(["Resume Personal"]);
  });

  it("names an unnamed account by its number in the question", async () => {
    await add("codex-3");
    host.render(<Page id="codex" />);
    await press("codex-3", "Account 3");
    expect(confirm).toHaveBeenCalledWith(expect.stringContaining("Delete Codex · Account 3?"), expect.anything());
    // The header asks the same way, also while an edit of the account waits for the host.
    await add("codex-3");
    host.refuse.set("goat2.setProviderInstance", "hold");
    confirm.mockClear().mockResolvedValue(false);
    host.render(<Page id="codex-3" />);
    await click(buttonNamed(card("codex-3"), "Pause Account 3"));
    await click($('[data-provider-action="delete"]'));
    expect(confirm).toHaveBeenCalledWith(expect.stringContaining("Delete Codex · Account 3?"), expect.anything());
    expect(host.sent("goat2.deleteProviderInstance")).toEqual([{ instanceId: "codex-3" }]);
  });

  it("asks once however often the button is pressed", async () => {
    let answer = (_yes: boolean) => {};
    confirm.mockImplementation(() => new Promise((resolve) => { answer = resolve; }));
    host.render(<Page id="codex" />);
    await press("codex-2", "Work");
    await press("codex-2", "Work");
    expect(confirm).toHaveBeenCalledTimes(1);
    await act(async () => { answer(false); });
    await press("codex-2", "Work");
    expect(confirm).toHaveBeenCalledTimes(2);
  });

  it("deletes only what the question named: an account changed meanwhile is asked about again, a removed one is left", async () => {
    let answer = (_yes: boolean) => {};
    confirm.mockImplementation(() => new Promise((resolve) => { answer = resolve; }));
    const say = (yes: boolean) => act(async () => { answer(yes); });
    const drop = (id: string) => act(async () => { host.fake.entries.splice(host.fake.entries.findIndex((e) => e.instanceId === id), 1); host.fake.run({ type: "refresh_providers" }); });
    host.render(<Page id="codex" />);
    await press("codex-2", "Work");
    // Another window deletes the account and adds a different one, which gets the free id.
    await drop("codex-2");
    await add("codex-2", "Side");
    await say(true);
    expect(host.sent("goat2.deleteProviderInstance")).toEqual([]);
    expect(confirm).toHaveBeenCalledTimes(2);
    expect(confirm).toHaveBeenLastCalledWith(expect.stringContaining("Delete Codex · Side?"), expect.anything());
    await drop("codex-2");
    await say(true);
    expect(host.sent("goat2.deleteProviderInstance")).toEqual([]);
    expect(confirm).toHaveBeenCalledTimes(2);
    expect(spies.onDeleted).not.toHaveBeenCalled();
    expect(document.activeElement).toBe($("h1"));
  });

  it("does not move the focus on another machine's page", async () => {
    let answer = () => {};
    host.gate("goat2.deleteProviderInstance", new Promise<void>((resolve) => { answer = resolve; }));
    host.render(<Page id="codex" />);
    await press("codex-2", "Work");
    host.unmount();
    const first = host;
    host = accountsTestHost(demoProviderEntries("2026-12-22T00:00:00.000Z").filter((e) => e.instanceId !== "codex-2"));
    host.render(<Page id="codex" />);
    expect($("h1")).not.toBeNull();
    expect(document.activeElement).toBe(document.body);
    await act(async () => { answer(); });
    expect(first.sent("goat2.deleteProviderInstance")).toHaveLength(1);
    expect(document.activeElement).toBe(document.body);
  });

  it("moves the focus to the next card, then the one before, then the heading", async () => {
    await add("codex-3", "Side");
    await add("codex-4", "Spare");
    host.render(<Page id="codex" />);
    const nameOf = (id: string) => card(id).querySelector("[data-account-name]");
    await press("codex-3", "Side");
    expect(cardIds()).toEqual(["codex", "codex-2", "codex-4"]);
    expect(document.activeElement).toBe(nameOf("codex-4"));
    await press("codex-4", "Spare");
    expect(document.activeElement).toBe(nameOf("codex-2"));
    await press("codex-2", "Work");
    expect(cardIds()).toEqual([]);
    expect(document.activeElement).toBe($("h1"));
  });

  it("leaves the focus alone when the person went on before the host answered", async () => {
    await add("codex-3", "Side");
    let answer = () => {};
    host.gate("goat2.deleteProviderInstance", new Promise<void>((resolve) => { answer = resolve; }));
    host.render(<Page id="codex" />);
    await press("codex-3", "Side");
    card("codex").querySelector<HTMLElement>("[data-account-name]")?.focus();
    await act(async () => { answer(); });
    expect(cardIds()).toEqual(["codex", "codex-2"]);
    expect(document.activeElement).toBe(card("codex").querySelector("[data-account-name]"));
  });

  it("keeps the card and the focus, and says why, when the host refuses", async () => {
    host.refuse.set("goat2.deleteProviderInstance", "The host is busy.");
    host.render(<Page id="codex" />);
    await press("codex-2", "Work");
    expect($('[role="alert"]')?.textContent).toContain("The host is busy.");
    expect(cardIds()).toEqual(["codex", "codex-2"]);
    expect(spies.onDeleted).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(buttonNamed(card("codex-2"), "Delete Work"));
  });
});

describe("adding an account", () => {
  const start = async (name: string) => {
    vi.spyOn(window, "open").mockReturnValue(null);
    host.render(<Page id="codex" />);
    await click(buttonNamed(document, "Add another account"));
    expect(host.calls).toEqual([]);
    await type(dialog().querySelector("input"), name);
    await submit();
  };
  const finish = async (email: string) => { await act(async () => { host.fake.completeAuth("codex-3", email); }); };
  const exists = () => host.fake.entries.some((e) => e.instanceId === "codex-3");

  it("creates nothing before a name is given and refuses a name in use", async () => {
    await start("work");
    expect(dialog().textContent).toContain("Another account already has this name.");
    expect(host.calls).toEqual([]);
  });

  it("starts the sign-in at once and keeps the account when it finishes", async () => {
    await start("Side");
    expect(host.sent("goat2.setProviderInstance")).toEqual([expect.objectContaining({ instanceId: "codex-3", displayName: "Side", enabled: true })]);
    expect(host.sent("providerAuth.start")).toEqual([{ instanceId: "codex-3" }]);
    await finish("side@example.com");
    expect(dialog().textContent).toContain("Side is ready");
    await click(buttonNamed(dialog(), "Done"));
    expect(exists()).toBe(true);
    expect(spies.onSelect).toHaveBeenCalledWith("codex-3");
  });

  it("adds an unnamed account and shows its automatic name after sign-in", async () => {
    await start("");
    expect(host.sent("goat2.setProviderInstance")).toEqual([expect.objectContaining({ instanceId: "codex-3", driver: "codex", enabled: true, createOnly: true, clientRequestId: expect.any(String) })]);
    expect(host.sent("providerAuth.start")).toEqual([{ instanceId: "codex-3" }]);
    await finish("alice@example.com");
    expect(dialog().textContent).toContain("a•••@example.com is ready");
    await click(buttonNamed(dialog(), "Done"));
    expect(card("codex-3").textContent).toContain("a•••@example.com");
  });

  it("can be closed while the host has not answered yet, and removes the account when it does", async () => {
    vi.spyOn(window, "open").mockReturnValue(null);
    let answer = () => {};
    host.gate("goat2.setProviderInstance", new Promise<void>((resolve) => { answer = resolve; }));
    host.render(<Page id="codex" />);
    await click(buttonNamed(document, "Add another account"));
    await type(dialog().querySelector("input"), "Side");
    await submit();
    await click(buttonNamed(dialog(), "Cancel"));
    await vi.waitFor(() => expect($("[data-add-account]")).toBeNull());
    host.loseAnswer("goat2.setProviderInstance");
    await act(async () => { answer(); await Promise.resolve(); });
    await vi.waitFor(() => expect(host.sent("goat2.deleteProviderInstance")).toEqual([{ instanceId: "codex-3" }]));
    expect(host.sent("goat2.setProviderInstance")[0]).toEqual(host.sent("goat2.setProviderInstance")[1]);
    expect(exists()).toBe(false);
    expect(host.sent("providerAuth.start")).toEqual([]);
  });

  it("keeps an account another window made in the same slot when the answer to a closed add comes late", async () => {
    vi.spyOn(window, "open").mockReturnValue(null);
    let answer = () => {};
    host.gate("goat2.setProviderInstance", new Promise<void>((resolve) => { answer = resolve; }));
    host.loseAnswer("goat2.setProviderInstance");
    host.render(<Page id="codex" />);
    await click(buttonNamed(document, "Add another account"));
    await submit();
    await click(buttonNamed(dialog(), "Cancel"));
    await act(async () => {
      host.fake.run({ type: "delete_provider_instance", instanceId: "codex-3" });
      host.fake.run({ type: "set_provider_instance", instanceId: "codex-3", driver: "codex", enabled: true });
      host.fake.completeAuth("codex-3", "bea@example.com");
    });
    await act(async () => { answer(); await Promise.resolve(); });
    await vi.waitFor(() => expect(host.sent("goat2.setProviderInstance")).toHaveLength(2));
    await act(async () => { await Promise.resolve(); });
    expect(host.sent("goat2.deleteProviderInstance")).toEqual([]);
    expect(exists()).toBe(true);
  });

  it("never lets the clean-up of an add that was left behind delete a later account", async () => {
    vi.spyOn(window, "open").mockReturnValue(null);
    let giveUp = () => {};
    host.render(<Page id="codex" />);
    await click(buttonNamed(document, "Add another account"));
    await type(dialog().querySelector("input"), "Side");
    // The first request never reaches the list and gives up only after the second account is finished.
    host.loseRequest("goat2.setProviderInstance", new Promise<void>((resolve) => { giveUp = resolve; }));
    await submit();
    await click(buttonNamed(dialog(), "Cancel"));
    await vi.waitFor(() => expect($("[data-add-account]")).toBeNull());
    host.reset("goat2.setProviderInstance");
    await click(buttonNamed(document, "Add another account"));
    await type(dialog().querySelector("input"), "Side");
    await submit();
    const second = String(host.sent("goat2.setProviderInstance").at(-1)?.instanceId);
    expect(second).toBe("codex-4");
    await act(async () => { host.fake.completeAuth(second, "side@example.com"); });
    await click(buttonNamed(dialog(), "Done"));
    await act(async () => { giveUp(); await Promise.resolve(); });
    await vi.waitFor(() => expect(host.sent("goat2.deleteProviderInstance")).toEqual([{ instanceId: "codex-3" }]));
    expect(host.fake.entries.some((e) => e.instanceId === second)).toBe(true);
  });

  it("does not take over another window's account after a refusal, or one with another name", async () => {
    vi.spyOn(window, "open").mockReturnValue(null);
    const elsewhere = (displayName: string) => act(async () => { host.fake.run({ type: "set_provider_instance", instanceId: "codex-3", driver: "codex", enabled: true, displayName }); });
    host.refuse.set("goat2.setProviderInstance", "Not now.");
    host.render(<Page id="codex" />);
    await click(buttonNamed(document, "Add another account"));
    await type(dialog().querySelector("input"), "Side");
    await submit();
    await elsewhere("Side");
    expect($("[data-add-account]")?.dataset.addAccount).toBe("name");
    await click(buttonNamed(dialog(), "Cancel"));
    expect(host.sent("goat2.deleteProviderInstance")).toEqual([]);
    expect(exists()).toBe(true);
  });

  it("asks for the API key method when that was chosen", async () => {
    host.render(<Page id="codex" />);
    await click(buttonNamed(document, "Add another account"));
    await type(dialog().querySelector("input"), "Key");
    await click(dialog().querySelector('input[value="api-key"]'));
    await submit();
    expect(host.sent("providerAuth.start")).toEqual([{ instanceId: "codex-3", methodId: "api-key" }]);
  });

  it("leaves no account behind when the sign-in is cancelled", async () => {
    await start("Side");
    await click(buttonNamed(dialog(), "Don't add"));
    expect(host.sent("providerAuth.cancel")).toHaveLength(1);
    expect(exists()).toBe(false);
    expect(spies.onSelect).not.toHaveBeenCalled();
  });

  it("does not keep an account that is already here", async () => {
    await start("Copy");
    await act(async () => {
      const e = host.fake.entries.find((x) => x.instanceId === "codex-3");
      const original = host.fake.entries.find((x) => x.instanceId === "codex");
      if (!e || !original) throw new Error("no entry");
      host.fake.completeAuth("codex-3");
      const now = host.fake.entries.find((x) => x.instanceId === "codex-3");
      if (now) now.probe = { ...now.probe, auth: original.probe.auth };
      host.fake.run({ type: "refresh_providers", instanceId: "codex-3" });
    });
    expect(dialog().textContent).toContain("This account may already be here");
    expect(dialog().textContent).toContain("Codex · Personal has the same address and plan");
    // Two workspaces of one person look the same here, so the person can keep it.
    expect(buttonNamed(dialog(), "Add anyway")).toBeDefined();
    await click(buttonNamed(dialog(), "Don't add"));
    expect(exists()).toBe(false);
  });

  it("finishes when the sign-in worked but the check cannot name the account", async () => {
    await start("Proxy");
    await act(async () => {
      host.fake.completeAuth("codex-3");
      const e = host.fake.entries.find((x) => x.instanceId === "codex-3");
      if (e) e.probe = { ...e.probe, auth: { status: "unknown" } };
      host.fake.run({ type: "refresh_providers", instanceId: "codex-3" });
    });
    await click(buttonNamed(dialog(), "Done"));
    expect(exists()).toBe(true);
    expect(host.sent("goat2.deleteProviderInstance")).toEqual([]);
  });

  it("replays a lost create answer instead of making a second account", async () => {
    vi.spyOn(window, "open").mockReturnValue(null);
    host.render(<Page id="codex" />);
    await click(buttonNamed(document, "Add another account"));
    await type(dialog().querySelector("input"), "Side");
    host.loseAnswer("goat2.setProviderInstance");
    await submit();
    await vi.waitFor(() => expect(dialog().textContent).toContain("Sign in to Side"));
    await click(buttonNamed(dialog(), "Don't add"));
    expect(exists()).toBe(false);
    expect(host.sent("goat2.setProviderInstance")).toHaveLength(2);
    expect(host.sent("goat2.setProviderInstance")[0]).toEqual(host.sent("goat2.setProviderInstance")[1]);
  });

  it("keeps an unanswered request and retries the same id and key on the next click", async () => {
    vi.spyOn(window, "open").mockReturnValue(null);
    host.loseRequest("goat2.setProviderInstance", Promise.resolve());
    host.render(<Page id="codex" />);
    await click(buttonNamed(document, "Add another account"));
    await type(dialog().querySelector("input"), "Side");
    await submit();
    await vi.waitFor(() => expect(dialog().textContent).toContain("The host did not answer."));
    expect(host.sent("goat2.setProviderInstance")).toHaveLength(2);
    host.reset("goat2.setProviderInstance");
    await submit();
    await vi.waitFor(() => expect(dialog().textContent).toContain("Sign in to Side"));
    expect(host.sent("goat2.setProviderInstance")[2]).toEqual(host.sent("goat2.setProviderInstance")[0]);
    await click(buttonNamed(dialog(), "Don't add"));
  });

  it("uses a different id and request when the name changes after an unknown outcome", async () => {
    vi.spyOn(window, "open").mockReturnValue(null);
    host.loseRequest("goat2.setProviderInstance", Promise.resolve());
    host.render(<Page id="codex" />);
    await click(buttonNamed(document, "Add another account"));
    await type(dialog().querySelector("input"), "Side");
    await submit();
    await vi.waitFor(() => expect(dialog().textContent).toContain("The host did not answer."));
    host.reset("goat2.setProviderInstance");
    await type(dialog().querySelector("input"), "Work 2");
    await submit();
    await vi.waitFor(() => expect(dialog().textContent).toContain("Sign in to Work 2"));
    const [first, , next] = host.sent("goat2.setProviderInstance");
    expect(first?.instanceId).toBe("codex-3");
    expect(next?.instanceId).toBe("codex-4");
    expect(next?.clientRequestId).not.toBe(first?.clientRequestId);
    await click(buttonNamed(dialog(), "Don't add"));
    holdAccountId(null, "codex-3")(); // Release the deliberately unresolved test request.
  });

  it("skips an id created in another window without overwriting or adopting it", async () => {
    vi.spyOn(window, "open").mockReturnValue(null);
    let answer = () => {};
    host.gate("goat2.setProviderInstance", new Promise<void>((resolve) => { answer = resolve; }));
    host.render(<Page id="codex" />);
    await click(buttonNamed(document, "Add another account"));
    await type(dialog().querySelector("input"), "Side");
    await submit();
    host.loseAnswer("goat2.setProviderInstance");
    await act(async () => { host.fake.run({ type: "set_provider_instance", instanceId: "codex-3", driver: "codex", enabled: true, displayName: "Other" }); answer(); });
    await vi.waitFor(() => expect(host.sent("goat2.setProviderInstance")).toHaveLength(3));
    expect(host.fake.entries.find((e) => e.instanceId === "codex-3")?.displayName).toBe("Other");
    expect(host.fake.entries.find((e) => e.instanceId === "codex-4")?.displayName).toBe("Side");
    expect(host.sent("goat2.setProviderInstance")[0]).toEqual(host.sent("goat2.setProviderInstance")[1]);
    expect(host.sent("goat2.setProviderInstance")[0]?.clientRequestId).not.toBe(host.sent("goat2.setProviderInstance")[2]?.clientRequestId);
  });

  it("does not delete another window's account when closed before a create is refused", async () => {
    let answer = () => {};
    host.gate("goat2.setProviderInstance", new Promise<void>((resolve) => { answer = resolve; }));
    host.render(<Page id="codex" />);
    await click(buttonNamed(document, "Add another account"));
    await type(dialog().querySelector("input"), "Side");
    await submit();
    await click(buttonNamed(dialog(), "Cancel"));
    host.loseAnswer("goat2.setProviderInstance");
    await act(async () => { host.fake.run({ type: "set_provider_instance", instanceId: "codex-3", driver: "codex", enabled: true, displayName: "Other" }); answer(); });
    await vi.waitFor(() => expect(host.sent("goat2.setProviderInstance")).toHaveLength(2));
    expect(host.sent("goat2.setProviderInstance")[0]).toEqual(host.sent("goat2.setProviderInstance")[1]);
    expect(host.fake.entries.find((e) => e.instanceId === "codex-3")?.displayName).toBe("Other");
    expect(host.sent("goat2.deleteProviderInstance")).toEqual([]);
  });

  it("lets the person leave after the host refuses to remove the unfinished account", async () => {
    await start("Side");
    host.refuse.set("goat2.deleteProviderInstance", "The host is busy.");
    await click(buttonNamed(dialog(), "Don't add"));
    expect(dialog().textContent).toContain("The host is busy.");
    await click(buttonNamed(dialog(), "Close"));
    await vi.waitFor(() => expect($('[data-add-account]')).toBeNull());
  });
});

describe("rate-limit recovery", () => {
  const LIMIT = { label: "Usage limit reached", detail: "Resets at 3:00." };

  it("moves only this thread to the next account with room, and Wait puts the bar away", async () => {
    const onChange = vi.fn();
    const onDefer = vi.fn();
    const other = vi.fn();
    host.render(<ThreadRateLimitRecovery {...LIMIT} selection={{ instanceId: "codex", model: "gpt-6.1-sol" }} entries={host.fake.entries} machine={null} running={false} onDefer={onDefer} onChange={onChange} onOtherProvider={other} />);
    await click(buttonNamed(document, "Choose another model"));
    expect(other).toHaveBeenCalledTimes(1);
    await click(buttonNamed(document, "Use Work in this thread"));
    expect(onChange).toHaveBeenCalledExactlyOnceWith({ instanceId: "codex-2", model: "gpt-6.1-sol" });
    expect(onDefer).not.toHaveBeenCalled();
    expect(host.updateSettings).not.toHaveBeenCalled();
    // The limit belonged to the account the thread left: the bar never offers the way back to it.
    expect($("[data-rate-limit-recovery]")).toBeNull();
  });

  it("goes away on Wait, and comes back for another limit", async () => {
    const bar = (detail: string) => host.render(<ThreadRateLimitRecovery label="Limit" detail={detail} selection={{ instanceId: "codex", model: "gpt-6.1-sol" }} entries={host.fake.entries} machine={null} running={false} onDefer={vi.fn()} onChange={vi.fn()} onOtherProvider={vi.fn()} />);
    bar("first");
    await click(buttonNamed(document, "Wait for the reset"));
    expect($("[data-rate-limit-recovery]")).toBeNull();
    bar("second");
    expect($("[data-rate-limit-recovery]")).not.toBeNull();
  });

  it("never interrupts a running turn: the switch waits in the composer until the turn ends", async () => {
    const onChange = vi.fn();
    const PERSONAL = { instanceId: "codex", model: "gpt-6.1-sol" };
    function Thread({ running }: { running: boolean }) {
      const [wanted, setWanted] = useState<Selection | null>(null);
      return (
        <>
          <ThreadRateLimitRecovery {...LIMIT} selection={PERSONAL} entries={host.fake.entries} machine={null} running={running} onDefer={setWanted} onChange={onChange} onOtherProvider={vi.fn()} />
          <ModelChip selection={PERSONAL} onChange={onChange} label="Thread" switchingStopsTurn={running} deferRequest={wanted} />
        </>
      );
    }
    host.render(<Thread running />);
    await click(buttonNamed(document, "Use Work in this thread"));
    expect(onChange).not.toHaveBeenCalled();
    expect($("[data-deferred-switch-notice]")?.textContent).toContain("Work");
    host.render(<Thread running={false} />);
    expect(onChange).toHaveBeenCalledExactlyOnceWith({ instanceId: "codex-2", model: "gpt-6.1-sol" });
  });

  it("offers no switch while the thread's model is locked", () => {
    host.render(<ThreadRateLimitRecovery {...LIMIT} selection={{ instanceId: "codex", model: "gpt-6.1-sol" }} entries={host.fake.entries} machine={null} running onDefer={vi.fn()} onChange={null} onOtherProvider={vi.fn()} />);
    expect([...document.querySelectorAll<HTMLElement>("[data-limit-choice]")].map((b) => b.dataset.limitChoice)).toEqual(["wait"]);
  });

  it("offers a paid way only when there is one, and says when no other account can take over", () => {
    host.render(<RateLimitRecoveryBar {...LIMIT} nextAccount="none" onOtherProvider={null} onWait={vi.fn()} />);
    expect([...document.querySelectorAll<HTMLElement>("[data-limit-choice]")].map((b) => b.dataset.limitChoice)).toEqual(["account", "wait"]);
    expect($('[data-limit-choice="account"]')?.getAttribute("aria-disabled")).toBe("true");
    host.render(<RateLimitRecoveryBar {...LIMIT} nextAccount={null} onOtherProvider={vi.fn()} paid={{ kind: "reset-credit", onUse: vi.fn() }} onWait={vi.fn()} />);
    expect([...document.querySelectorAll<HTMLElement>("[data-limit-choice]")].map((b) => b.dataset.limitChoice)).toEqual(["provider", "reset-credit", "wait"]);
  });
});
