// @vitest-environment jsdom
// Several accounts on a host that keeps the account settings itself (host_status.multiAccountSettings): every edit goes out
// alone, shows at once and goes back when it is refused; the rules, an account's health and a refused sign-in show.
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HostSettings, MachineRef } from "@goat2/contracts-rs";
import { DEFAULT_HOST_SETTINGS } from "../settings/scopedHostSettings.ts";
import { accountsTestHost, buttonNamed, click, type } from "./__tests__/accountsTestHost.tsx";
import { accountsOf, heldBack } from "./accounts.ts";
import { onDefaultAccount } from "./newChatAccount.ts";
import { moveEdits, nextOpenAccount } from "./accountChanges.ts";
import { readAccountSettings } from "./accountView.ts";
import { useProviderEntries } from "./context.tsx";
import { NO_HOST_ACCOUNTS, hostAccountsReducer, shownAccountSettings } from "./hostAccounts.ts";
import { ModelPicker } from "./ModelPickerPanel.tsx";
import { ProviderDetail } from "./ProviderDetail.tsx";
import { useProviderOrder } from "./providerOrder.ts";
import { ThreadRateLimitRecovery } from "./RateLimitRecoveryBar.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = Date.parse("2026-12-23T00:00:00.000Z");
let host: ReturnType<typeof accountsTestHost>;
const spies = { onKeptOff: vi.fn(), onRemoved: vi.fn(), onDeleted: vi.fn(), onSelect: vi.fn() };
function Page({ id }: { id: string }) {
  const entry = useProviderEntries()?.find((e) => e.instanceId === id);
  const providerOrder = useProviderOrder({ scoped: true });
  return entry ? <ProviderDetail entry={entry} now={NOW} providerOrder={providerOrder} {...spies} /> : null;
}
beforeEach(() => { host = accountsTestHost(undefined, { keepsAccounts: true }); for (const s of Object.values(spies)) s.mockClear(); });
afterEach(() => { host.unmount(); vi.restoreAllMocks(); });

const $ = (selector: string) => document.querySelector<HTMLElement>(selector);
const card = (id: string) => { const c = $('[data-account-card="' + id + '"]'); if (!c) throw new Error("no card " + id); return c; };
const cardIds = () => [...document.querySelectorAll<HTMLElement>("[data-account-card]")].map((c) => c.dataset.accountCard);
const move = (id: string, way: "up" | "down") => card(id).querySelector<HTMLButtonElement>('[data-account-move="' + way + '"]');
const edits = () => host.patches.map((p) => p.edit);
const dialog = () => { const x = $('[role="dialog"]'); if (!x) throw new Error("no dialog"); return x; };
const addThird = () => act(async () => { host.fake.run({ type: "set_provider_instance", instanceId: "codex-3", driver: "codex", enabled: true, displayName: "Third" }); });

