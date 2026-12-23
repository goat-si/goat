// The accounts of one provider: every instance of a driver, numbered with the default account first (#1, whose logo carries
// no number). A host that keeps account settings (hostAccounts.ts) names the default, the order of the others and the
// paused ones. On an older host the person's provider order decides, the first account that is on is the default, and an
// account pauses by being off. A registry agent is one provider each, never an account of another agent.
import type { ProviderAccountEdit } from "@goat2/contracts-rs";
import { resolveProviderLoginState } from "@goat2/client";
import { isStartableProviderEntry } from "./defaultSelection.ts";
import { addedProviders, isUnserved, moveProvider } from "./view.ts";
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

/** The default a person chose. The host stores none for the built-in account, which is the default nobody had to choose. */
const chosenDefault = (driver: string, view: AccountView): string | undefined => {
  const id = view.accounts?.defaults[driver];
  return id === driver ? undefined : id;
};

/** Whether the host passes over this API key account for work that names none (account_select.rs resolve_driver_account,
 * account_health.rs choose): the rule is on and the person did not choose it as the default. The built-in one is still
 * used while nobody chose a default and no signed-in account without a key can stand in. */
function leftOut(entries: ReadonlyArray<ServerProviderEntry>, e: ServerProviderEntry, view: AccountView): boolean {
  if (view.accounts == null || view.accounts.policy?.excludeApiKeysFromAutoSwitch === false || !usesApiKey(e)) return false;
  const chosen = chosenDefault(e.driver, view);
  if (chosen !== undefined || e.instanceId !== e.driver) return e.instanceId !== chosen;
  return entries.some((x) => x.driver === e.driver && x.enabled && x.probe.installed && x.probe.status !== "error" && x.probe.status !== "disabled" &&
    x.probe.auth.status === "authenticated" && !usesApiKey(x));
}

/** Drivers whose host sign-in offers an API key under the method id "api-key" (goat2-engine-* auth.rs). */
export const API_KEY_DRIVERS: ReadonlySet<string> = new Set(["codex", "claudeAgent", "cursor", "grok"]);
export const API_KEY_METHOD = "api-key";

/** A change the person just made to an account. */
export type AccountEdit = Partial<Pick<ServerProviderEntry, "enabled" | "displayName">>;

/** Such a change while it shows ahead of the host's list. */
export interface ShownEdit {
  readonly edit: AccountEdit;
  /** Requests for this account the host has not answered yet. */
  readonly waiting: number;
  /** The host's entry when the last answer came: the next newer one is the truth, whatever it says. */
  readonly answered: ServerProviderEntry | null;
}

/** Whether the shown edit has done its job: the list carries it, a newer entry replaced it, or the account is gone. */
export const editLanded = (e: ServerProviderEntry | undefined, shown: ShownEdit): boolean =>
  e === undefined || (shown.waiting === 0 && (carriesEdit(e, shown.edit) || shown.answered !== e));

/** The edit without the part the host refused; a later change to the same field stays. */
export function withoutRefused(shown: ShownEdit, refused: AccountEdit, entry: ServerProviderEntry | null): ShownEdit {
  const { enabled, displayName } = shown.edit;
  return {
    edit: {
      ...(enabled === undefined || enabled === refused.enabled ? {} : { enabled }),
      ...(displayName === undefined || displayName === refused.displayName ? {} : { displayName }),
    },
    waiting: shown.waiting - 1,
    answered: entry,
  };
}

/** The entries with those changes applied; an entry nobody changed keeps its object. */
export function withAccountEdits(entries: ReadonlyArray<ServerProviderEntry>, edits: ReadonlyMap<string, ShownEdit>): ReadonlyArray<ServerProviderEntry> {
  if (edits.size === 0) return entries;
  return entries.map((e) => {
    const edit = edits.get(e.instanceId)?.edit;
    return edit === undefined || carriesEdit(e, edit) ? e : { ...e, ...edit };
  });
}

/** Whether the host's entry already says what the edit asked for. */
export const carriesEdit = (e: ServerProviderEntry, edit: AccountEdit): boolean =>
  (edit.enabled === undefined || edit.enabled === e.enabled) && (edit.displayName === undefined || edit.displayName === e.displayName);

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

/** The provider order that makes `instanceId` the first account of its provider; other providers keep their places. */
export function orderWithDefault(
  entries: ReadonlyArray<ServerProviderEntry>,
  instanceId: string,
  order: ReadonlyArray<string>,
): string[] {
  const ids = fullProviderOrder(entries, order);
  const entry = entries.find((e) => e.instanceId === instanceId);
  const first = entry ? accountsOf(entries, entry, { order })[0] : undefined;
  return first ? moveProvider(ids, instanceId, ids.indexOf(first.instanceId)) : ids;
}

/** The provider order with an account one place up or down among its own accounts; null at the end of the list. */
export function orderWithMove(
  entries: ReadonlyArray<ServerProviderEntry>,
  instanceId: string,
  step: -1 | 1,
  order: ReadonlyArray<string>,
): string[] | null {
  const entry = entries.find((e) => e.instanceId === instanceId);
  if (!entry) return null;
  const accounts = accountsOf(entries, entry, { order });
  const neighbour = accounts[accounts.indexOf(entry) + step];
  if (!neighbour || neighbour.enabled !== entry.enabled) return null;
  const ids = fullProviderOrder(entries, order);
  return moveProvider(ids, instanceId, ids.indexOf(neighbour.instanceId));
}

