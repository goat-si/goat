// @vitest-environment jsdom
// The model picker's sign-in strip: one sentence and one button for a provider that needs a step, on this machine and on
// another one. It names the machine, opens Settings > Providers there, and says why when that machine can't be opened.
import { act, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import type { FleetSnapshot, MachineRef } from "@goat2/contracts-rs";
import { HostProvider, type HostContextValue } from "../host/HostProvider.tsx";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { DEFAULT_HOST_SETTINGS } from "../settings/scopedHostSettings.ts";
import { ProvidersProvider, ScopedProviderEntries } from "./context.tsx";
import { ModelPicker as DeferredModelPicker } from "./deferredModelPicker.ts";
import { __resetFavoritesCacheForTests, favoriteKey } from "./favorites.ts";
import type { HostProviderPort } from "./hostProviderPort.ts";
import { ModelChip } from "./ModelChip.tsx";
import { ModelPicker } from "./ModelPickerPanel.tsx";
import { setProvidersOpener, type ProvidersTarget } from "./navigation.ts";
import type { ServerProviderEntry } from "./wire.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
beforeAll(() => DeferredModelPicker.preload()); // The picker panel is its own chunk: loaded first, as the idle preload does.

const STUDIO: MachineRef = { nodeId: "studio-node", name: "Mac Studio" };
const entries = demoProviderEntries("2026-12-22T00:00:00.000Z").filter((e) => e.enabled);
const withClaude = (patch: (e: ServerProviderEntry) => ServerProviderEntry) => entries.map((e) => (e.instanceId === "claudeAgent" ? patch(e) : e));
const notInstalled = withClaude((e) => ({ ...e, probe: { ...e.probe, installed: false, cli: "missing" } }));
const noSetup = () => withClaude((e) => ({ ...e, setup: { canAuthenticate: false, canInstall: false } }));
const broken = (message?: string) => withClaude((e) => {
  const { message: _message, ...probe } = e.probe;
  return { ...e, probe: { ...probe, status: "error", auth: { status: "authenticated" }, ...(message ? { message } : {}) } };
});

type StudioStatus = Partial<FleetSnapshot["machines"][number]["status"]> | null;
const fleet = (studio: StudioStatus): FleetSnapshot => ({
  machines: [
    { status: { machine: { nodeId: "local", name: "This Mac" }, state: "online" }, cached: false },
    ...(studio === null ? [] : [{ status: { machine: STUDIO, state: "online" as const, path: "direct" as const, ...studio }, cached: false }]),
  ],
});

let cleanup: (() => void) | null = null;
const opened: ProvidersTarget[] = [];
beforeEach(() => {
  opened.length = 0;
  setProvidersOpener((target) => opened.push(target));
  HTMLElement.prototype.scrollIntoView = vi.fn();
});
afterEach(() => { cleanup?.(); cleanup = null; setProvidersOpener(null); localStorage.clear(); __resetFavoritesCacheForTests(); });

interface Options {
  readonly list?: ServerProviderEntry[];
  readonly machine?: MachineRef | null;
  readonly remote?: boolean;
  readonly remoteSettings?: boolean | null;
  /** The host's provider step flags (remoteProviderFlows, remoteProviderSetup). */
  readonly flags?: Record<string, boolean>;
  readonly fleet?: FleetSnapshot | null;
  readonly call?: HostProviderPort["call"];
  /** The person's provider order (host setting providerOrder). */
  readonly order?: string[];
}

function mount(node: ReactNode, options: Options = {}) {
  const list = options.list ?? entries;
  const call: HostProviderPort["call"] = options.call ?? vi.fn(async () => ({}));
  const port = {
    subscribe: (cb: (l: ReadonlyArray<ServerProviderEntry>) => void) => { cb(list); return () => {}; },
    onRefused: () => () => {}, watchState: () => () => {}, call,
  } as unknown as HostProviderPort;
  const client = {
    setDocumentHidden: () => {}, getSnapshot: () => ({ connection: "open" }), subscribe: () => () => {},
    watchSettings: (cb: (settings: unknown) => void) => { if (options.order) cb({ ...DEFAULT_HOST_SETTINGS, providerOrder: options.order }); return () => {}; },
    watchFleet: (cb: (feed: unknown) => void) => { cb({ snapshot: options.fleet === undefined ? fleet({}) : options.fleet, unavailable: null }); return () => {}; },
    watchHostStatus: (cb: (status: unknown) => void) => { cb(options.remoteSettings === null ? null : options.flags ?? { remoteProviderFlows: true, remoteProviderSetup: true }); return () => {}; },
    watchHostCapability: (field: string, cb: (on: boolean | null) => void) => { cb(field === "remoteSettings" ? (options.remoteSettings === undefined ? true : options.remoteSettings) : null); return () => {}; },
  } as unknown as HostContextValue["client"];
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(
    <HostProvider value={{ client, now: () => new Date("2026-12-22T00:00:00Z"), desktop: false, build: null }}>
      <ProvidersProvider port={port}>{node}</ProvidersProvider>
    </HostProvider>,
  ));
  cleanup = () => { act(() => root.unmount()); host.remove(); };
  return { call };
}

