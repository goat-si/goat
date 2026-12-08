import { useLatestRef } from "../lib/useLatest.ts";
// The person's provider order (host setting `providerOrder`, goat-si/goat#4257): Settings > Providers reads and saves it
// for the machine the settings scope names; the model picker's rail reads this machine's.
//
// A saved order shows at once and stays until the host's settings frame carries it. A frame that repeats an order this
// screen saved a moment earlier (two quick moves) is an echo and leaves the newest one on screen; any other new order
// (another window or device) wins. A refused save puts the host's order back. Reordering is off while the host's
// settings are unknown, while this machine is disconnected, and on a host whose settings frame has no `providerOrder`
// (a build before the setting, which would take the write and drop it).
import { useEffect, useReducer, useState } from "react";
import type { HostSettings, MachineRef } from "@goat2/contracts-rs";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useSettingsMachineScope } from "../settings/settingsScope.tsx";
import { saveScopedHostSettings } from "../settings/scopedHostSettings.ts";

const NO_ORDER: readonly string[] = [];

export interface ProviderOrderState {
  /** Instance ids in the person's order; empty means the built-in order. */
  readonly order: readonly string[];
  /** Saves a new order and answers null, or the reason it was not saved. Null when it cannot be saved now. */
  readonly save: ((next: readonly string[]) => Promise<string | null>) | null;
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

/** `scoped`: follow the Settings machine scope (a remote machine's own order); otherwise this machine's. */
export function useProviderOrder({ scoped }: { scoped: boolean }): ProviderOrderState {
  const client = useOptionalHostClient();
  const scopeCtx = useSettingsMachineScope();
  const scope = scoped ? (scopeCtx?.scope ?? null) : null;
  const remote: MachineRef | null =
    scope?.kind === "environment" && !scope.isLocal && scope.online ? (scope.remoteMachine ?? null) : null;
  const blocked =
    scope !== null &&
    (scope.kind === "loading" || scope.kind === "unavailable" || (scope.kind === "environment" && !scope.isLocal && remote === null));
  const key = blocked ? "" : remote ? `remote:${remote.nodeId}` : "local";
  const remoteRef = useLatestRef(remote);

  const [state, dispatch] = useReducer(providerOrderReducer, { live: null, pending: null });
  // This machine's link to its host: a local feed keeps its last frame while disconnected, so saving waits for it.
  const [connected, setConnected] = useState(true);
  // oxlint-disable-next-line goat/react-effect-budget -- subscribes to the scoped machine's host settings feed for providerOrder
  useEffect(() => {
    if (!client || key === "") return;
    const machine = remoteRef.current;
    if (machine) {
      if (typeof client.watchMachineSettings !== "function") return;
      return client.watchMachineSettings(machine, (feed) => dispatch({ type: "frame", key, settings: feed.status === "live" ? feed.settings : null }));
    }
    if (typeof client.watchSettings !== "function") return;
    const stopSettings = client.watchSettings((settings) => dispatch({ type: "frame", key, settings }));
    if (typeof client.subscribe !== "function" || typeof client.getSnapshot !== "function") return stopSettings;
    const sync = () => setConnected(client.getSnapshot().connection === "open");
    sync();
    const stopConnection = client.subscribe(sync);
    return () => {
      stopConnection();
      stopSettings();
    };
  }, [client, key]);

  const live = state.live !== null && state.live.key === key ? state.live : null;
  const pending = state.pending !== null && state.pending.key === key ? state.pending : null;
  const order = pending?.order ?? live?.order ?? NO_ORDER;
  const canSave = client !== null && live !== null && live.order !== null && (remote !== null || connected);
  const save = canSave
    ? async (next: readonly string[]): Promise<string | null> => {
        const sent = [...next];
        dispatch({ type: "saved", key, order: sent });
        const outcome = await saveScopedHostSettings(client, scoped ? scopeCtx : null, { providerOrder: sent });
        if (outcome.ok) return null;
        dispatch({ type: "refused", order: sent });
        return outcome.error;
      }
    : null;

  return { order, save };
}
