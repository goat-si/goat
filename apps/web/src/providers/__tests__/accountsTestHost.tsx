// Test support: a provider port that answers account commands like the host, and a host client that keeps providerOrder.
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { vi } from "vitest";
import type { HostSettings, ProviderAccountEdit } from "@goat2/contracts-rs";
import { fakePatchProviderAccounts } from "../../host/fake-host/accounts.ts";
import { FakeProviders, demoProviderEntries } from "../../host/fakeProviders.ts";
import { HostProvider, type HostContextValue } from "../../host/HostProvider.tsx";
import { V1I18n } from "../../i18n.tsx";
import { DEFAULT_HOST_SETTINGS } from "../../settings/scopedHostSettings.ts";
import { ProvidersProvider } from "../context.tsx";
import { ProviderRefusedError, type HostProviderPort } from "../hostProviderPort.ts";
import type { ServerProviderEntry } from "../wire.ts";

const COMMANDS: Readonly<Record<string, string>> = {
  "goat2.setProviderInstance": "set_provider_instance",
  "providerAuth.start": "provider_auth_start",
  "providerAuth.cancel": "provider_auth_cancel",
  "providerAuth.logout": "provider_auth_logout",
  "server.refreshProviders": "refresh_providers",
};

/** "keepsAccounts": a host with host_status.multiAccountSettings, which takes patch_provider_accounts. "late": its settings and
 * its status come only with arrive(). */