function picker(options: Options = {}) {
  const onClose = vi.fn();
  const { call } = mount(createElement(ModelPicker, {
    entries: options.list ?? entries, selection: { instanceId: "claudeAgent", model: "claude-opus-5-5" }, width: 420, onPick: vi.fn(), onClose,
    ...(options.remote !== undefined ? { remote: options.remote } : {}), ...(options.machine !== undefined ? { machine: options.machine } : {}),
  }), options);
  // Opens on the first provider the picker can use: the rail opens Claude's tab.
  act(() => document.querySelector<HTMLButtonElement>('[data-rail-provider="claudeAgent"]')?.click());
  return { call, onClose };
}

function reopenPicker(options: Options) {
  cleanup?.();
  return picker(options);
}

const strip = () => document.querySelector<HTMLElement>('[data-needs-you="claudeAgent"]')!;
const copy = () => strip().querySelector("[data-needs-you-copy]")?.textContent;
const buttons = () => [...strip().querySelectorAll("button")];
const buttonLabels = () => buttons().map((b) => b.textContent);
const press = async () => { await act(async () => { buttons()[0]!.click(); await Promise.resolve(); }); };

describe("this machine", () => {
  it("says above its models why Aside may list too few, and leads to the next step", () => {
    const message = "Aside CLI 1.26.906.1630 is too old for GOAT. Update the CLI in Aside under Settings > Developers, then check again.";
    const models = (e: ServerProviderEntry) => ["openai-codex/gpt", "aside/normal"].map((slug) => ({ ...e.probe.models[0]!, slug, name: slug }));
    const providerSources = [{ id: "openai-codex", label: "ChatGPT", available: false, status: "Sign in again" }, { id: "aside", label: "Aside Free", available: true }];
    const list = entries.map((e): ServerProviderEntry => (e.instanceId === "opencode" ? {
      ...e, driver: "aside", setup: { canAuthenticate: false, canInstall: false },
      probe: { ...e.probe, status: "warning", auth: { status: "unknown" }, message, models: models(e), providerSources },
    } : e));
    picker({ list });
    act(() => document.querySelector<HTMLButtonElement>('[data-rail-provider="aside"]')!.click());
    expect(document.querySelector("[data-model-note] span")?.textContent).toBe(message);
    // The models of a provider whose sign-in has expired cannot be picked.
    expect([...document.querySelectorAll("[data-model-row]")].map((row) => row.textContent)).toEqual(["aside/normal"]);
    act(() => document.querySelector<HTMLButtonElement>("[data-provider-source-pill]")!.click());
    const expired = document.querySelector<HTMLButtonElement>('[data-provider-source-row="openai-codex"] button')!;
    expect([expired.disabled, expired.textContent]).toEqual([true, "ChatGPTSign in again"]);
    act(() => document.querySelector<HTMLButtonElement>("[data-model-note-action]")!.click());
    expect(opened).toEqual([expect.objectContaining({ instanceId: "opencode" })]);
  });

  it("shows one sentence and one button, with no second Sign in label in the header", () => {
    picker();
    expect(copy()).toBe("Sign in to Claude to use these models.");
    expect(buttonLabels()).toEqual(["Sign in"]);
    expect(document.querySelector('[data-model-section="claudeAgent"] [data-provider-login-badge]')).toBeNull();
  });

  it("keeps the header badge for a provider that is ready", () => {
    picker();
    act(() => document.querySelector<HTMLButtonElement>('[data-rail-provider="opencode"]')!.click());
    expect(document.querySelector("[data-model-section] [data-provider-login-badge]")).not.toBeNull();
    expect(document.querySelector("[data-needs-you]")).toBeNull();
  });

  it("starts the sign-in, closes the picker and opens this machine, whatever Settings last showed", async () => {
    const { call, onClose } = picker();
    await press();
    expect(call).toHaveBeenCalledWith("providerAuth.start", { instanceId: "claudeAgent" });
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(opened).toEqual([{ instanceId: "claudeAgent", scopeMachine: null }]);
  });

  it("shows why the sign-in did not start and stays open", async () => {
    const { onClose } = picker({ call: vi.fn(async () => { throw new Error("Auth start failed"); }) });
    await press();
    expect(strip().querySelector('[role="alert"]')?.textContent).toBe("Auth start failed");
    expect(onClose).not.toHaveBeenCalled();
    expect(opened).toEqual([]);
  });

  it("installs, reinstalls, or opens Providers when the step can't start here", async () => {
    picker({ list: notInstalled });
    expect(copy()).toBe("Install Claude to use these models.");
    expect(buttonLabels()).toEqual(["Install"]);
    reopenPicker({ list: broken("Runtime target missing.") });
    expect(copy()).toBe("Claude needs repair: Runtime target missing.");
    expect(buttonLabels()).toEqual(["Reinstall"]);
    reopenPicker({ list: broken() });
    expect(copy()).toBe("Repair Claude to use these models.");
    cleanup?.();
    const { call } = picker({ list: noSetup() });
    expect(buttonLabels()).toEqual(["Open Providers"]);
    await press();
    expect(call).not.toHaveBeenCalled();
    expect(opened).toEqual([{ instanceId: "claudeAgent", scopeMachine: null }]);
  });
});

