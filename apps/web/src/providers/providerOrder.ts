import { useLatestRef } from "../lib/useLatest.ts";
// The person's provider order (host setting `providerOrder`, goat-si/goat#4257): Settings > Providers reads and saves it
// for the machine the settings scope names; the model picker's rail reads this machine's.
//
// A saved order shows at once and stays until the host's settings frame carries it. A frame that repeats an order this
// screen saved a moment earlier (two quick moves) is an echo and leaves the newest one on screen; any other new order
// (another window or device) wins. A refused save puts the host's order back. Reordering is off while the host's
// settings are unknown, while this machine is disconnected, and on a host whose settings frame has no `providerOrder`
// (a build before the setting, which would take the write and drop it).
//
// The same feed carries the account settings of a host that keeps them itself (hostAccounts.ts). Those edits go to the
// host one entry at a time (patch_provider_accounts), so two windows changing different accounts both keep their change.
import { useEffect, useReducer, useRef, useState, useSyncExternalStore } from "react";
import type { HostSettings, MachineRef, ProviderAccountEdit } from "@goat2/contracts-rs";
import { confirmWithDialogFallback } from "../confirmDialog.ts";
import { hostStatusSubscriber } from "../host/hostStatusFlag.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import "../i18n/groups/providers.ts";
import { webT } from "../i18n/index.ts";
import { useSettingsMachineScope } from "../settings/settingsScopeContext.ts";
import { saveScopedHostSettings } from "../settings/scopedHostSettings.ts";
import { NO_ACCOUNT_VIEW, type AccountView } from "./accounts.ts";
import { orderWithDefault } from "./accountChanges.ts";
import type { ServerProviderEntry } from "./wire.ts";
import { NO_HOST_ACCOUNTS, hostAccountsReducer, shownAccountSettings, type AccountPolicy, type AccountPrefs } from "./hostAccounts.ts";

const NO_ORDER: readonly string[] = [];

export interface ProviderOrderState {
  /** Instance ids in the person's order; empty means the built-in order. */
  readonly order: readonly string[];
  /** Saves a new order and answers null, or the reason it was not saved. Null when it cannot be saved now. */
  readonly save: ((next: readonly string[]) => Promise<string | null>) | null;
  /** The account settings of a host that keeps them; null on an older host, where "order" decides and "enabled" pauses. */
  readonly accounts?: HostAccounts | null;
  /** The machine's settings are here and it has said whether it keeps account settings, so its default account is known. */
  readonly settled?: boolean;
}

export interface HostAccounts extends AccountPrefs {
  readonly policy: AccountPolicy;
  /** Sends one driver's edits in order and answers null, or why one was not taken. Null while disconnected. */
  readonly edit: ((driver: string, edits: readonly ProviderAccountEdit[]) => Promise<string | null>) | null;
  readonly savePolicy: ((patch: Partial<AccountPolicy>) => Promise<string | null>) | null;
}

type Order = readonly string[];
const sameOrder = (a: Order, b: Order) => a.length === b.length && a.every((id, i) => id === b[i]);

interface OrderState {
  /** The host's order for `key`; `order` null: that host has no providerOrder setting. */
  readonly live: { readonly key: string; readonly order: Order | null } | null;
  /** The newest order this screen saved and the earlier ones it saved since, whose frames are echoes. */
  readonly pending: { readonly key: string; readonly order: Order; readonly echoes: readonly Order[] } | null;
}

type OrderAction =
  | { readonly type: "frame"; readonly key: string; readonly settings: HostSettings | null }
  | { readonly type: "saved"; readonly key: string; readonly order: Order }
  | { readonly type: "refused"; readonly order: Order };

export function providerOrderReducer(state: OrderState, action: OrderAction): OrderState {
  switch (action.type) {
    case "frame": {
      if (action.settings === null) return { live: null, pending: null };
      const order = action.settings.providerOrder ?? null;
      const before = state.live?.key === action.key ? state.live.order : null;
      const pending = state.pending;
      const carriesPending = pending !== null && pending.key === action.key && order !== null && sameOrder(order, pending.order);
      // Another setting changed: keep what shows, unless the host now carries the pending order.
      if (order !== null && before !== null && sameOrder(order, before) && !carriesPending) return state;
      const keep =
        pending !== null && pending.key === action.key && order !== null && !carriesPending && pending.echoes.some((echo) => sameOrder(echo, order));
      return { live: { key: action.key, order }, pending: keep ? pending : null };
    }
    case "saved": {
      const earlier = state.pending?.key === action.key ? state.pending : null;
      return { ...state, pending: { key: action.key, order: action.order, echoes: earlier ? [...earlier.echoes, earlier.order] : [] } };
    }
    case "refused":
      if (state.pending === null) return state;
      if (state.pending.order === action.order) return { ...state, pending: null };
      // An earlier save the host refused never comes back as an echo.
      return { ...state, pending: { ...state.pending, echoes: state.pending.echoes.filter((echo) => echo !== action.order) } };
  }
}