export function accountsTestHost(initial: ServerProviderEntry[] = demoProviderEntries("2026-12-22T00:00:00.000Z"), { keepsAccounts = false, late = false }: { readonly keepsAccounts?: boolean; readonly late?: boolean } = {}) {
  const fake = new FakeProviders(initial, [], { stepMs: 1 });
  const listeners = new Set<(list: ServerProviderEntry[]) => void>();
  const list = () => fake.list();
  const emit = () => { for (const l of listeners) l(list()); };
  fake.onList(emit);
  /** Commands that fail, by method; "hold" leaves them unanswered. */
  const refuse = new Map<string, string>();
  /** Commands that answer only after a promise, by method. */
  const gates = new Map<string, Promise<void>>();
  /** Commands the host carries out although the caller gets an error. */
  const lost = new Set<string>();
  /** Commands that never reach the host: the caller gets an error once a promise is over. */
  const dropped = new Map<string, Promise<void>>();
  const calls: Array<{ readonly method: string; readonly payload: Record<string, unknown> }> = [];
  const results = new Map<string, ReturnType<FakeProviders["run"]>>();
  const call = vi.fn(async (method: string, payload: Record<string, unknown>) => {
    calls.push({ method, payload });
    const why = refuse.get(method);
    if (why === "hold") return await new Promise(() => {});
    if (why !== undefined) throw new ProviderRefusedError(why);
    const never = dropped.get(method);
    if (never) { await never; throw new Error("The host did not answer."); }
    if (!lost.has(method)) await gates.get(method);
    if (method === "goat2.deleteProviderInstance") {
      const at = fake.entries.findIndex((e) => e.instanceId === payload.instanceId);
      if (at < 0) throw new Error("No provider instance.");
      fake.entries.splice(at, 1);
      emit();
      return {};
    }
    const type = COMMANDS[method];
    const key = typeof payload.clientRequestId === "string" ? payload.clientRequestId : undefined;
    const outcome = key && results.has(key) ? results.get(key) : type ? fake.run({ type, ...payload }) : null;
    if (key && !results.has(key)) results.set(key, outcome ?? null);
    if (lost.delete(method)) { await gates.get(method); throw new Error("The host did not answer."); }
    if (outcome && !outcome.ok) throw new ProviderRefusedError(outcome.error.message, outcome.error.reason);
    const auth = outcome?.ok ? (outcome.value as { authState?: unknown }).authState : undefined;
    return auth ?? {};
  });
  const port = {
    subscribe: (l: (all: ServerProviderEntry[]) => void) => { listeners.add(l); l(list()); return () => { listeners.delete(l); }; },
    onRefused: () => () => {},
    watchState: () => () => {},
    call,
  } as unknown as HostProviderPort;

  let settings: HostSettings = { ...DEFAULT_HOST_SETTINGS, providerOrder: [] };
  const settingsListeners = new Set<(s: HostSettings | null) => void>();
  const updateSettings = vi.fn(async (patch: Partial<HostSettings>) => {
    settings = { ...settings, ...patch };
    for (const l of settingsListeners) l(settings);
    return { ok: true };
  });
  /** patch_provider_accounts as it was sent; "patchRefusal" answers it with that error instead. */
  const patches: Array<{ readonly driver: string; readonly edit: ProviderAccountEdit; readonly machine?: unknown }> = [];
  /** The account of each thread that runs or stopped at a limit. */
  const working: { current: readonly string[] } = { current: [] };
  const cards: { current: Readonly<Record<string, object>> } = { current: {} };
  const patchRefusal: { current: { readonly reason: string; readonly message: string } | null } = { current: null };
  const command = vi.fn(async (body: { readonly type: string; readonly driver: string; readonly edit: ProviderAccountEdit; readonly machine?: unknown }) => {
    if (body.type !== "patch_provider_accounts") throw new Error("not served: " + body.type);
    patches.push({ driver: body.driver, edit: body.edit, ...(body.machine ? { machine: body.machine } : {}) });
    await gates.get(body.type);
    if (patchRefusal.current) return { ok: false, error: { code: "failed_precondition", retryable: false, ...patchRefusal.current } };
    const answer = fakePatchProviderAccounts(settings, fake, body.driver, body.edit, working.current);
    if (!answer.ok) return { ok: false, error: { code: "failed_precondition", retryable: false, reason: answer.reason, message: answer.message } };
    settings = answer.settings;
    for (const l of settingsListeners) l(settings);
    return { ok: true, value: { providerAccounts: answer.value } };
  });
  const here = { settings: !late, status: !late };
  const statusListeners = new Set<() => void>();
  const arrive = (part: "settings" | "status") => act(() => {
    here[part] = true;
    if (part === "settings") for (const l of settingsListeners) l(settings);
    else for (const l of statusListeners) l();
  });
  const watchSettings = (l: (s: HostSettings | null) => void) => { settingsListeners.add(l); l(here.settings ? settings : null); return () => { settingsListeners.delete(l); }; };
  const client = {
    ...(keepsAccounts ? { multiAccountSettings: () => (here.status ? true : null) } : {}),
    command,
    watchMachineSettings: (_machine: unknown, l: (feed: object) => void) => watchSettings((s) => l({ status: "live", settings: s })),
    setDocumentHidden: () => {},
    getSnapshot: () => ({ connection: "open", state: { cards: cards.current } }),
    subscribe: (l: () => void) => { statusListeners.add(l); return () => { statusListeners.delete(l); }; },
    watchSettings,
    updateSettings,
  };
  let root: Root | null = null;
  const container = document.createElement("div");
  document.body.appendChild(container);
  const wrap = (node: ReactNode) => (
    <HostProvider value={{ client, now: () => new Date("2026-12-23T00:00:00.000Z") } as unknown as HostContextValue}>
      <V1I18n><ProvidersProvider port={port}>{node}</ProvidersProvider></V1I18n>
    </HostProvider>
  );
  return {
    fake, calls, refuse, command, working, cards, arrive, patches, patchRefusal, gate: (method: string, until: Promise<void>) => { gates.set(method, until); }, reset: (method: string) => { gates.delete(method); lost.delete(method); refuse.delete(method); dropped.delete(method); },
    loseRequest: (method: string, until: Promise<void>) => { dropped.set(method, until); }, loseAnswer: (method: string) => { lost.add(method); }, updateSettings, container,
    sent: (method: string) => calls.filter((c) => c.method === method).map((c) => c.payload),
    render: (node: ReactNode) => { root ??= createRoot(container); const r = root; act(() => r.render(wrap(node))); },
    unmount: () => { const r = root; root = null; if (r) act(() => r.unmount()); container.remove(); },
  };
}

export const click = async (target: Element | null | undefined) => {
  if (!target) throw new Error("nothing to click");
  await act(async () => { (target as HTMLElement).click(); });
};

export const type = async (input: Element | null, value: string) => {
  if (!(input instanceof HTMLInputElement)) throw new Error("no input");
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
};

export const buttonNamed = (scope: ParentNode, name: string) =>
  [...scope.querySelectorAll("button")].find((b) => (b.getAttribute("aria-label") ?? b.textContent) === name);