describe("another machine", () => {
  const remote = { machine: STUDIO, remote: true } as const;

  it("names the machine and opens Settings there without starting a sign-in", async () => {
    const { call, onClose } = picker(remote);
    expect(copy()).toBe("Sign in to Claude on Mac Studio to use these models.");
    expect(buttonLabels()).toEqual(["Sign in on Mac Studio"]);
    expect(document.querySelector('[data-model-section="claudeAgent"] [data-provider-login-badge]')).toBeNull();
    await press();
    expect(call).not.toHaveBeenCalled();
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(opened).toEqual([{ instanceId: "claudeAgent", scopeMachine: "studio-node" }]);
  });

  it("names the machine for install and repair", () => {
    picker({ ...remote, list: notInstalled });
    expect(copy()).toBe("Install Claude on Mac Studio to use these models.");
    expect(buttonLabels()).toEqual(["Set up on Mac Studio"]);
    reopenPicker({ ...remote, list: broken("Runtime target missing.") });
    expect(copy()).toBe("Claude needs repair on Mac Studio: Runtime target missing.");
    reopenPicker({ ...remote, list: noSetup() });
    expect(buttonLabels()).toEqual(["Open on Mac Studio"]);
  });

  it.each([
    ["offline", { fleet: fleet({ state: "offline" }) }, "Mac Studio is offline. Reconnect it to sign in."],
    ["switched off here", { fleet: fleet({ enabled: false }) }, "Reconnect Mac Studio to set up its providers."],
    ["GOAT not running there", { fleet: fleet({ state: "goat_off" }) }, "Reconnect Mac Studio to set up its providers."],
    ["older GOAT there", { fleet: fleet({ state: "update_needed" }) }, "Update Mac Studio to set up providers from Settings."],
    ["not in the fleet", { fleet: fleet(null) }, "Mac Studio is no longer in your fleet."],
    ["older GOAT on this machine", { remoteSettings: false }, "Update GOAT 2 on this machine to install or sign in to providers on Mac Studio from here."],
    ["no remote sign-in on this machine's host", { flags: { remoteProviderSetup: true } }, "Update GOAT 2 on this machine to install or sign in to providers on Mac Studio from here."],
  ])("says why instead of a dead button: %s", (_name, options, sentence) => {
    picker({ ...remote, ...options });
    expect(copy()).toBe(sentence);
    expect(buttons()).toEqual([]);
  });

  it("asks the host only for the step it needs", () => {
    picker({ ...remote, list: notInstalled, flags: { remoteProviderSetup: true } });
    expect(buttonLabels()).toEqual(["Set up on Mac Studio"]);
    reopenPicker({ ...remote, list: notInstalled, flags: { remoteProviderFlows: true } });
    expect(buttons()).toEqual([]);
  });

  it("offers the button while the machine's state is not known yet", () => {
    picker({ ...remote, fleet: null, remoteSettings: null });
    expect(buttonLabels()).toEqual(["Sign in on Mac Studio"]);
  });

  it("uses the generic sentence only when no machine is known", () => {
    picker({ remote: true });
    expect(copy()).toBe("Set up this provider on the selected machine.");
    expect(buttons()).toEqual([]);
  });

  it("finds the machine's name in the fleet when the reference has none", () => {
    picker({ remote: true, machine: { nodeId: "studio-node", name: "" } });
    expect(copy()).toBe("Sign in to Claude on Mac Studio to use these models.");
  });

  it("keeps the model rows disabled", () => {
    picker(remote);
    const rows = [...document.querySelectorAll<HTMLButtonElement>("button[data-model-row]")];
    expect(rows.length).toBeGreaterThan(0);
    expect(rows.every((r) => r.disabled)).toBe(true);
    act(() => rows[0]!.click());
    expect(opened).toEqual([]);
  });
});