const never = () => () => {};

/** `scoped`: follow the Settings machine scope (a remote machine's own order); `machine`: that machine's; otherwise this one's. */
export function useProviderOrder({ scoped, machine: other = null }: { scoped: boolean; machine?: MachineRef | null }): ProviderOrderState {
  const client = useOptionalHostClient();
  const scopeCtx = useSettingsMachineScope();
  const scope = scoped ? (scopeCtx?.scope ?? null) : null;
  const remote: MachineRef | null =
    scope?.kind === "environment" && !scope.isLocal && scope.online ? (scope.remoteMachine ?? null) : scoped ? null : other;
  const blocked =
    scope !== null &&
    (scope.kind === "loading" || scope.kind === "unavailable" || (scope.kind === "environment" && !scope.isLocal && remote === null));
  const key = blocked ? "" : remote ? `remote:${remote.nodeId}` : "local";
  const remoteRef = useLatestRef(remote);

  const [state, dispatch] = useReducer(providerOrderReducer, { live: null, pending: null });
  const [accountsState, dispatchAccounts] = useReducer(hostAccountsReducer, NO_HOST_ACCOUNTS);
  const flagSubscribe =
    client && typeof client.watchHostStatus === "function"
      ? hostStatusSubscriber(client)
      : client && typeof client.subscribe === "function"
        ? client.subscribe
        : never;
  const flag = useSyncExternalStore(
    flagSubscribe,
    () => (typeof client?.multiAccountSettings === "function" ? client.multiAccountSettings() : false),
  );
  // The flag is unknown while the link is down; what the host said before stands until it says otherwise.
  const [keepsAccounts, setKeepsAccounts] = useState(flag);
  if (flag !== null && flag !== keepsAccounts) setKeepsAccounts(flag);
  const sends = useRef<{ last: number; queue: Promise<unknown> }>({ last: 0, queue: Promise.resolve() });
  // This machine's link to its host: a local feed keeps its last frame while disconnected, so saving waits for it.
  const [connected, setConnected] = useState(true);
  // oxlint-disable-next-line goat/react-effect-budget -- subscribes to the scoped machine's host settings feed for providerOrder
  useEffect(() => {
    if (!client || key === "") return;
    const onSettings = (settings: HostSettings | null) => {
      dispatch({ type: "frame", key, settings });
      dispatchAccounts({ type: "frame", key, settings });
    };
    const machine = remoteRef.current;
    if (machine) {
      if (typeof client.watchMachineSettings !== "function") return;
      return client.watchMachineSettings(machine, (feed) => onSettings(feed.status === "live" ? feed.settings : null));
    }
    if (typeof client.watchSettings !== "function") return;
    const stopSettings = client.watchSettings(onSettings);
    const subscribeConn =
      typeof client.subscribeConnection === "function"
        ? client.subscribeConnection
        : typeof client.subscribe === "function"
          ? client.subscribe
          : null;
    if (!subscribeConn || typeof client.getSnapshot !== "function") return stopSettings;
    const sync = () => setConnected(client.getSnapshot().connection === "open");
    sync();
    const stopConnection = subscribeConn(sync);
    return () => {
      stopConnection();
      stopSettings();
    };
  }, [client, key]);

  const live = state.live !== null && state.live.key === key ? state.live : null;
  const pending = state.pending !== null && state.pending.key === key ? state.pending : null;
  const order = pending?.order ?? live?.order ?? NO_ORDER;
  const canSave = client !== null && live !== null && live.order !== null && (remote !== null || connected);
  const save = canSave && other === null
    ? async (next: readonly string[]): Promise<string | null> => {
        const sent = [...next];
        dispatch({ type: "saved", key, order: sent });
        const outcome = await saveScopedHostSettings(client, scoped ? scopeCtx : null, { providerOrder: sent });
        if (outcome.ok) return null;
        dispatch({ type: "refused", order: sent });
        return outcome.error;
      }
    : null;

  const shown = keepsAccounts && accountsState.key === key && !accountsState.outdated ? shownAccountSettings(accountsState) : null;
  const canEdit = client !== null && (remote !== null || connected);
  // One at a time and in order: the second click may build on what the first one changes.
  const inTurn = <T,>(send: () => Promise<T>): Promise<T> => {
    const next = sends.current.queue.then(send);
    sends.current.queue = next.catch(() => undefined);
    return next;
  };
  const policy = shown?.policy.runningSessionSwitchPolicy;
  const edit: HostAccounts["edit"] = canEdit
    ? async (driver: string, edits: readonly ProviderAccountEdit[]): Promise<string | null> => {
        const id = ++sends.current.last;
        dispatchAccounts({ type: "sent", key, id, change: { kind: "accounts", driver, edits } });
        // A host that names affected threads takes move_threads, so an older one never gets an edit it does not know.
        const waiting: { to: string; count: number }[] = [];
        const refused = await inTurn(async () => {
          for (const one of edits) {
            // Each click is a new request. Every edit states the result it wants, so one that ran twice changes nothing,
            // while a kept key would replay the answer from before a later edit.
            const r = await client.command({ type: "patch_provider_accounts", driver, edit: one, ...(remote ? { machine: remote } : {}) });
            if (!r.ok) {
              if (r.error?.reason === "remote_outdated") dispatchAccounts({ type: "outdated", key });
              return r.error?.message ?? webT("providers.port.refused");
            }
            const answer = r.value?.providerAccounts;
            if (!answer) continue;
            dispatchAccounts({ type: "accounts", key, value: answer });
            if (one.kind === "set_default" && answer.affectedThreads) waiting.push({ to: one.instanceId, count: answer.affectedThreads });
          }
          return null;
        }).catch((error: unknown) => (error instanceof Error ? error.message : String(error)));
        dispatchAccounts({ type: "settled", key, id, took: refused === null });
        const last = waiting.at(-1);
        // With the policy "restart" the host moves them already.
        if (refused !== null || !last || policy !== "ask") return refused;
        const move = await confirmWithDialogFallback(webT("providers.policy.movePrompt", { count: last.count }), {
          labels: { confirm: webT("providers.policy.runningRestart"), cancel: webT("providers.policy.runningKeep") },
        });
        return move && edit ? edit(driver, [{ kind: "move_threads", instanceId: last.to }]) : null;
      }
    : null;
  const savePolicy = canEdit && other === null
    ? async (patch: Partial<AccountPolicy>): Promise<string | null> => {
        const id = ++sends.current.last;
        dispatchAccounts({ type: "sent", key, id, change: { kind: "policy", patch } });
        const outcome = await inTurn(() => saveScopedHostSettings(client, scoped ? scopeCtx : null, patch))
          .catch((error: unknown) => ({ ok: false as const, error: error instanceof Error ? error.message : String(error) }));
        dispatchAccounts({ type: "settled", key, id, took: outcome.ok });
        return outcome.ok ? null : outcome.error;
      }
    : null;

  return { order, save, settled: live !== null && keepsAccounts !== null, accounts: shown ? { ...shown.prefs, policy: shown.policy, edit, savePolicy } : null };
}

/** The accounts a picker shows: this machine's, or another machine's when it is known which. "setDefault" makes an account
 * its provider's default there and answers null or why not; null where that cannot be saved. */
export function useAccountView({ elsewhere, machine }: { readonly elsewhere: boolean; readonly machine: MachineRef | null }): {
  readonly view: AccountView;
  readonly setDefault: ((entries: ReadonlyArray<ServerProviderEntry>, entry: ServerProviderEntry) => Promise<string | null>) | null;
  readonly edit: HostAccounts["edit"];
} {
  const state = useProviderOrder({ scoped: false, machine: elsewhere ? machine : null });
  if (elsewhere && machine === null) return { view: NO_ACCOUNT_VIEW, setDefault: null, edit: null };
  const accounts = state.accounts ?? null;
  const edit = accounts?.edit ?? null;
  const save = elsewhere || accounts ? null : state.save;
  return {
    view: state,
    edit,
    setDefault: edit ? (_entries, entry) => edit(entry.driver, [{ kind: "set_default", instanceId: entry.instanceId }])
      : save ? (entries, entry) => save(orderWithDefault(entries, entry.instanceId, state.order)) : null,
  };
}
