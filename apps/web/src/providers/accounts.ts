// The accounts of one provider: every instance of a driver, numbered with the default account first (#1, whose logo carries
// no number). A host that keeps account settings (hostAccounts.ts) names the default, the order of the others and the
// paused ones. On an older host the person's provider order decides, the first account that is on is the default, and an
// account pauses by being off. A registry agent is one provider each, never an account of another agent. The first frame
// loads this file, so what only an open picker, Settings or the limit bar needs is in accountChanges.ts.
import { resolveProviderLoginState } from "@goat2/client";
import { REFUSED_BY_NAME, isStartableProviderEntry } from "./defaultSelection.ts";
import { addedProviders, isUnserved } from "./view.ts";
import type { AccountPolicy, AccountPrefs } from "./hostAccounts.ts";
import type { ServerProviderEntry } from "./wire.ts";

/** What decides numbering, the default and pauses (ProviderOrderState has both). */
export interface AccountView {
  readonly order: ReadonlyArray<string>;
  readonly accounts?: (AccountPrefs & { readonly policy?: AccountPolicy }) | null;
}
/** Another machine's accounts while its settings are unknown: the built-in order. */
export const NO_ACCOUNT_VIEW: AccountView = { order: [], accounts: null };

/** Whether no new work may start on the account. */
export const isPaused = (e: ServerProviderEntry, view: AccountView): boolean =>
  !e.enabled || (view.accounts ? view.accounts.paused[e.driver]?.includes(e.instanceId) === true : e.accountHealth?.closedReason === "paused");

/** Whether the host would refuse new work that names the account: it is paused, or the provider closed its sign-in. A
 * resume shows before the host's list says so, which is why the pause is not read from the list here. */
export const refusesWork = (e: ServerProviderEntry, view: AccountView): boolean => {
  const reason = e.accountHealth?.closedReason ?? "";
  return isPaused(e, view) || (reason !== "paused" && REFUSED_BY_NAME.has(reason));
};

/** The default a person chose. The host stores none for the built-in account, which is the default nobody had to choose. */
const chosenDefault = (driver: string, view: AccountView): string | undefined => {
  const id = view.accounts?.defaults[driver];
  return id === driver ? undefined : id;
};

/** Whether the host passes over this API key account for work that names none (account_select.rs resolve_driver_account,
 * account_health.rs choose): the rule is on and the person did not choose it as the default. The built-in one is still
 * used while nobody chose a default and no signed-in account without a key can stand in. */
export function leftOut(entries: ReadonlyArray<ServerProviderEntry>, e: ServerProviderEntry, view: AccountView): boolean {
  if (view.accounts == null || view.accounts.policy?.excludeApiKeysFromAutoSwitch === false || !usesApiKey(e)) return false;
  const chosen = chosenDefault(e.driver, view);
  if (chosen !== undefined || e.instanceId !== e.driver) return e.instanceId !== chosen;
  return entries.some((x) => x.driver === e.driver && x.enabled && x.probe.installed && x.probe.status !== "error" && x.probe.status !== "disabled" &&
    x.probe.auth.status === "authenticated" && !usesApiKey(x));
}

/** What the rail groups by: one entry per driver, one per registry agent. */
export const accountGroupKey = (e: Pick<ServerProviderEntry, "driver" | "instanceId">): string =>
  e.driver === "acpRegistry" ? e.instanceId : e.driver;

/** Every instance id in the order the screens list them, the ones without a saved place last. */
export function fullProviderOrder(entries: ReadonlyArray<ServerProviderEntry>, order: ReadonlyArray<string>): string[] {
  const served = entries.filter((e) => !isUnserved(e));
  return addedProviders(served, served.map((e) => e.instanceId), [], order).map((e) => e.instanceId);
}

/** An account that is off still counts as one when the person added it or it is signed in; an unused built-in does not. */
const isAccount = (e: ServerProviderEntry) =>
  !isUnserved(e) && (e.enabled || e.instanceId !== e.driver || e.probe.auth.status === "authenticated");

/** The accounts in `e`'s group: the ones that are on first, each part in the person's order. "withBuiltIn" also lists a
 * built-in account that is off: the host forgets its sign-in state then, and Settings must still offer to turn it on. */