describe("a picker inside a page scoped to another machine", () => {
  it("opens that machine and starts nothing, although no list was passed", async () => {
    const { call } = mount(
      <ScopedProviderEntries entries={entries} machine={STUDIO}>
        <ModelChip variant="field" label="GOAT" selection={{ instanceId: "claudeAgent", model: "claude-opus-5-5" }} onChange={vi.fn()} />
      </ScopedProviderEntries>,
    );
    act(() => document.querySelector<HTMLButtonElement>("[data-model-chip-trigger]")!.click());
    act(() => document.querySelector<HTMLButtonElement>('[data-rail-provider="claudeAgent"]')!.click());
    expect(copy()).toBe("Sign in to Claude on Mac Studio to use these models.");
    await press();
    expect(call).not.toHaveBeenCalled();
    expect(opened).toEqual([{ instanceId: "claudeAgent", scopeMachine: "studio-node" }]);
  });
});

describe("a window without Settings (a pop-out thread)", () => {
  it.each([["this machine", {}], ["another machine", { machine: STUDIO, remote: true }]])("says to use the main window and starts nothing: %s", (_name, options) => {
    setProvidersOpener(null);
    const { call } = picker(options);
    expect(copy()).toBe("Set up Claude in GOAT’s main window to use these models.");
    expect(buttons()).toEqual([]);
    expect(document.querySelector("[data-rail-add]")).toBeNull();
    expect(call).not.toHaveBeenCalled();
  });
});

