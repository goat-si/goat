// What a person can do with the accounts of one provider, and what a change looks like before the host answers it. Loaded
// with the screens that offer it; which account is the default is in accounts.ts.
import type { ProviderAccountEdit } from "@goat2/contracts-rs";
import { NO_ACCOUNT_VIEW, accountRemaining, accountsOf, fullProviderOrder, heldBack, isPaused, leftOut, modelLimited, usesApiKey, type AccountView } from "./accounts.ts";
import { isStartableProviderEntry } from "./defaultSelection.ts";
import { isProbeChecking, moveProvider } from "./view.ts";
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

/** The account's purchased credits, or null when it has none or the host does not say. */
export function accountCredits(e: ServerProviderEntry) {
  const credits = e.usage?.credits;
  return credits && (credits.hasCredits || credits.unlimited) ? credits : null;
}

/** Limit resets the account can still spend. */
export const accountResetCredits = (e: ServerProviderEntry): number => e.usage?.resetCredits?.availableCount ?? 0;

const canTakeOver = (e: ServerProviderEntry, current: string, model: string, now: number, view: AccountView) =>
  e.instanceId !== current && isStartableProviderEntry(e) && !isPaused(e, view) && !heldBack(e, now) && !modelLimited(e, model, now) && !isProbeChecking(e.probe) &&
  e.probe.models.some((m) => m.slug === model || m.aliases?.includes(model) === true);

/** The next account a limited thread can move to: signed in with a plan, not known to be out of room or spending credits,
 * and offering the model. */
export function nextOpenAccount(
  accounts: ReadonlyArray<ServerProviderEntry>,
  current: string,
  model: string,
  now: number,
  view: AccountView = NO_ACCOUNT_VIEW,
): ServerProviderEntry | null {
  return accounts.find((e) => canTakeOver(e, current, model, now, view) && !usesApiKey(e) &&
    e.probe.auth.status === "authenticated" && e.accountHealth?.status !== "credits_active" && accountRemaining(e, now) !== 0) ?? null;
}

/** An account of the same provider that bills per use and can run the model: a way on only when the person picks it. */
export function paidAccount(accounts: ReadonlyArray<ServerProviderEntry>, current: string, model: string, now: number, view: AccountView): ServerProviderEntry | null {
  return accounts.find((e) => canTakeOver(e, current, model, now, view) && usesApiKey(e)) ?? null;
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
