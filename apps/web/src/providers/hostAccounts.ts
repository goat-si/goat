// The account settings a host keeps itself (host_status.multiAccountSettings): each provider's default account, the order
// of the others, the paused ones, and the policy for work that names no account. Pure state: what the host last said, with
// the person's changes shown on top until the host answers them. useProviderOrder feeds and saves it.
import type { HostSettings, ProviderAccountEdit, ProviderAccounts, RunningSessionSwitchPolicy } from "@goat2/contracts-rs";

export interface AccountPrefs {
  /** The chosen default account per driver; a driver without one uses its built-in account. */
  readonly defaults: Readonly<Record<string, string>>;
  readonly order: Readonly<Record<string, readonly string[]>>;
  readonly paused: Readonly<Record<string, readonly string[]>>;
}

export interface AccountPolicy {
  readonly automaticAccountSwitching: boolean;
  readonly excludeApiKeysFromAutoSwitch: boolean;
  readonly codexAllowExtraCredits: boolean;
  /** Off is "passive only": limits come from normal use, never from a request GOAT sends to check them. */
  readonly claudeOAuthUsageChecks: boolean;
  readonly runningSessionSwitchPolicy: RunningSessionSwitchPolicy;
}

export interface AccountSettings { readonly prefs: AccountPrefs; readonly policy: AccountPolicy }

/** What the settings feed says. The host leaves a setting out while it is at its default. */
export const readAccountSettings = (s: HostSettings): AccountSettings => ({
  prefs: { defaults: s.driverDefaultAccounts ?? {}, order: s.providerAccountOrder ?? {}, paused: s.pausedAccounts ?? {} },
  policy: {
    automaticAccountSwitching: s.automaticAccountSwitching ?? false,
    excludeApiKeysFromAutoSwitch: s.excludeApiKeysFromAutoSwitch ?? true,
    codexAllowExtraCredits: s.codexAllowExtraCredits ?? false,
    claudeOAuthUsageChecks: s.claudeOAuthUsageChecks ?? false,
    runningSessionSwitchPolicy: s.runningSessionSwitchPolicy ?? "ask",
  },
});

export type AccountChange =
  | { readonly kind: "accounts"; readonly driver: string; readonly edits: readonly ProviderAccountEdit[] }
  | { readonly kind: "policy"; readonly patch: Partial<AccountPolicy> };

export interface HostAccountsState {
  readonly key: string;
  readonly live: AccountSettings | null;
  /** Changes the host has not answered, oldest first. */
  readonly pending: ReadonlyArray<{ readonly id: number; readonly change: AccountChange }>;
  /** The machine answered that it is too old for account edits. */
  readonly outdated: boolean;
}

export const NO_HOST_ACCOUNTS: HostAccountsState = { key: "", live: null, pending: [], outdated: false };

export type HostAccountsAction =
  | { readonly type: "frame"; readonly key: string; readonly settings: HostSettings | null }
  | { readonly type: "sent"; readonly key: string; readonly id: number; readonly change: AccountChange }
  /** The host took one edit and says what the driver's accounts are now. */
  | { readonly type: "accounts"; readonly key: string; readonly value: ProviderAccounts }
  /** The change has its answer: the settings hold what was taken, a refused one just goes. */
  | { readonly type: "settled"; readonly key: string; readonly id: number; readonly took: boolean }
  | { readonly type: "outdated"; readonly key: string };

export function hostAccountsReducer(state: HostAccountsState, action: HostAccountsAction): HostAccountsState {
  if (action.type === "frame") {
    const live = action.settings === null ? null : readAccountSettings(action.settings);
    if (state.key !== action.key) return { key: action.key, live, pending: [], outdated: false };
    // Most settings frames change something else; keeping the state then spares every reader a render.
    return JSON.stringify(live) === JSON.stringify(state.live) ? state : { ...state, live };
  }
  // An answer for a machine that is no longer shown says nothing here.
  if (state.key !== action.key) return state;
  switch (action.type) {
    case "sent": return { ...state, pending: [...state.pending, { id: action.id, change: action.change }] };
    case "accounts": return state.live ? { ...state, live: { ...state.live, prefs: withAnswer(state.live.prefs, action.value) } } : state;
    case "settled": {
      const mine = state.pending.find((p) => p.id === action.id);
      const live = action.took && mine?.change.kind === "policy" && state.live ? { ...state.live, policy: { ...state.live.policy, ...mine.change.patch } } : state.live;
      return { ...state, live, pending: state.pending.filter((p) => p.id !== action.id) };
    }
    case "outdated": return { ...state, outdated: true, pending: [] };
  }
}

/** What to show: the host's settings with the unanswered changes on top; null while they are unknown. */
export function shownAccountSettings(state: HostAccountsState): AccountSettings | null {
  if (state.live === null) return null;
  return state.pending.reduce<AccountSettings>((shown, { change }) =>
    change.kind === "policy" ? { ...shown, policy: { ...shown.policy, ...change.patch } }
      : { ...shown, prefs: change.edits.reduce((prefs, edit) => withEdit(prefs, change.driver, edit), shown.prefs) }, state.live);
}

function withEdit(prefs: AccountPrefs, driver: string, edit: ProviderAccountEdit): AccountPrefs {
  switch (edit.kind) {
    case "set_default": return { ...prefs, defaults: { ...prefs.defaults, [driver]: edit.instanceId } };
    case "set_order": return { ...prefs, order: { ...prefs.order, [driver]: edit.instanceIds } };
    case "set_paused": {
      const others = (prefs.paused[driver] ?? []).filter((id) => id !== edit.instanceId);
      return { ...prefs, paused: { ...prefs.paused, [driver]: edit.paused ? [...others, edit.instanceId] : others } };
    }
    // The name is the provider list's; the page that renamed shows it.
    case "set_display_name": return prefs;
  }
}

const withAnswer = (prefs: AccountPrefs, a: ProviderAccounts): AccountPrefs => ({
  defaults: { ...prefs.defaults, [a.driver]: a.defaultInstanceId ?? a.driver },
  order: { ...prefs.order, [a.driver]: a.order },
  paused: { ...prefs.paused, [a.driver]: a.paused },
});