describe("account edits", () => {
  it("shows a masked address only once when the automatic name includes a slot suffix", () => {
    const list = host.fake.list.bind(host.fake);
    vi.spyOn(host.fake, "list").mockImplementation(() => list().map((entry) => {
      if (entry.instanceId !== "codex-2") return entry;
      const { displayName: _name, ...rest } = entry;
      return { ...rest, accountName: "y•••@example.com (codex-2)" };
    }));
    host.render(<Page id="codex" />);
    expect(card("codex-2").textContent?.split("y•••@example.com")).toHaveLength(2);
  });
  it("does not repeat the automatic address when the probe has no email", () => {
    const list = host.fake.list.bind(host.fake);
    vi.spyOn(host.fake, "list").mockImplementation(() => list().map((entry) => {
      if (entry.instanceId !== "codex-2") return entry;
      const { displayName: _name, ...rest } = entry;
      const { email: _email, ...auth } = entry.probe.auth;
      return { ...rest, accountName: "y•••@example.com", probe: { ...entry.probe, auth } };
    }));
    host.render(<Page id="codex" />);
    expect(card("codex-2").textContent?.split("y•••@example.com")).toHaveLength(2);
  });
  it("sends the default alone and shows it at once", async () => {
    host.gate("patch_provider_accounts", new Promise(() => {}));
    host.render(<Page id="codex" />);
    await click(card("codex-2").querySelector("[data-account-set-default]"));
    expect(cardIds()).toEqual(["codex-2", "codex"]);
    expect(host.patches).toEqual([{ driver: "codex", edit: { kind: "set_default", instanceId: "codex-2" } }]);
    expect(host.updateSettings).not.toHaveBeenCalled();
  });

  it("takes a refused edit back and shows why", async () => {
    host.patchRefusal.current = { reason: "account_paused", message: "codex-2 is paused." };
    host.render(<Page id="codex" />);
    await click(card("codex-2").querySelector("[data-account-set-default]"));
    expect(cardIds()).toEqual(["codex", "codex-2"]);
    expect($('[role="alert"]')?.textContent).toContain("codex-2 is paused.");
  });

  it("pauses without turning the account off, so it stays signed in", async () => {
    host.render(<Page id="codex" />);
    await click(buttonNamed(card("codex-2"), "Pause Work"));
    expect(edits()).toEqual([{ kind: "set_paused", instanceId: "codex-2", paused: true }]);
    expect(host.sent("goat2.setProviderInstance")).toEqual([]);
    expect(host.fake.entries.find((e) => e.instanceId === "codex-2")).toMatchObject({ enabled: true, probe: { auth: { status: "authenticated" } } });
    expect(card("codex-2").textContent).toContain("Paused");
    expect(card("codex-2").querySelector("[data-account-set-default]")).toBeNull();
    await click(buttonNamed(card("codex-2"), "Resume Work"));
    expect(card("codex-2").textContent).not.toContain("Paused");
  });

  it("resumes an account that is off and paused with one click", async () => {
    host.render(<Page id="codex" />);
    await click(buttonNamed(card("codex-2"), "Pause Work"));
    await act(async () => { host.fake.run({ type: "set_provider_instance", instanceId: "codex-2", driver: "codex", enabled: false, displayName: "Work" }); });
    await click(buttonNamed(card("codex-2"), "Resume Work"));
    expect(host.fake.entries.find((e) => e.instanceId === "codex-2")?.enabled).toBe(true);
    expect(edits().at(-1)).toEqual({ kind: "set_paused", instanceId: "codex-2", paused: false });
    expect(card("codex-2").textContent).not.toContain("Paused");
  });

  it("sends only the name when renaming", async () => {
    host.render(<Page id="codex" />);
    await click(buttonNamed(card("codex-2"), "Rename Work"));
    await type(card("codex-2").querySelector("input"), "Office");
    await act(async () => { card("codex-2").querySelector("form")?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
    expect(edits()).toEqual([{ kind: "set_display_name", instanceId: "codex-2", displayName: "Office" }]);
    expect(host.sent("goat2.setProviderInstance")).toEqual([]);
    expect(card("codex-2").textContent).toContain("Office");
  });

  it("clears a typed name and shows the automatic name without putting it in the field", async () => {
    host.render(<Page id="codex" />);
    await click(buttonNamed(card("codex-2"), "Rename Work"));
    const input = card("codex-2").querySelector<HTMLInputElement>("input")!;
    expect(input.value).toBe("Work");
    expect(input.placeholder).toContain("y•••@example.com");
    await type(input, "");
    await act(async () => { card("codex-2").querySelector("form")?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
    expect(edits()).toEqual([{ kind: "set_display_name", instanceId: "codex-2", displayName: "" }]);
    expect(card("codex-2").textContent).toContain("y•••@example.com");
  });

  it("moves accounts among themselves, and into the first place by changing the default", async () => {
    await addThird();
    host.render(<Page id="codex" />);
    expect(move("codex", "up")?.disabled).toBe(true);
    await click(move("codex-3", "up"));
    expect(cardIds()).toEqual(["codex", "codex-3", "codex-2"]);
    expect(edits()).toEqual([{ kind: "set_order", instanceIds: ["codex", "codex-3", "codex-2"] }]);
    await click(move("codex-2", "up"));
    await click(move("codex-2", "up"));
    expect(cardIds()).toEqual(["codex-2", "codex", "codex-3"]);
    expect(edits().slice(-2)).toEqual([{ kind: "set_default", instanceId: "codex-2" }, { kind: "set_order", instanceIds: ["codex-2", "codex", "codex-3"] }]);
  });

  it("can end the pause of an account that became the only one", async () => {
    host.render(<Page id="codex" />);
    await click(buttonNamed(card("codex"), "Pause Personal"));
    await act(async () => { host.fake.entries.splice(host.fake.entries.findIndex((e) => e.instanceId === "codex-2"), 1); host.fake.run({ type: "refresh_providers" }); });
    expect($("[data-provider-state]")?.textContent).toMatch(/^Paused/);
    await click(buttonNamed(card("codex"), "Resume Personal"));
    expect(edits().at(-1)).toEqual({ kind: "set_paused", instanceId: "codex", paused: false });
    expect(cardIds()).toEqual([]);
    expect(document.activeElement).toBe($("h1"));
    expect($("[data-provider-state]")?.textContent).toMatch(/^Ready/);
  });

  it("keeps the focus on the account a click moved", async () => {
    await addThird();
    host.render(<Page id="codex" />);
    move("codex-3", "up")?.focus();
    await click(move("codex-3", "up"));
    expect(document.activeElement).toBe(move("codex-3", "up"));
    await click(move("codex-3", "up"));
    expect(cardIds()[0]).toBe("codex-3");
    expect(document.activeElement).toBe(move("codex-3", "down"));
    await click(card("codex").querySelector("[data-account-set-default]"));
    expect(card("codex").contains(document.activeElement)).toBe(true);
  });

  it("sends a repeated edit as a new request, never with the key of an unanswered one", async () => {
    host.render(<Page id="codex" />);
    host.patchRefusal.current = { reason: "no_answer", message: "No answer." };
    await click(card("codex-2").querySelector("[data-account-set-default]"));
    host.patchRefusal.current = null;
    await click(card("codex-2").querySelector("[data-account-set-default]"));
    expect(host.command.mock.calls.map((c) => c.length)).toEqual([1, 1]);
    expect(cardIds()).toEqual(["codex-2", "codex"]);
  });

  it("falls back to the older way when the machine answers that it is too old", async () => {
    host.patchRefusal.current = { reason: "remote_outdated", message: "Studio runs an older GOAT 2." };
    host.render(<Page id="codex" />);
    expect($("[data-account-policy]")).not.toBeNull();
    await click(card("codex-2").querySelector("[data-account-set-default]"));
    expect($('[role="alert"]')?.textContent).toContain("older GOAT 2");
    expect($("[data-account-policy]")).toBeNull();
    await click(card("codex-2").querySelector("[data-account-set-default]"));
    expect(host.updateSettings).toHaveBeenCalledExactlyOnceWith({ providerOrder: expect.arrayContaining(["codex-2", "codex"]) });
  });
});

describe("account rules", () => {
  const toggle = (name: string) => { const s = [...document.querySelectorAll<HTMLButtonElement>('[role="switch"]')].find((b) => b.getAttribute("aria-label") === name); if (!s) throw new Error(name); return s; };
  const rows = () => document.querySelectorAll("[data-account-policy-row]").length;

  it("shows none on a host without them", () => {
    host.unmount();
    host = accountsTestHost();
    host.render(<Page id="codex" />);
    expect(rows()).toBe(0);
  });

  it("starts at the host's defaults and saves each with one click", async () => {
    host.render(<Page id="codex" />);
    expect(rows()).toBe(4);
    // The host leaves automatic switching out of its settings while it is on.
    expect(toggle("Switch to the next account at a limit").getAttribute("aria-checked")).toBe("true");
    expect($("[data-account-policy]")?.textContent).toContain("On by default.");
    expect($("[data-account-policy]")?.textContent).toContain("terms may not allow");
    expect(toggle("Leave out API key accounts").getAttribute("aria-checked")).toBe("true");
    expect(document.querySelector<HTMLSelectElement>("[data-account-policy] select")?.value).toBe("restart");
    await click(toggle("Switch to the next account at a limit"));
    await click(toggle("Leave out API key accounts"));
    await click(toggle("Allow Codex extra credits"));
    expect(host.updateSettings.mock.calls).toEqual([[{ automaticAccountSwitching: false }], [{ excludeApiKeysFromAutoSwitch: false }], [{ codexAllowExtraCredits: true }]]);
    expect(toggle("Allow Codex extra credits").getAttribute("aria-checked")).toBe("true");
    expect(toggle("Switch to the next account at a limit").getAttribute("aria-checked")).toBe("false");
  });

  it("takes a refused rule back", async () => {
    host.updateSettings.mockResolvedValue({ ok: false, error: { message: "Not saved." } } as never);
    host.render(<Page id="codex" />);
    await click(toggle("Switch to the next account at a limit"));
    expect(toggle("Switch to the next account at a limit").getAttribute("aria-checked")).toBe("true");
    expect($('[role="alert"]')?.textContent).toContain("Not saved.");
  });

  it("shows automatic switching off once a person turned it off, and turns it on again", async () => {
    await host.updateSettings({ automaticAccountSwitching: false });
    host.updateSettings.mockClear();
    host.render(<Page id="codex" />);
    expect(toggle("Switch to the next account at a limit").getAttribute("aria-checked")).toBe("false");
    await click(toggle("Switch to the next account at a limit"));
    expect(host.updateSettings).toHaveBeenCalledExactlyOnceWith({ automaticAccountSwitching: true });
    expect(toggle("Switch to the next account at a limit").getAttribute("aria-checked")).toBe("true");
  });

  it("takes a refused spending rule back", async () => {
    host.updateSettings.mockResolvedValue({ ok: false, error: { message: "Not saved." } } as never);
    host.render(<Page id="codex" />);
    await click(toggle("Allow Codex extra credits"));
    expect(toggle("Allow Codex extra credits").getAttribute("aria-checked")).toBe("false");
    expect($('[role="alert"]')?.textContent).toContain("Not saved.");
  });

  it("asks a single Codex account only about its own credits, and has no switch for Claude usage checks", async () => {
    await act(async () => { host.fake.entries.splice(host.fake.entries.findIndex((e) => e.instanceId === "codex-2"), 1); host.fake.run({ type: "refresh_providers" }); });
    host.render(<Page id="codex" />);
    expect(rows()).toBe(1);
    host.render(<Page id="opencode" />);
    expect(rows()).toBe(0);
    await act(async () => { host.fake.run({ type: "set_provider_instance", instanceId: "claudeAgent-2", driver: "claudeAgent", enabled: true, displayName: "Team" }); });
    host.render(<Page id="claudeAgent" />);
    expect([...document.querySelectorAll("[data-account-policy-row] [role=switch]")].map((b) => b.getAttribute("aria-label"))).toEqual(["Switch to the next account at a limit", "Leave out API key accounts"]);
  });
});

describe("account health", () => {
  it("says why an account cannot work, until when, and where to appeal", async () => {
    const opened = vi.spyOn(window, "open").mockReturnValue(null);
    host.render(<Page id="codex" />);
    await act(async () => { host.fake.setHealth("codex-2", { status: "cooldown", closedReason: "quota_exhausted", cooldownUntil: "2026-12-23T02:00:00.000Z" }); });
    expect(card("codex-2").textContent).toContain("At its limit");
    expect(card("codex-2").textContent).toContain("This account's limit is used up. Resets in 2h");
    await act(async () => { host.fake.setHealth("codex-2", { status: "closed", closedReason: "account_deactivated", appealUrl: "https://help.openai.com/appeal" }); });
    expect(card("codex-2").textContent).toContain("Unavailable");
    await click(buttonNamed(card("codex-2"), "Appeal"));
    expect(opened.mock.calls[0]?.[0]).toBe("https://help.openai.com/appeal");
    await act(async () => { host.fake.setHealth("codex-2", { status: "closed", closedReason: "a_new_reason", diagnosticReason: "The host says so." }); });
    expect(card("codex-2").textContent).toContain("The host says so.");
  });

  it("names paid credits, one model family's limit and a repeated account", async () => {
    host.render(<Page id="codex" />);
    await act(async () => { host.fake.setHealth("codex-2", { status: "credits_active" }); });
    expect(card("codex-2").textContent).toContain("This account is spending extra credits.");
    await act(async () => { host.fake.setHealth("codex-2", { status: "open", cooldownBucket: "seven_day_opus", cooldownUntil: "2026-12-24T00:00:00.000Z" }); });
    expect(card("codex-2").textContent).toContain("Opus models are at their limit.");
    await act(async () => { host.fake.setHealth("codex-2", { status: "open", duplicateOfInstanceId: "codex" }); });
    expect(card("codex-2").textContent).toContain("Signed in to the same account as Personal.");
  });

  it("counts a limit whose stated end has passed as over", () => {
    const e = host.fake.entries[1];
    if (!e) throw new Error("no entry");
    const limited = { ...e, accountHealth: { status: "cooldown", closedReason: "rate_limited", cooldownUntil: "2026-12-23T00:00:00.000Z" } };
    expect(heldBack(limited, NOW - 1)).toBe(true);
    expect(heldBack(limited, NOW)).toBe(false);
  });
});

describe("model picker", () => {
  const SELECTION = { instanceId: "codex", model: "gpt-6.1-sol" };
  const picker = (machine: MachineRef | null = null) => {
    const onPick = vi.fn();
    host.render(<ModelPicker entries={host.fake.entries.map((e) => ({ ...e }))} selection={SELECTION} width={420} accountScope="thread" onPick={onPick} onClose={vi.fn()} machine={machine} />);
    return onPick;
  };

  it("sets the default with one edit, and another machine's on that machine", async () => {
    const studio = { nodeId: "studio-node", name: "Studio" };
    const onPick = picker(studio);
    await click($("[data-account-pill]"));
    await click($('[data-account-menu-row="codex-2"] [data-account-set-default]'));
    expect(host.patches).toEqual([{ driver: "codex", edit: { kind: "set_default", instanceId: "codex-2" }, machine: studio }]);
    expect(host.updateSettings).not.toHaveBeenCalled();
    expect(onPick).not.toHaveBeenCalled();
    expect($("[data-account-override-bar]")?.textContent).toContain("Personal");
  });

  it("keeps the focus in the picker when a click takes its own button away", async () => {
    picker();
    await click($("[data-account-pill]"));
    await click($('[data-account-menu-row="codex-2"] [data-account-set-default]'));
    expect(document.activeElement).toBe($('[data-choice-row="codex-2"]'));
    await click($("[data-account-pill]"));
    await click($("[data-account-save-default]"));
    expect($("[data-account-override-bar]")).toBeNull();
    expect(document.activeElement).toBe($("[data-account-pill]"));
  });

  it("cannot pick a paused account, and says what keeps the others from working", async () => {
    await addThird();
    host.fake.setHealth("codex-3", { status: "closed", closedReason: "needs_reauth" });
    host.render(<Page id="codex" />);
    await click(buttonNamed(card("codex-2"), "Pause Work"));
    picker();
    await click($("[data-account-pill]"));
    const row = (id: string) => $('[data-account-menu-row="' + id + '"] [role="menuitemradio"]') as HTMLButtonElement;
    expect(row("codex-2").disabled).toBe(true);
    expect(row("codex-2").textContent).toContain("Paused");
    expect($('[data-account-menu-row="codex-2"] [data-account-set-default]')).toBeNull();
    expect(row("codex-3").textContent).toContain("Needs sign-in");
    // The host refuses new work that names an account whose sign-in the provider closed.
    expect(row("codex-3").disabled).toBe(true);
  });
});

describe("threads that are already running", () => {
  const ask = vi.fn<(message: string) => boolean>();
  const setDefault = async () => { await click(card("codex-2").querySelector("[data-account-set-default]")); };
  beforeEach(() => { ask.mockReset(); vi.stubGlobal("confirm", ask); host.working.current = ["codex", "codex", "codex-2"]; });
  afterEach(() => { vi.unstubAllGlobals(); });

  it("reads a policy nobody chose as moving them, and keeps every saved choice", () => {
    const read = (policy?: "ask" | "restart" | "keep") => readAccountSettings({ ...DEFAULT_HOST_SETTINGS, ...(policy ? { runningSessionSwitchPolicy: policy } : {}) }).policy.runningSessionSwitchPolicy;
    expect([read(), read("ask"), read("restart"), read("keep")]).toEqual(["restart", "ask", "restart", "keep"]);
  });

  it("does not ask while they move by themselves or stay", async () => {
    host.render(<Page id="codex" />);
    await setDefault();
    await act(async () => { await host.updateSettings({ runningSessionSwitchPolicy: "keep" }); });
    await click(card("codex").querySelector("[data-account-set-default]"));
    expect(ask).not.toHaveBeenCalled();
    expect(edits().map((e) => e.kind)).toEqual(["set_default", "set_default"]);
  });

  it("asks each time when the person wants that, and moves them only on a yes", async () => {
    await act(async () => { await host.updateSettings({ runningSessionSwitchPolicy: "ask" }); });
    host.render(<Page id="codex" />);
    ask.mockReturnValueOnce(false);
    await setDefault();
    expect(ask).toHaveBeenCalledTimes(1);
    expect(ask.mock.calls[0]?.[0]).toContain("2");
    expect(edits()).toEqual([{ kind: "set_default", instanceId: "codex-2" }]);
    ask.mockReturnValueOnce(true);
    await click(card("codex").querySelector("[data-account-set-default]"));
    expect(edits().slice(1)).toEqual([{ kind: "set_default", instanceId: "codex" }, { kind: "move_threads", instanceId: "codex" }]);
  });

  it("does not ask when no thread uses another account", async () => {
    host.working.current = ["codex-2"];
    await act(async () => { await host.updateSettings({ runningSessionSwitchPolicy: "ask" }); });
    host.render(<Page id="codex" />);
    await setDefault();
    expect(ask).not.toHaveBeenCalled();
  });
});

describe("rate-limit bar", () => {
  it("moves every thread the same limit stopped, and says why when the host refuses", async () => {
    const stopped = (id: string, more: object = {}) => ({ id, needsYou: { kind: "usage_limit", summary: "Limit" }, engine: { providerInstanceId: "codex" }, ...more });
    host.cards.current = Object.fromEntries([
      stopped("a"), stopped("b"), stopped("archived", { archivedAt: "2026-12-23T00:00:00Z" }), stopped("running", { activeRunId: "run" }),
      stopped("elsewhere", { machine: { nodeId: "n", name: "N" } }), stopped("other", { engine: { providerInstanceId: "claudeAgent" } }), stopped("asks", { needsYou: { kind: "approval", summary: "Run it?" } }),
    ].map((c) => [c.id, c]));
    host.render(<ThreadRateLimitRecovery label="Limit" detail="Resets at 3:00." selection={{ instanceId: "codex", model: "gpt-6.1-sol" }} entries={host.fake.entries} machine={null} running={false} onDefer={vi.fn()} onChange={vi.fn()} onOtherProvider={vi.fn()} />);
    host.patchRefusal.current = { reason: "account_closed", message: "Work cannot take threads now." };
    await click($('[data-limit-choice="all"]'));
    expect($("[data-rate-limit-recovery]")?.textContent).toContain("Work cannot take threads now.");
    host.patchRefusal.current = null;
    await click($('[data-limit-choice="all"]'));
    expect(edits().at(-1)).toEqual({ kind: "move_threads", instanceId: "codex-2", threadIds: ["a", "b"] });
    expect($("[data-rate-limit-recovery]")).toBeNull();
  });

  it("moves one stopped thread with its work, and only changes the model of one that is not stopped", async () => {
    const onChange = vi.fn();
    host.cards.current = { a: { id: "a", needsYou: { kind: "usage_limit", summary: "Limit" }, engine: { providerInstanceId: "codex" } } };
    const bar = (threadId: string, detail: string) => host.render(<ThreadRateLimitRecovery label="Limit" detail={detail} threadId={threadId} selection={{ instanceId: "codex", model: "gpt-6.1-sol" }} entries={host.fake.entries} machine={null} running={false} onDefer={vi.fn()} onChange={onChange} onOtherProvider={vi.fn()} />);
    bar("a", "first");
    expect($('[data-limit-choice="all"]')).toBeNull();
    await click($('[data-limit-choice="account"]'));
    expect(edits()).toEqual([{ kind: "move_threads", instanceId: "codex-2", threadIds: ["a"] }]);
    expect(onChange).not.toHaveBeenCalled();
    bar("b", "second");
    await click($('[data-limit-choice="account"]'));
    expect(onChange).toHaveBeenCalledExactlyOnceWith({ instanceId: "codex-2", model: "gpt-6.1-sol" });
  });

  it("offers an API key account as the paid way, never as the next account", async () => {
    const entries = host.fake.entries.map((e) => (e.instanceId === "codex-2" ? { ...e, probe: { ...e.probe, auth: { ...e.probe.auth, type: "apiKey" } } } : e));
    const onChange = vi.fn();
    host.render(<ThreadRateLimitRecovery label="Limit" detail="Resets at 3:00." selection={{ instanceId: "codex", model: "gpt-6.1-sol" }} entries={entries} machine={null} running={false} onDefer={vi.fn()} onChange={onChange} onOtherProvider={vi.fn()} />);
    expect([...document.querySelectorAll<HTMLElement>("[data-limit-choice]")].map((b) => b.dataset.limitChoice)).toEqual(["account", "provider", "paid-api", "wait"]);
    expect($('[data-limit-choice="account"]')?.getAttribute("aria-disabled")).toBe("true");
    await click(buttonNamed(document, "Continue with paid API"));
    expect(onChange).toHaveBeenCalledExactlyOnceWith({ instanceId: "codex-2", model: "gpt-6.1-sol" });
  });
});

describe("a sign-in the host refuses as a repeat", () => {
  const add = async () => {
    vi.spyOn(window, "open").mockReturnValue(null);
    host.render(<Page id="codex" />);
    await click(buttonNamed(document, "Add another account"));
    await type(dialog().querySelector("input"), "Side");
    await act(async () => { dialog().querySelector("form")?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
  };
  const step = () => $("[data-add-account]")?.dataset.addAccount;

  it("names the account that has it and signs in again in the same place with a new link", async () => {
    await add();
    await act(async () => { host.fake.refuseSignIn("codex-3", "codex-2"); });
    expect(step()).toBe("duplicate");
    expect(dialog().textContent).toContain("Work uses the same sign-in");
    expect([...dialog().querySelectorAll("button")].map((b) => b.textContent)).not.toContain("Add anyway");
    const before = host.sent("providerAuth.start").length;
    await click(buttonNamed(dialog(), "Use a different account"));
    expect(step()).toBe("sign-in");
    expect(dialog().textContent).toContain("private window");
    expect(buttonNamed(dialog(), "Copy sign-in link")).toBeDefined();
    expect(host.sent("providerAuth.start").slice(before)).toEqual([expect.objectContaining({ instanceId: "codex-3" })]);
    expect(host.sent("goat2.deleteProviderInstance")).toEqual([]);
    // The next refusal is a new one and shows again; leaving then keeps nothing.
    await act(async () => { host.fake.refuseSignIn("codex-3", "codex"); });
    expect(dialog().textContent).toContain("Personal uses the same sign-in");
    await click(buttonNamed(dialog(), "Don't add"));
    expect(host.fake.entries.some((e) => e.instanceId === "codex-3")).toBe(false);
  });

  it("is not finished while the host still checks the account", async () => {
    await add();
    await act(async () => {
      host.fake.completeAuth("codex-3", "side@example.com");
      const e = host.fake.entries.find((x) => x.instanceId === "codex-3");
      if (e?.authFlow) Object.assign(e, { authFlow: { ...e.authFlow, phase: "verifying" } });
      host.fake.run({ type: "refresh_providers" });
    });
    expect(step()).toBe("sign-in");
    await act(async () => { host.fake.completeAuth("codex-3", "side@example.com"); });
    expect(step()).toBe("ready");
    // A later check of the finished account starts nothing over.
    const starts = host.sent("providerAuth.start").length;
    await act(async () => {
      const e = host.fake.entries.find((x) => x.instanceId === "codex-3");
      if (e) Object.assign(e, { probe: { ...e.probe, status: "warning", auth: { status: "unknown" }, message: "Checking status…" }, authFlow: undefined });
      host.fake.run({ type: "refresh_providers" });
    });
    expect(step()).toBe("ready");
    expect(host.sent("providerAuth.start")).toHaveLength(starts);
  });
});

describe("a finished account that changes while the dialog is open", () => {
  const finish = async () => {
    vi.spyOn(window, "open").mockReturnValue(null);
    host.render(<Page id="codex" />);
    await click(buttonNamed(document, "Add another account"));
    await type(dialog().querySelector("input"), "Side");
    await act(async () => { dialog().querySelector("form")?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
    await act(async () => { host.fake.completeAuth("codex-3", "side@example.com"); });
    expect($("[data-add-account]")?.dataset.addAccount).toBe("ready");
  };

  it("offers the sign-in again after a sign-out, without starting it", async () => {
    await finish();
    const starts = host.sent("providerAuth.start").length;
    await act(async () => { host.fake.run({ type: "provider_auth_logout", instanceId: "codex-3" }); });
    expect($("[data-add-account]")?.dataset.addAccount).toBe("sign-in");
    expect(host.sent("providerAuth.start")).toHaveLength(starts);
    await act(async () => { host.fake.completeAuth("codex-3", "side@example.com"); });
    expect($("[data-add-account]")?.dataset.addAccount).toBe("ready");
  });

  it("goes back to the name after the account was deleted", async () => {
    await finish();
    await act(async () => { host.fake.entries.splice(host.fake.entries.findIndex((e) => e.instanceId === "codex-3"), 1); host.fake.run({ type: "refresh_providers" }); });
    expect($("[data-add-account]")?.dataset.addAccount).toBe("name");
    expect(dialog().querySelector("input")?.value).toBe("Side");
  });
});

describe("account settings state", () => {
  const settings = (patch: Partial<HostSettings> = {}): HostSettings => ({ ...DEFAULT_HOST_SETTINGS, ...patch });
  const edit = (id: number, instanceId: string) => ({ type: "sent" as const, key: "a", id, change: { kind: "accounts" as const, driver: "codex", edits: [{ kind: "set_paused" as const, instanceId, paused: true }] } });

  it("keeps an unanswered change over other frames and forgets it with the machine", () => {
    let s = hostAccountsReducer(NO_HOST_ACCOUNTS, { type: "frame", key: "a", settings: settings() });
    s = hostAccountsReducer(hostAccountsReducer(s, edit(1, "codex")), edit(2, "codex-2"));
    s = hostAccountsReducer(s, { type: "frame", key: "a", settings: settings({ pausedAccounts: { codex: ["codex"] } }) });
    expect(shownAccountSettings(s)?.prefs.paused.codex).toEqual(["codex", "codex-2"]);
    s = hostAccountsReducer(s, { type: "settled", key: "a", id: 2, took: false });
    expect(shownAccountSettings(s)?.prefs.paused.codex).toEqual(["codex"]);
    s = hostAccountsReducer(s, { type: "frame", key: "b", settings: settings() });
    expect(shownAccountSettings(s)?.prefs.paused).toEqual({});
    expect(hostAccountsReducer(s, { type: "settled", key: "a", id: 1, took: true })).toBe(s);
    expect(hostAccountsReducer(s, { type: "frame", key: "b", settings: settings({ goatBotAlerts: "off" }) })).toBe(s);
  });

  it("follows the host's search order, and never makes a paid or paused account the default by moving it", () => {
    const entries = host.fake.entries;
    const first = entries[0];
    if (!first) throw new Error("no entry");
    const view = (accounts: { defaults?: Record<string, string>; order?: Record<string, string[]>; paused?: Record<string, string[]> }) => ({ order: ["codex-2", "codex"], accounts: { defaults: {}, order: {}, paused: {}, ...accounts } });
    expect(accountsOf(entries, first, view({})).map((e) => e.instanceId)).toEqual(["codex", "codex-2"]);
    expect(accountsOf(entries, first, view({ defaults: { codex: "codex-2" } })).map((e) => e.instanceId)).toEqual(["codex-2", "codex"]);
    expect(moveEdits(entries, "codex-2", -1, view({}))).toHaveLength(2);
    expect(moveEdits(entries, "codex-2", -1, view({ paused: { codex: ["codex-2"] } }))).toBeNull();
    const paid = entries.map((e) => (e.instanceId === "codex-2" ? { ...e, probe: { ...e.probe, auth: { ...e.probe.auth, type: "apiKey" } } } : e));
    expect(moveEdits(paid, "codex-2", -1, view({}))).toBeNull();
  });

  it("starts a new chat on the default account, not on one picked for a thread", () => {
    const view = { order: [], accounts: { defaults: {}, order: {}, paused: {} } };
    const last = { instanceId: "codex-2", model: "gpt-6.1-sol", options: [{ id: "effort", value: "high" }] };
    expect(onDefaultAccount(last, host.fake.entries, view)).toEqual({ ...last, instanceId: "codex" });
    expect(onDefaultAccount({ ...last, model: "only-there" }, host.fake.entries, view).instanceId).toBe("codex-2");
    expect(onDefaultAccount(last, host.fake.entries, { ...view, accounts: { ...view.accounts, paused: { codex: ["codex"] } } }).instanceId).toBe("codex-2");
  });

  it.each([[undefined, true], [true, true], [false, false]])("never picks a paid key by itself with automatic switching stored as %s", (stored, on) => {
    const { policy, prefs } = readAccountSettings(settings(stored === undefined ? {} : { automaticAccountSwitching: stored }));
    expect(policy.automaticAccountSwitching).toBe(on);
    expect(policy.excludeApiKeysFromAutoSwitch).toBe(true);
    const view = { order: [], accounts: { ...prefs, policy } };
    const keyed = host.fake.entries.map((e) => (e.instanceId === "codex" ? { ...e, probe: { ...e.probe, auth: { ...e.probe.auth, type: "apiKey" } } } : e));
    const accounts = accountsOf(keyed, keyed.find((e) => e.instanceId === "codex") ?? keyed[0]!, view);
    expect(accounts.map((e) => e.instanceId)).toEqual(["codex-2", "codex"]);
    expect(onDefaultAccount({ instanceId: "codex-2", model: "gpt-6.1-sol" }, keyed, view).instanceId).toBe("codex-2");
    expect(nextOpenAccount(accounts, "codex-2", "gpt-6.1-sol", NOW, view)).toBeNull();
    // The same account signed in with a plan is offered, so the key is what keeps it out.
    expect(nextOpenAccount(host.fake.entries.filter((e) => e.driver === "codex"), "codex-2", "gpt-6.1-sol", NOW, view)?.instanceId).toBe("codex");
  });

  it("never moves a new chat to an account that is limited, spends credits, or is billed per use without being chosen", () => {
    const last = { instanceId: "codex-2", model: "gpt-6.1-sol" };
    const at = (accounts: object = {}) => ({ order: [], accounts: { defaults: {}, order: {}, paused: {}, ...accounts } });
    const personal = (patch: object) => host.fake.entries.map((e) => (e.instanceId === "codex" ? { ...e, ...patch } : e));
    for (const accountHealth of [{ status: "closed", closedReason: "credits_protected" }, { status: "cooldown", closedReason: "quota_exhausted", cooldownUntil: "2026-12-23T02:00:00.000Z" }, { status: "credits_active" }]) {
      expect(onDefaultAccount(last, personal({ accountHealth }), at()).instanceId).toBe("codex-2");
    }
    const codex = host.fake.entries.find((e) => e.instanceId === "codex");
    if (!codex) throw new Error("no entry");
    const keyed = personal({ probe: { ...codex.probe, auth: { ...codex.probe.auth, type: "apiKey" } } });
    // The host leaves a built-in API key out while a subscription is signed in, so the subscription is the default.
    expect(accountsOf(keyed, codex, at()).map((e) => e.instanceId)).toEqual(["codex-2", "codex"]);
    expect(moveEdits(keyed, "codex", -1, at())).toBeNull();
    expect(onDefaultAccount(last, keyed, at()).instanceId).toBe("codex-2");
    // With the rule off the key is the default nobody chose, and a chat still does not move onto it.
    const off = at({ policy: { automaticAccountSwitching: false, excludeApiKeysFromAutoSwitch: false, codexAllowExtraCredits: false, claudeOAuthUsageChecks: false, runningSessionSwitchPolicy: "ask" } });
    expect(accountsOf(keyed, codex, off)[0]?.instanceId).toBe("codex");
    expect(onDefaultAccount(last, keyed, off).instanceId).toBe("codex-2");
    // While its check runs the list does not say how the built-in account signs in: it may be the key.
    const checking = personal({ probe: { ...codex.probe, status: "warning", auth: { status: "unknown" }, message: "Checking status…" } });
    expect(onDefaultAccount(last, checking, at()).instanceId).toBe("codex-2");
    expect(onDefaultAccount(last, personal({ accountHealth: { status: "closed", closedReason: "org_disabled" } }), at()).instanceId).toBe("codex-2");
    // The host also skips the key when the chosen default is off, and never tries it second.
    const third = { ...codex, instanceId: "codex-3", displayName: "Third" };
    const three = [...keyed, third];
    expect(accountsOf(three, codex, at({ defaults: { codex: "codex-3" } })).map((e) => e.instanceId)).toEqual(["codex-3", "codex-2", "codex"]);
    expect(accountsOf(three.map((e) => (e === third ? { ...e, enabled: false } : e)), codex, at({ defaults: { codex: "codex-3" } })).map((e) => e.instanceId)).toEqual(["codex-2", "codex", "codex-3"]);
    // A paid account the person made the default is used.
    const work = host.fake.entries.map((e) => (e.instanceId === "codex-2" ? { ...e, probe: { ...e.probe, auth: { ...e.probe.auth, type: "apiKey" } } } : e));
    expect(onDefaultAccount({ ...last, instanceId: "codex" }, work, at({ defaults: { codex: "codex-2" } })).instanceId).toBe("codex-2");
  });
});
