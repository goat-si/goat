// The accounts of one provider: every instance of a driver, numbered in the person's provider order (host setting
// providerOrder). The first account that is on is the default (#1): the picker opens on it and its logo carries no
// number. This is the one place that decides numbering and the default, so a host that later states them itself changes
// only this file. A registry agent is one provider each, never an account of another agent.
import { resolveProviderLoginState } from "@goat2/client";
import { isStartableProviderEntry } from "./defaultSelection.ts";
import { addedProviders, isUnserved, moveProvider } from "./view.ts";
import type { ServerProviderEntry } from "./wire.ts";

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
  order: ReadonlyArray<string>,
  { withBuiltIn = false }: { readonly withBuiltIn?: boolean } = {},
): ServerProviderEntry[] {
  const key = accountGroupKey(e);
  const at = new Map(fullProviderOrder(entries, order).map((id, i) => [id, i] as const));
  return entries
    .filter((x) => accountGroupKey(x) === key && (isAccount(x) || (withBuiltIn && !isUnserved(x))))
    .sort((a, b) => Number(b.enabled) - Number(a.enabled) || (at.get(a.instanceId) ?? 0) - (at.get(b.instanceId) ?? 0));
}

/** 1 for the default account, 2 and up for the others; undefined when the provider has a single account. */
export function accountIndexOf(
  entries: ReadonlyArray<ServerProviderEntry>,
  instanceId: string,
  order: ReadonlyArray<string>,
): number | undefined {
  const entry = entries.find((e) => e.instanceId === instanceId);
  if (!entry) return undefined;
  const accounts = accountsOf(entries, entry, order);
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
  const first = entry ? accountsOf(entries, entry, order)[0] : undefined;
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
  const accounts = accountsOf(entries, entry, order);
  const neighbour = accounts[accounts.indexOf(entry) + step];
  if (!neighbour || neighbour.enabled !== entry.enabled) return null;
  const ids = fullProviderOrder(entries, order);
  return moveProvider(ids, instanceId, ids.indexOf(neighbour.instanceId));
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

/** Fields the multi-account host adds to the provider list (PR 1 contract); absent on a host without them. */
type AccountUsage = NonNullable<ServerProviderEntry["usage"]> & {
  readonly credits?: { readonly hasCredits: boolean; readonly unlimited: boolean; readonly balance?: string | null };
  readonly resetCredits?: { readonly availableCount: number };
};
type AccountEntry = ServerProviderEntry & {
  readonly accountHealth?: { readonly status: "open" | "cooldown" | "creditsActive" | "closed"; readonly duplicateOfInstanceId?: string };
};
const usageOf = (e: ServerProviderEntry): AccountUsage | undefined => e.usage;
const healthOf = (e: AccountEntry) => e.accountHealth;

/** The account's purchased credits, or null when it has none or the host does not say. */
export function accountCredits(e: ServerProviderEntry) {
  const credits = usageOf(e)?.credits;
  return credits && (credits.hasCredits || credits.unlimited) ? credits : null;
}

/** Limit resets the account can still spend. */
export const accountResetCredits = (e: ServerProviderEntry): number => usageOf(e)?.resetCredits?.availableCount ?? 0;

/** Whether the host holds the account back now: cooling down after a limit, or closed by the provider. */
const heldBack = (e: ServerProviderEntry): boolean => { const s = healthOf(e)?.status; return s === "cooldown" || s === "closed"; };

export const usesApiKey = (e: ServerProviderEntry): boolean => resolveProviderLoginState(e) === "api_key";

/** The next account a limited thread can move to: ready to run, not known to be out of room, not billed per use, and
 * offering the model. */
export function nextOpenAccount(
  accounts: ReadonlyArray<ServerProviderEntry>,
  current: string,
  model: string,
  now: number,
): ServerProviderEntry | null {
  return accounts.find((e) =>
    e.instanceId !== current && isStartableProviderEntry(e) && !heldBack(e) && !usesApiKey(e) && accountRemaining(e, now) !== 0 &&
    e.probe.models.some((m) => m.slug === model || m.aliases?.includes(model) === true)) ?? null;
}

/**
 * An account that already holds the sign-in "e" just finished. "certain" when the host says so. Otherwise the address, plan
 * and kind match, which two workspaces of one person can also do, so the person decides. No address is never a match.
 */
export function duplicateAccountOf(entries: ReadonlyArray<ServerProviderEntry>, e: ServerProviderEntry): { readonly entry: ServerProviderEntry; readonly certain: boolean } | null {
  const stated = healthOf(e)?.duplicateOfInstanceId;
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