export function accountsOf(
  entries: ReadonlyArray<ServerProviderEntry>,
  e: Pick<ServerProviderEntry, "driver" | "instanceId">,
  view: AccountView,
  { withBuiltIn = false }: { readonly withBuiltIn?: boolean } = {},
): ServerProviderEntry[] {
  const key = accountGroupKey(e);
  const prefs = view.accounts;
  // The host's own search order (account_health.rs choose): the default, the person's order, then the list as it is.
  const ranked = prefs
    ? [prefs.defaults[e.driver] ?? e.driver, ...(prefs.order[e.driver] ?? []), ...entries.map((x) => x.instanceId)]
    : fullProviderOrder(entries, view.order);
  const at = new Map([...new Set(ranked)].map((id, i) => [id, i] as const));
  const last = (x: ServerProviderEntry) => Number(leftOut(entries, x, view));
  return entries
    .filter((x) => accountGroupKey(x) === key && (isAccount(x) || (withBuiltIn && !isUnserved(x))))
    .sort((a, b) => Number(b.enabled) - Number(a.enabled) || last(a) - last(b) || (at.get(a.instanceId) ?? 0) - (at.get(b.instanceId) ?? 0));
}

/** 1 for the default account, 2 and up for the others; undefined when the provider has a single account. */
export function accountIndexOf(
  entries: ReadonlyArray<ServerProviderEntry>,
  instanceId: string,
  view: AccountView,
): number | undefined {
  const entry = entries.find((e) => e.instanceId === instanceId);
  if (!entry) return undefined;
  const accounts = accountsOf(entries, entry, view);
  return accounts.length < 2 ? undefined : accounts.indexOf(entry) + 1;
}

/** The room left in the account's tightest limit, 0 to 100; null when the host has no current number. */
export function accountRemaining(e: ServerProviderEntry, now: number): number | null {
  const usage = e.usage;
  if (!usage || usage.status !== undefined || !Array.isArray(usage.windows)) return null;
  const left = usage.windows
    .filter((w) => w.modelIds === undefined && Number.isFinite(w.usedPercent) && !(w.resetsAt && Date.parse(w.resetsAt) <= now))
    .map((w) => (w.exhausted === true ? 0 : Math.max(0, Math.min(100, Math.round(100 - w.usedPercent)))));
  return left.length > 0 ? Math.min(...left) : null;
}

/** Whether the host holds the account back now: cooling down after a limit, or closed. The list is not sent again when a
 * limit ends, so a stated end that has passed counts as over. */
export function heldBack(e: ServerProviderEntry, now: number): boolean {
  const health = e.accountHealth;
  if (health?.status !== "cooldown" && health?.status !== "closed") return false;
  return !(health.cooldownUntil !== undefined && Date.parse(health.cooldownUntil) <= now);
}

export const usesApiKey = (e: ServerProviderEntry): boolean => resolveProviderLoginState(e) === "api_key";

/** A new thread's pre-selected model on the provider's default account: an account picked for one thread stays there. It
 * never moves to an account that is limited, out of room or spending credits, nor to one billed per use unless the person
 * made that one the default. The selection then goes out by name, so the host's own rules would not stop it. */
export function onDefaultAccount<S extends { readonly instanceId: string; readonly model: string }>(selection: S, entries: ReadonlyArray<ServerProviderEntry> | null, view: AccountView): S {
  const entry = entries?.find((e) => e.instanceId === selection.instanceId);
  if (!entries || !entry) return selection;
  const first = accountsOf(entries, entry, view)[0];
  if (!first || first === entry || isPaused(first, view) || !isStartableProviderEntry(first)) return selection;
  // Time 0 counts every reported limit: one that has just ended only keeps the thread where it was.
  if (heldBack(first, 0) || first.accountHealth?.status === "credits_active" || accountRemaining(first, 0) === 0) return selection;
  // While a check runs, the list does not say how an account signs in, so it may bill per use, as the host also assumes.
  const paid = usesApiKey(first) || first.probe.auth.status !== "authenticated";
  if (paid && chosenDefault(first.driver, view) !== first.instanceId) return selection;
  return first.probe.models.some((m) => m.slug === selection.model || m.aliases?.includes(selection.model) === true) ? { ...selection, instanceId: first.instanceId } : selection;
}
