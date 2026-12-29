// The accounts of one provider: every instance of a driver, numbered with the default account first (#1, whose logo carries
// no number). A host that keeps account settings (hostAccounts.ts) names the default, the order of the others and the
// paused ones. On an older host the person's provider order decides, the first account that is on is the default, and an
// account pauses by being off. A registry agent is one provider each, never an account of another agent. The first frame
// loads this file, so what only an open picker, Settings or the limit bar needs is in accountChanges.ts.
import { resolveProviderLoginState } from "@goat2/client";
import { quotaWindowsForModel, summaryQuotaWindows } from "@goat2/client/antigravity-quota";
import { REFUSED_BY_NAME } from "./defaultSelection.ts";
import { addedProviders, isUnserved } from "./view.ts";
import type { AccountPolicy, AccountPrefs } from "./hostAccounts.ts";
import type { ServerProviderEntry } from "./wire.ts";

/** What decides numbering, the default and pauses (ProviderOrderState has both). */
export interface AccountView {
  readonly order: ReadonlyArray<string>;
  readonly accounts?: (AccountPrefs & { readonly policy?: AccountPolicy }) | null;
  /** This machine's settings have not arrived, so its default account is not known yet. */
  readonly unknown?: true;
}
/** This machine's accounts until its settings arrive. */
export const UNKNOWN_ACCOUNT_VIEW: AccountView = { order: [], accounts: null, unknown: true };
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
export const chosenDefault = (driver: string, view: AccountView): string | undefined => {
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

/** 1 for the default account, 2 and up for the others; undefined when the provider has a single account, and until it is
 * known which one is the default. */
export function accountIndexOf(
  entries: ReadonlyArray<ServerProviderEntry>,
  instanceId: string,
  view: AccountView,
): number | undefined {
  const entry = entries.find((e) => e.instanceId === instanceId);
  if (!entry || view.unknown) return undefined;
  const accounts = accountsOf(entries, entry, view);
  return accounts.length < 2 ? undefined : accounts.indexOf(entry) + 1;
}

type UsageWindows = NonNullable<ServerProviderEntry["usage"]>["windows"];

/** The current reading's limits of the whole account; a limit of single models is modelLimited's. */
const accountWindows = (e: ServerProviderEntry): UsageWindows =>
  !e.usage || e.usage.status !== undefined || !Array.isArray(e.usage.windows) ? [] : e.usage.windows.filter((w) => w.modelIds === undefined);

function tightest(windows: Readonly<UsageWindows>, now: number): number | null {
  const left = windows
    .filter((w) => Number.isFinite(w.usedPercent) && !(w.resetsAt && Date.parse(w.resetsAt) <= now))
    .map((w) => (w.exhausted === true ? 0 : Math.max(0, Math.min(100, Math.round(100 - w.usedPercent)))));
  return left.length > 0 ? Math.min(...left) : null;
}

/** The room left to show for the account, 0 to 100: its tightest limit, for Antigravity its Gemini week. Null when the host
 * has no current number. */
export const accountRemaining = (e: ServerProviderEntry, now: number): number | null =>
  tightest(summaryQuotaWindows(e.driver, accountWindows(e)), now);

/** Whether a limit that counts for the model is used up. It also reads limits the number above leaves out, such as
 * Antigravity's 5 hours. */
export const accountFull = (e: ServerProviderEntry, model: string, now: number): boolean =>
  tightest(quotaWindowsForModel(e.driver, accountWindows(e), model), now) === 0;

/** Whether the host holds the account back now: cooling down after a limit, or closed. The list is not sent again when a
 * limit ends, so a stated end that has passed counts as over. */
export function heldBack(e: ServerProviderEntry, now: number): boolean {
  const health = e.accountHealth;
  if (health?.status !== "cooldown" && health?.status !== "closed") return false;
  return !(health.cooldownUntil !== undefined && Date.parse(health.cooldownUntil) <= now);
}

export const usesApiKey = (e: ServerProviderEntry): boolean => resolveProviderLoginState(e) === "api_key";

/** Whether a limit of one model family stops the model on an account that is otherwise open (account_health.rs
 * bucket_covers), or the model's own limit is used up. A stated end that has passed counts as over. */
export function modelLimited(e: ServerProviderEntry, model: string, now: number): boolean {
  const over = (at: string | null | undefined) => Boolean(at) && Date.parse(at ?? "") <= now;
  const id = model.toLowerCase();
  const bucket = e.accountHealth?.cooldownBucket ?? "";
  const covers = bucket === "gemini" ? id.includes("gemini")
    : bucket === "3p" ? !id.includes("gemini")
    : bucket.startsWith("provider:") ? id.startsWith(bucket.slice("provider:".length) + "/")
    : bucket.startsWith("seven_day_") && id.includes(bucket.slice("seven_day_".length));
  if (covers && !over(e.accountHealth?.cooldownUntil)) return true;
  return (
    e.usage !== undefined &&
    e.usage.status === undefined &&
    Array.isArray(e.usage.windows) &&
    quotaWindowsForModel(e.driver, e.usage.windows, model).some(
      (w) => w.modelIds?.includes(model) === true && w.exhausted === true && !over(w.resetsAt),
    )
  );
}