/** The host edits that move an account one place among its own; null where it cannot go. The first place is the default,
 * so a move into or out of it changes the default too, which an API key or a paused account never becomes this way. */
export function moveEdits(
  entries: ReadonlyArray<ServerProviderEntry>,
  instanceId: string,
  step: -1 | 1,
  view: AccountView,
): ProviderAccountEdit[] | null {
  const entry = entries.find((e) => e.instanceId === instanceId);
  if (!entry) return null;
  const accounts = accountsOf(entries, entry, view);
  const at = accounts.indexOf(entry);
  const neighbour = accounts[at + step];
  if (!neighbour || neighbour.enabled !== entry.enabled) return null;
  // The rule keeps these below the others, whatever the saved order says.
  if (leftOut(entries, entry, view) !== leftOut(entries, neighbour, view)) return null;
  const next = accounts.map((a, i) => (i === at ? neighbour : i === at + step ? entry : a));
  const first = next[0];
  if (!first) return null;
  const order: ProviderAccountEdit = { kind: "set_order", instanceIds: next.map((a) => a.instanceId) };
  if (first === accounts[0]) return [order];
  return isPaused(first, view) || usesApiKey(first) ? null : [{ kind: "set_default", instanceId: first.instanceId }, order];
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

/** The account's purchased credits, or null when it has none or the host does not say. */
export function accountCredits(e: ServerProviderEntry) {
  const credits = e.usage?.credits;
  return credits && (credits.hasCredits || credits.unlimited) ? credits : null;
}

/** Limit resets the account can still spend. */
export const accountResetCredits = (e: ServerProviderEntry): number => e.usage?.resetCredits?.availableCount ?? 0;

/** Whether the host holds the account back now: cooling down after a limit, or closed. The list is not sent again when a
 * limit ends, so a stated end that has passed counts as over. */
export function heldBack(e: ServerProviderEntry, now: number): boolean {
  const health = e.accountHealth;
  if (health?.status !== "cooldown" && health?.status !== "closed") return false;
  return !(health.cooldownUntil !== undefined && Date.parse(health.cooldownUntil) <= now);
}

export const usesApiKey = (e: ServerProviderEntry): boolean => resolveProviderLoginState(e) === "api_key";

const canTakeOver = (e: ServerProviderEntry, current: string, model: string, now: number, view: AccountView) =>
  e.instanceId !== current && isStartableProviderEntry(e) && !isPaused(e, view) && !heldBack(e, now) &&
  e.probe.models.some((m) => m.slug === model || m.aliases?.includes(model) === true);

/** The next account a limited thread can move to: ready to run, not known to be out of room, not billed per use, and
 * offering the model. */
export function nextOpenAccount(
  accounts: ReadonlyArray<ServerProviderEntry>,
  current: string,
  model: string,
  now: number,
  view: AccountView = NO_ACCOUNT_VIEW,
): ServerProviderEntry | null {
  return accounts.find((e) => canTakeOver(e, current, model, now, view) && !usesApiKey(e) && accountRemaining(e, now) !== 0) ?? null;
}

/** An account of the same provider that bills per use and can run the model: a way on only when the person picks it. */
export function paidAccount(accounts: ReadonlyArray<ServerProviderEntry>, current: string, model: string, now: number, view: AccountView): ServerProviderEntry | null {
  return accounts.find((e) => canTakeOver(e, current, model, now, view) && usesApiKey(e)) ?? null;
}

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
  if (usesApiKey(first) && chosenDefault(first.driver, view) !== first.instanceId) return selection;
  return first.probe.models.some((m) => m.slug === selection.model || m.aliases?.includes(selection.model) === true) ? { ...selection, instanceId: first.instanceId } : selection;
}

/**
 * An account that already holds the sign-in "e" just finished. "certain" when the host says so. Otherwise the address, plan
 * and kind match, which two workspaces of one person can also do, so the person decides. No address is never a match.
 */
export function duplicateAccountOf(entries: ReadonlyArray<ServerProviderEntry>, e: ServerProviderEntry): { readonly entry: ServerProviderEntry; readonly certain: boolean } | null {
  const stated = e.accountHealth?.duplicateOfInstanceId;
  const original = stated === undefined ? undefined : entries.find((x) => x.instanceId === stated);
  if (original) return { entry: original, certain: true };
  const email = e.probe.auth.email?.trim().toLowerCase();
  if (!email) return null;
  const same = entries.find((x) =>
    x.instanceId !== e.instanceId && x.driver === e.driver && x.probe.auth.status === "authenticated" &&
    x.probe.auth.email?.trim().toLowerCase() === email &&
    (x.probe.auth.label ?? "") === (e.probe.auth.label ?? "") && (x.probe.auth.type ?? "") === (e.probe.auth.type ?? ""));
  return same ? { entry: same, certain: false } : null;
}
