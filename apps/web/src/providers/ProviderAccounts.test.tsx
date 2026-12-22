// @vitest-environment jsdom
// Settings > Providers with several accounts: the cards' one-click actions, signing one account out, and adding one.
import { act, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AccountPolicyRows } from "./AccountPolicyRows.tsx";
import { accountsTestHost, buttonNamed, click, type } from "./__tests__/accountsTestHost.tsx";
import { useProviderEntries } from "./context.tsx";
import type { Selection } from "./defaultSelection.ts";
import { ModelChip } from "./ModelChip.tsx";
import { ProviderDetail } from "./ProviderDetail.tsx";
import { useProviderOrder } from "./providerOrder.ts";
import { RateLimitRecoveryBar, ThreadRateLimitRecovery } from "./RateLimitRecoveryBar.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: ReturnType<typeof accountsTestHost>;
const spies = { onKeptOff: vi.fn(), onRemoved: vi.fn(), onDeleted: vi.fn(), onSelect: vi.fn() };
function Page({ id }: { id: string }) {
  const entry = useProviderEntries()?.find((e) => e.instanceId === id);
  const providerOrder = useProviderOrder({ scoped: true });
  return entry ? <ProviderDetail entry={entry} now={Date.parse("2026-12-23T00:00:00.000Z")} providerOrder={providerOrder} {...spies} /> : null;
}
beforeEach(() => { host = accountsTestHost(); for (const s of Object.values(spies)) s.mockClear(); });
afterEach(() => { host.unmount(); vi.restoreAllMocks(); });

const $ = (selector: string) => document.querySelector<HTMLElement>(selector);
const card = (id: string) => { const c = $('[data-account-card="' + id + '"]'); if (!c) throw new Error("no card " + id); return c; };
const cardIds = () => [...document.querySelectorAll<HTMLElement>("[data-account-card]")].map((c) => c.dataset.accountCard);
const dialog = () => { const d = $('[role="dialog"], [role="alertdialog"]'); if (!d) throw new Error("no dialog"); return d; };
const submit = async () => { await act(async () => { dialog().querySelector("form")?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); }); };

describe("account cards", () => {
  it("lists a provider's accounts only when it has more than one", () => {
    host.render(<Page id="codex" />);
    expect(cardIds()).toEqual(["codex", "codex-2"]);
    expect(card("codex").textContent).toContain("Default");
    host.render(<Page id="cursor" />);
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
    await act(async () => { answer(); await Promise.resolve(); });
    await vi.waitFor(() => expect(host.sent("goat2.deleteProviderInstance")).toEqual([{ instanceId: "codex-3" }]));
    expect(exists()).toBe(false);
    expect(host.sent("providerAuth.start")).toEqual([]);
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
    expect(host.sent("goat2.deleteProviderInstance")).toEqual([]);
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

  it("takes over an account whose create answer was lost instead of making a second one", async () => {
    vi.spyOn(window, "open").mockReturnValue(null);
    host.render(<Page id="codex" />);
    await click(buttonNamed(document, "Add another account"));
    await type(dialog().querySelector("input"), "Side");
    host.loseAnswer("goat2.setProviderInstance");
    await submit();
    await vi.waitFor(() => expect(dialog().textContent).toContain("Sign in to Side"));
    await click(buttonNamed(dialog(), "Don't add"));
    expect(exists()).toBe(false);
    expect(host.sent("goat2.setProviderInstance")).toHaveLength(1);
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

describe("account policy rows", () => {
  it("shows a row only for a setting the host states", () => {
    host.render(<AccountPolicyRows driver="codex" policy={{}} onChange={vi.fn()} />);
    expect(document.querySelectorAll("[data-account-policy-row]")).toHaveLength(0);
    host.render(<AccountPolicyRows driver="cursor" policy={{ codexAllowExtraCredits: false, claudeOAuthUsageChecks: false }} onChange={vi.fn()} />);
    expect(document.querySelectorAll("[data-account-policy-row]")).toHaveLength(0);
  });

  it("saves each choice in one click; passive only is the opposite of the host's usage checks", async () => {
    const onChange = vi.fn();
    host.render(<AccountPolicyRows driver="claudeAgent" policy={{ automaticAccountSwitching: false, excludeApiKeysFromAutoSwitch: true, claudeOAuthUsageChecks: false, runningSessionSwitchPolicy: "ask" }} onChange={onChange} />);
    const toggle = (name: string) => { const s = [...document.querySelectorAll<HTMLButtonElement>('[role="switch"]')].find((b) => b.getAttribute("aria-label") === name); if (!s) throw new Error(name); return s; };
    expect(toggle("Leave out API key accounts").disabled).toBe(true);
    expect(toggle("Read limits only from normal use").getAttribute("aria-checked")).toBe("true");
    await click(toggle("Switch to the next account at a limit"));
    await click(toggle("Read limits only from normal use"));
    expect(onChange.mock.calls).toEqual([[{ automaticAccountSwitching: true }], [{ claudeOAuthUsageChecks: true }]]);
    expect([...document.querySelectorAll("option")].map((o) => o.value)).toEqual(["ask", "restart", "keep"]);
  });
});

describe("rate-limit recovery", () => {
  const LIMIT = { label: "Usage limit reached", detail: "Resets at 3:00." };

  it("moves only this thread to the next account with room, and Wait puts the bar away", async () => {
    const onChange = vi.fn();
    const onDefer = vi.fn();
    const other = vi.fn();
    host.render(<ThreadRateLimitRecovery {...LIMIT} selection={{ instanceId: "codex", model: "gpt-6.1-sol" }} entries={host.fake.entries} remote={false} running={false} onDefer={onDefer} onChange={onChange} onOtherProvider={other} />);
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
    const bar = (detail: string) => host.render(<ThreadRateLimitRecovery label="Limit" detail={detail} selection={{ instanceId: "codex", model: "gpt-6.1-sol" }} entries={host.fake.entries} remote={false} running={false} onDefer={vi.fn()} onChange={vi.fn()} onOtherProvider={vi.fn()} />);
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
          <ThreadRateLimitRecovery {...LIMIT} selection={PERSONAL} entries={host.fake.entries} remote={false} running={running} onDefer={setWanted} onChange={onChange} onOtherProvider={vi.fn()} />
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
    host.render(<ThreadRateLimitRecovery {...LIMIT} selection={{ instanceId: "codex", model: "gpt-6.1-sol" }} entries={host.fake.entries} remote={false} running onDefer={vi.fn()} onChange={null} onOtherProvider={vi.fn()} />);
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
