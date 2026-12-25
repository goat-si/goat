// Settings > Providers lists one row per provider: its accounts share the row, grouped by the rule the account cards and
// the model picker use (accounts.ts accountGroupKey), so a registry agent keeps a row of its own. Pure, so it is tested
// without React.
import type { useWebT } from "../i18n/index.ts";
import { accountGroupKey, accountsOf, fullProviderOrder, isPaused, type AccountView } from "./accounts.ts";
import { heldStatus } from "./accountHealth.tsx";
import { isUnserved, matches, moveProvider, providerState, rowLine, title, titleParts, type Dot } from "./view.ts";
import type { ServerProviderEntry } from "./wire.ts";

export interface ProviderGroup {
  /** The driver, or the instance id of a registry agent. */
  readonly key: string;
  /** "Codex"; a provider with one account keeps that account's name, "Codex · Personal". */
  readonly name: string;
  /** Every account that has a card on the provider's page, the default first. */
  readonly members: ReadonlyArray<ServerProviderEntry>;
  /** The members the person added: what the row counts and sums up. Never empty. */
  readonly accounts: ReadonlyArray<ServerProviderEntry>;
}

/** The rows of the list, each at the place of its first added account ("added": view.ts addedProviders). */
export function providerGroups(entries: ReadonlyArray<ServerProviderEntry>, added: ReadonlyArray<ServerProviderEntry>, view: AccountView): ProviderGroup[] {
  const listed = new Set(added.map((e) => e.instanceId));
  const firsts = new Map<string, ServerProviderEntry>();
  for (const e of added) if (!firsts.has(accountGroupKey(e))) firsts.set(accountGroupKey(e), e);
  return [...firsts].map(([key, first]) => {
    const members = first.driver === "acpRegistry" ? [first] : accountsOf(entries, first, view, { withBuiltIn: true });
    const accounts = members.filter((e) => listed.has(e.instanceId));
    return { key, name: accounts.length > 1 ? titleParts(first).name : title(first), members, accounts };
  });
}

/** The account a row opens: the first one that takes work, else the first one. */
export const primaryAccount = (group: ProviderGroup, view: AccountView): ServerProviderEntry | undefined =>
  group.accounts.find((e) => !isPaused(e, view)) ?? group.accounts[0];

export const groupMatches = (group: ProviderGroup, query: string): boolean =>
  group.name.toLowerCase().includes(query.trim().toLowerCase()) || group.accounts.some((e) => matches(e, query));

/** The row's dot and state. Ready while any account that is on is ready; otherwise the first one that needs something
 * speaks for the provider. "count" is null for a single account, whose row also names its plan. */
export function groupStatus(t: ReturnType<typeof useWebT>, group: ProviderGroup, view: AccountView, now: number): { readonly dot: Dot; readonly word: string; readonly count: number | null } {
  const states = group.accounts.map((e) => {
    const held = heldStatus(t, e, view, now);
    const state = providerState(e);
    return { e, dot: (held ?? state).dot, word: held?.word ?? state.word, line: held?.word ?? rowLine(e) };
  });
  const [only] = states;
  if (states.length === 1 && only) return { dot: only.dot, word: only.line, count: null };
  const active = states.filter((s) => !isPaused(s.e, view));
  const shown = active.find((s) => s.dot === "green") ?? active.find((s) => s.dot !== "grey") ?? active[0];
  return { dot: shown?.dot ?? "grey", word: shown?.word ?? t("providers.account.paused"), count: states.length };
}

/** The saved order with one row moved to another place: all of its accounts move as one block and keep their order in
 * it, which on an older host is what numbers them. Null when the row stays where it is. */
export function moveGroup(groups: ReadonlyArray<ProviderGroup>, entries: ReadonlyArray<ServerProviderEntry>, order: ReadonlyArray<string>, key: string, toIndex: number): { readonly order: string[]; readonly position: number } | null {
  const keys = groups.map((g) => g.key);
  const next = moveProvider(keys, key, toIndex);
  if (next.every((k, i) => k === keys[i])) return null;
  const at = new Map(fullProviderOrder(entries, order).map((id, i) => [id, i] as const));
  const place = (e: ServerProviderEntry) => at.get(e.instanceId) ?? at.size;
  const byKey = new Map(groups.map((g) => [g.key, g.members] as const));
  return {
    order: next.flatMap((k) => [...(byKey.get(k) ?? [])].sort((a, b) => place(a) - place(b)).map((e) => e.instanceId)),
    position: next.indexOf(key) + 1,
  };
}

/** The account the page shows, and what it was opened for. */
export interface OpenAccount {
  /** The instance the address names, if any. */
  readonly wanted: string | undefined;
  readonly id: string;
  readonly key: string;
  /** Chosen for the person because the address names no account the list has. */
  readonly landed: boolean;
}

/** Which account the page shows. "before" is the last answer: while the address stays the same, its account stays open
 * even when a switch or a new default changes the row, and a deleted one hands over to the same provider's next account.
 * "settled": the machine's settings are here, so its default account is known. */
export function openAccount({ entries, groups, hidden, view, wanted, before, settled, fallback }: {
  readonly entries: ReadonlyArray<ServerProviderEntry>;
  readonly groups: ReadonlyArray<ProviderGroup>;
  readonly hidden: ReadonlyArray<string>;
  readonly view: AccountView;
  readonly wanted: string | undefined;
  readonly before: OpenAccount | null;
  readonly settled: boolean;
  readonly fallback: ServerProviderEntry | undefined;
}): { readonly entry: ServerProviderEntry; readonly open: OpenAccount } | null {
  const answer = (entry: ServerProviderEntry | undefined, landed: boolean) =>
    entry ? { entry, open: { wanted, id: entry.instanceId, key: accountGroupKey(entry), landed } } : null;
  const named = wanted === undefined ? undefined : groups.flatMap((g) => g.members).find((e) => e.instanceId === wanted);
  if (named) return answer(named, false);
  if (before !== null && before.wanted === wanted) {
    // The host lists a switched-off account before the page has marked it as kept, so no row may have it for a moment.
    const same = entries.find((e) => e.instanceId === before.id && !isUnserved(e) && (e.enabled || !hidden.includes(e.instanceId)));
    if (same) return answer(same, before.landed);
    const group = groups.find((g) => g.key === before.key);
    if (group) return answer(primaryAccount(group, view), before.landed);
  }
  return answer(settled && groups[0] ? primaryAccount(groups[0], view) : fallback, true);
}