const click = (selector: string) => act(() => document.querySelector<HTMLButtonElement>(selector)!.click());
const search = (query: string) => act(() => {
  const input = document.querySelector<HTMLInputElement>("[data-model-search] input")!;
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, query);
  input.dispatchEvent(new Event("input", { bubbles: true }));
});
const star = (...models: ReadonlyArray<readonly [string, string]>) => {
  localStorage.setItem("goat2.favoriteModels", JSON.stringify(models.map(([instanceId, slug]) => favoriteKey(instanceId, slug))));
  __resetFavoritesCacheForTests();
};
const favorites = (options: Options = {}) => { const mounted = picker(options); click('button[aria-label="Favorites"]'); return mounted; };
const strips = () => [...document.querySelectorAll("[data-needs-you]")].map((el) => el.getAttribute("data-needs-you"));
const accountTitles = () => [...document.querySelectorAll("[data-needs-you-account]")].map((el) => el.textContent);
const rows = () => [...document.querySelectorAll<HTMLButtonElement>("button[data-model-row]")].map((r) => [r.textContent, r.disabled]);
const sections = () => [...document.querySelectorAll("[data-model-section]")].map((el) => el.getAttribute("data-model-section"));
/** A second Claude account next to the demo's one. */
const withSecondClaude = (list: ServerProviderEntry[], patch: Partial<ServerProviderEntry> = {}) =>
  list.flatMap((e) => (e.instanceId === "claudeAgent" ? [e, { ...e, instanceId: "claude_work", displayName: "Work", ...patch }] : [e]));
const signedIn = (e: ServerProviderEntry): ServerProviderEntry => {
  const { message: _message, ...probe } = e.probe;
  return { ...e, probe: { ...probe, status: "ready", auth: { status: "authenticated" } } };
};

describe("model search over a provider that needs a step", () => {
  it("shows its strip above the dimmed rows and starts the step", async () => {
    const { call, onClose } = picker();
    search("opus");
    expect(sections()).toEqual(["claudeAgent"]);
    expect(copy()).toBe("Sign in to Claude to use these models.");
    expect(rows()).toEqual([["Claude Opus 5.5", true]]);
    expect(document.querySelector("[data-model-section] [data-provider-login-badge]")).toBeNull();
    await press();
    expect(call).toHaveBeenCalledWith("providerAuth.start", { instanceId: "claudeAgent" });
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(opened).toEqual([{ instanceId: "claudeAgent", scopeMachine: null }]);
  });

  it("finds a provider by name before it lists any model", () => {
    picker({ list: notInstalled.map((e) => (e.instanceId === "claudeAgent" ? { ...e, probe: { ...e.probe, models: [] } } : e)) });
    search("claude");
    expect(copy()).toBe("Install Claude to use these models.");
    expect(document.querySelector("[data-model-list]")!.textContent).not.toContain("No model matches.");
    search("nothing like it");
    expect(document.querySelector("[data-model-list]")!.textContent).toContain("No model matches.");
  });

  it("shows no strip for a ready provider", () => {
    picker();
    search("big pickle");
    expect(rows()).toEqual([["Big Pickle", false]]);
    expect(strips()).toEqual([]);
  });

  it("offers no button in a window without Settings", () => {
    setProvidersOpener(null);
    picker();
    search("opus");
    expect(copy()).toBe("Set up Claude in GOAT’s main window to use these models.");
    expect(buttons()).toEqual([]);
  });
});

describe("Favorites of a provider that needs a step", () => {
  it("keeps one section and the row order, with one strip above that provider's rows", async () => {
    star(["claudeAgent", "claude-opus-5-5"], ["claudeAgent", "claude-haiku-5-5"], ["codex", "gpt-6.1-terra"], ["opencode", "opencode/big-pickle"]);
    const { call } = favorites();
    expect(sections()).toEqual(["favorites"]);
    expect(strips()).toEqual(["claudeAgent"]);
    expect(accountTitles()).toEqual([]);
    expect(rows()).toEqual([
      ["GPT-6.1 Terra · Codex · Personal", false], ["Claude Opus 5.5 · Claude", true], ["Claude Haiku 5.5 · Claude", true], ["Big Pickle · OpenCode", false],
    ]);
    const lists = [...document.querySelectorAll("[data-model-section] [role=list]")];
    expect(lists.map((l) => l.getAttribute("aria-label"))).toEqual(["Codex · Personal models", "Claude models", "OpenCode models"]);
    expect(lists.some((l) => l.querySelector("[data-needs-you]"))).toBe(false);
    expect(strip().compareDocumentPosition(lists[1]!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    await press();
    expect(call).toHaveBeenCalledWith("providerAuth.start", { instanceId: "claudeAgent" });
    expect(opened).toEqual([{ instanceId: "claudeAgent", scopeMachine: null }]);
  });

  it("moves the arrow keys past the strip and the dimmed rows", () => {
    star(["codex", "gpt-6.1-terra"], ["claudeAgent", "claude-opus-5-5"], ["opencode", "opencode/big-pickle"]);
    favorites();
    const key = () => act(() => { (document.activeElement ?? document.body).dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true })); });
    act(() => document.querySelector<HTMLInputElement>("[data-model-search] input")!.focus());
    key();
    expect(document.activeElement?.textContent).toBe("GPT-6.1 Terra · Codex · Personal");
    key();
    expect(document.activeElement?.textContent).toBe("Big Pickle · OpenCode");
  });

  it("offers no button in a window without Settings", () => {
    setProvidersOpener(null);
    star(["claudeAgent", "claude-opus-5-5"]);
    favorites();
    expect(copy()).toBe("Set up Claude in GOAT’s main window to use these models.");
    expect(buttons()).toEqual([]);
  });

  const starBothAccounts = () => star(["claudeAgent", "claude-opus-5-5"], ["claude_work", "claude-opus-5-5"]);

  it("says which account a strip is about when the provider has several", () => {
    starBothAccounts();
    favorites({ list: withSecondClaude(entries) });
    expect(strips()).toEqual(["claudeAgent", "claude_work"]);
    expect(accountTitles()).toEqual(["Claude", "Claude · Work"]);
    cleanup?.();
    // Only one of the two needs it: the other one's rows stay usable, so the name matters just as much.
    const probe = entries.find((e) => e.instanceId === "claudeAgent")!.probe;
    favorites({ list: withSecondClaude(withClaude(signedIn), { probe }) });
    expect(strips()).toEqual(["claude_work"]);
    expect(accountTitles()).toEqual(["Claude · Work"]);
  });

  it("asks once for a program two accounts share, and separately for an account with its own program path", () => {
    starBothAccounts();
    favorites({ list: withSecondClaude(notInstalled) });
    expect(strips()).toEqual(["claudeAgent"]);
    expect(rows()).toEqual([["Claude Opus 5.5 · Claude", true], ["Claude Opus 5.5 · Claude · Work", true]]);
    expect(document.querySelector("[data-model-section] [role=list]")!.getAttribute("aria-label")).toBe("Claude, Claude · Work models");
    cleanup?.();
    favorites({ list: withSecondClaude(notInstalled, { config: ["binaryPath"] }) });
    expect(strips()).toEqual(["claudeAgent", "claude_work"]);
  });
});

describe("two accounts that wait for the same program", () => {
  it("each keep their strip in search, where each account has its own section", () => {
    picker({ list: withSecondClaude(notInstalled) });
    search("opus");
    expect(sections()).toEqual(["claudeAgent", "claude_work"]);
    expect(strips()).toEqual(["claudeAgent", "claude_work"]);
  });

  it("each keep their strip in Favorites when another provider's rows are between them", () => {
    star(["claudeAgent", "claude-opus-5-5"], ["codex", "gpt-6.1-terra"], ["claude_work", "claude-opus-5-5"]);
    favorites({ list: withSecondClaude(notInstalled), order: ["claudeAgent", "codex", "claude_work"] });
    expect(rows().map(([name]) => name)).toEqual(["Claude Opus 5.5 · Claude", "GPT-6.1 Terra · Codex · Personal", "Claude Opus 5.5 · Claude · Work"]);
    expect(strips()).toEqual(["claudeAgent", "claude_work"]);
  });
});

describe("a ready provider that lists no models", () => {
  const empty = (e: ServerProviderEntry): ServerProviderEntry => {
    const ready = signedIn(e);
    return { ...ready, probe: { ...ready.probe, models: [] } };
  };
  const noModels = () => document.querySelector<HTMLElement>("[data-no-models]")!;
  const refresh = () => act(async () => noModels().querySelector("button")!.click());
  const actions = () => [...noModels().querySelectorAll("button")].map((b) => b.textContent);

  it("checks it again, shows that it is checking, and says why a check failed", async () => {
    let settle: (error?: Error) => void = () => {};
    const call = vi.fn(() => new Promise((resolve, reject) => { settle = (error) => (error ? reject(error) : resolve({})); }));
    picker({ list: withClaude(empty), call });
    expect(noModels().textContent).toContain("This provider has not reported its models yet.");
    expect(actions()).toEqual(["Refresh models", "Open Providers"]);
    await refresh();
    expect(call).toHaveBeenCalledWith("server.refreshProviders", { instanceId: "claudeAgent" });
    expect(actions()[0]).toBe("Refreshing…");
    expect(noModels().querySelector("button")!.disabled).toBe(true);
    await act(async () => settle(new Error("The check timed out")));
    expect(noModels().querySelector('[role="alert"]')?.textContent).toBe("The check timed out");
    expect(actions()[0]).toBe("Refresh models");
    await refresh();
    await act(async () => settle());
    expect(noModels().querySelector('[role="alert"]')).toBeNull();
  });

  it("opens the provider's page", () => {
    const { onClose } = picker({ list: withClaude(empty) });
    act(() => noModels().querySelectorAll("button")[1]!.click());
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(opened).toEqual([{ instanceId: "claudeAgent", scopeMachine: null }]);
  });

  it("keeps one account's failed check off the other account", async () => {
    const call = vi.fn(async () => { throw new Error("The check timed out"); });
    picker({ list: withSecondClaude(withClaude(empty)), call });
    await refresh();
    expect(noModels().querySelector('[role="alert"]')).not.toBeNull();
    click("[data-account-pill]");
    act(() => [...document.querySelectorAll<HTMLButtonElement>('[role="menuitemradio"]')].find((b) => b.textContent?.includes("Work"))!.click());
    expect(noModels().getAttribute("data-no-models")).toBe("claude_work");
    expect(noModels().querySelector('[role="alert"]')).toBeNull();
  });

  it("never refreshes from another machine's picker, where the call could reach this machine", () => {
    const { call } = picker({ list: withClaude(empty), machine: STUDIO });
    expect(actions()).toEqual(["Open Providers"]);
    act(() => noModels().querySelector("button")!.click());
    expect(opened).toEqual([{ instanceId: "claudeAgent", scopeMachine: "studio-node" }]);
    expect(call).not.toHaveBeenCalled();
    reopenPicker({ list: withClaude(empty), machine: STUDIO, remote: true });
    expect(actions()).toEqual([]);
  });

  it("offers only the refresh in a window without Settings, and nothing while an install runs", () => {
    setProvidersOpener(null);
    picker({ list: withClaude(empty) });
    expect(actions()).toEqual(["Refresh models"]);
    reopenPicker({ list: withClaude((e) => ({ ...empty(e), install: { driver: "claudeAgent", operationId: "op", phase: "downloading", downloadedBytes: 1, totalBytes: 2, version: "1", installedVersion: "1", canRemove: false, message: null } })) });
    expect(actions()).toEqual([]);
  });
});
