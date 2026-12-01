// Identity alerts and machine pairing actions (lane R-E over R-D's contract, goat2 980f163058d + 3a9b73bc40e): the host
// raises an identity alert when a Pen node's mesh hello is refused (FleetSnapshot.alerts, kind "identity"). The alert
// carries no peer strings: machine.nodeId is the refused Pen node id, the name is always "Unknown machine", label and
// detail are fixed host text, and holder (when present) is the machine this host already bound to the device id it
// claimed. Actions are derived from the kind (FleetAlert.action stays absent): with a holder, "Trust this machine"
// sends trust_machine; without one the recovery is "Forget device" on the replaced machine's own row (forget_machine).
// Both ask first through the app-root ConfirmDialogHost (lane neon 8a5139c3d6). It is a security notice, so it is red
// (v1 FleetConsole ALERT_DOT destructive), never needs-you blue (owner 2026-11-30).
import { useCallback, useMemo, useSyncExternalStore, type CSSProperties } from "react";
import type { FleetAlert, FleetSnapshot } from "@goat2/contracts-rs";
import { confirmDialog } from "@v1/surfaces";
import { useClient } from "../host/HostProvider.tsx";
import type { HostClient } from "../host/client.ts";
import type { CommandResult } from "../host/wire.ts";

export const SECURITY_RED = "var(--goat2-danger-strong, #DC2626)";
const FONT = '"SF Pro", system-ui, sans-serif';
const INK = "var(--goat2-ink, #0D0D0D)";
const MUTED = "var(--goat2-muted, #5D5D5D)";
const t = (size: number, line: number, color: string, weight?: number): CSSProperties => ({
  boxSizing: "border-box", color, fontFamily: FONT, fontSize: size, lineHeight: `${line}px`,
  ...(weight === undefined ? {} : { fontWeight: weight, fontVariationSettings: `"wght" ${weight}` }),
});

const NO_ALERTS: readonly FleetAlert[] = [];
/** The host's identity alerts (sorted by key on the host); the same array while the snapshot is the same. */
export function identityAlerts(snapshot: FleetSnapshot | null): readonly FleetAlert[] {
  const alerts = snapshot?.alerts;
  if (alerts === undefined || alerts.length === 0) return NO_ALERTS;
  const identity = alerts.filter((alert) => alert.kind === "identity");
  return identity.length === alerts.length ? alerts : identity;
}

export function trustQuestion(alert: FleetAlert): string | null {
  const holder = alert.holder;
  if (holder === undefined) return null;
  return `Trust this machine as "${holder.name}"?\n`
    + `An unknown machine (Pen node ${alert.machine.nodeId}) says it is ${holder.name} (device ${holder.nodeId}). `
    + `If you trust it, it takes over that device: the machine paired as ${holder.name} now loses its link and its threads here, `
    + `and is refused when it connects again.\nOnly do this if you replaced or reinstalled ${holder.name}.`;
}

export function forgetQuestion(name: string): string {
  return `Forget "${name}"?\nGOAT drops this device's pairing and its link; its threads leave this list until it connects again. `
    + "For 5 minutes only the same machine can pair as this device again.";
}

/** What a refused command says to the person; null when it went through. */
export function commandMessage(result: CommandResult): string | null {
  if (result.ok) return null;
  const error = result.error;
  if (error?.reason === "identity_changed") return "The machine's claim changed meanwhile. Check the alert again before deciding.";
  if (error?.reason === "machine_not_found") return "That machine is no longer known to this host.";
  return error?.message ?? "The host did not take this.";
}

export interface MachineActions {
  /** Ask, then send trust_machine for an identity alert with a holder. */
  readonly trust: (alert: FleetAlert) => void;
  /** Ask, then send forget_machine for a machine row (its device id). */
  readonly forget: (machine: { readonly nodeId: string; readonly name: string }) => void;
  /** Keys in flight: an alert's key, or "forget:<device id>". */
  readonly pending: ReadonlySet<string>;
  /** The last refusal per key. */
  readonly errors: ReadonlyMap<string, string>;
}

export const forgetKey = (nodeId: string) => `forget:${nodeId}`;

interface ActionState { readonly pending: ReadonlySet<string>; readonly errors: ReadonlyMap<string, string> }
/** One store per host client, so Fleet and Settings › Machines show the same request in flight and the same refusal. */
class ActionStore {
  private state: ActionState = { pending: new Set(), errors: new Map() };
  private readonly listeners = new Set<() => void>();
  readonly get = (): ActionState => this.state;
  readonly subscribe = (listener: () => void) => { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; };
  update(next: (s: ActionState) => ActionState) {
    const state = next(this.state);
    if (state === this.state) return;
    this.state = state;
    for (const listener of this.listeners) listener();
  }
}
const stores = new WeakMap<HostClient, ActionStore>();
function storeFor(client: HostClient): ActionStore {
  let store = stores.get(client);
  if (store === undefined) { store = new ActionStore(); stores.set(client, store); }
  return store;
}
const withPending = (s: ActionState, key: string, on: boolean): ActionState => {
  const pending = new Set(s.pending);
  if (on) pending.add(key); else pending.delete(key);
  return { ...s, pending };
};
const withError = (s: ActionState, key: string, message: string | null): ActionState => {
  if (message === null && !s.errors.has(key)) return s;
  const errors = new Map(s.errors);
  if (message === null) errors.delete(key); else errors.set(key, message);
  return { ...s, errors };
};

export function useMachineActions(): MachineActions {
  const client = useClient();
  const store = storeFor(client);
  const { pending, errors } = useSyncExternalStore(store.subscribe, store.get, store.get);
  const run = useCallback((key: string, question: string, send: () => Promise<CommandResult>) => {
    void confirmDialog(question, { variant: "destructive" }).then(async (confirmed) => {
      // Asked twice (Fleet and Settings) while the first is in flight: the one request already covers it.
      if (!confirmed || store.get().pending.has(key)) return;
      store.update((s) => withPending(withError(s, key, null), key, true));
      const message = commandMessage(await send());
      // Success needs no line: the next fleet snapshot drops the alert or shows the machine offline.
      store.update((s) => withError(withPending(s, key, false), key, message));
    });
  }, [store]);
  const trust = useCallback((alert: FleetAlert) => {
    const question = trustQuestion(alert);
    const holder = alert.holder;
    if (question === null || holder === undefined) return;
    run(alert.key, question, () => client.command({ type: "trust_machine", penNodeId: alert.machine.nodeId, deviceId: holder.nodeId }));
  }, [client, run]);
  const forget = useCallback((machine: { readonly nodeId: string; readonly name: string }) => {
    run(forgetKey(machine.nodeId), forgetQuestion(machine.name), () => client.command({ type: "forget_machine", nodeId: machine.nodeId }));
  }, [client, run]);
  return useMemo(() => ({ trust, forget, pending, errors }), [trust, forget, pending, errors]);
}

const BUTTON: CSSProperties = {
  all: "unset", alignItems: "center", backgroundColor: "var(--goat2-surface, #FFFFFF)", borderRadius: 8, boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
  boxSizing: "border-box", cursor: "pointer", display: "flex", flexShrink: 0, height: 28, paddingInline: 10, ...t(12, 16, INK, 500),
};

/** One identity alert: what the host refused, the machine it named, and the one next step. */
export function IdentityAlertCard(props: {
  readonly alert: FleetAlert;
  readonly actions: MachineActions;
  /** Without a holder the recovery is on the replaced machine's own row: open Settings › Machines (Fleet only). */
  readonly onOpenSettings?: (() => void) | undefined;
}) {
  const { alert, actions } = props;
  const holder = alert.holder;
  const busy = actions.pending.has(alert.key);
  const error = actions.errors.get(alert.key);
  return (
    <div data-identity-alert={alert.key} role="group" aria-label={`${alert.label}: ${alert.detail}`}
      style={{ alignItems: "start", backgroundColor: "var(--goat2-surface, #FFFFFF)", borderRadius: 12, boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset", boxSizing: "border-box", display: "flex", gap: 10, paddingBlock: 12, paddingInline: 14 }}>
      <div aria-hidden style={{ backgroundColor: SECURITY_RED, borderRadius: 999, flexShrink: 0, height: 7, marginTop: 6, width: 7 }} />
      <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 2, minWidth: 0 }}>
        <div style={t(13, 18, INK, 500)}>{alert.label}</div>
        <div style={t(12, 16, MUTED)}>{alert.detail}</div>
        <div style={t(12, 16, MUTED)}>
          {holder !== undefined
            ? `It says it is ${holder.name}. Trust it only if you replaced or reinstalled ${holder.name}.`
            : "To let it in, forget the device it replaced (or one you no longer use) on that machine's row in Machine settings."}
        </div>
        {error === undefined ? null : <div role="alert" style={t(12, 16, SECURITY_RED)}>{error}</div>}
      </div>
      {holder !== undefined
        ? <button type="button" disabled={busy} onClick={() => actions.trust(alert)} style={{ ...BUTTON, opacity: busy ? 0.5 : 1 }}>Trust this machine</button>
        : props.onOpenSettings === undefined ? null
          : <button type="button" onClick={props.onOpenSettings} style={BUTTON}>Machine settings…</button>}
    </div>
  );
}

/** Fleet's health warning: every identity alert, above the graph (Table) or under the header (Analysis). */
export function IdentityAlertList(props: { readonly alerts: readonly FleetAlert[]; readonly actions: MachineActions; readonly onOpenSettings: (alert: FleetAlert) => void }) {
  if (props.alerts.length === 0) return null;
  return (
    <section aria-label="Security alerts" data-fleet-security="" style={{ display: "flex", flexDirection: "column", gap: 8 }}>
      {props.alerts.map((alert) => <IdentityAlertCard key={alert.key} alert={alert} actions={props.actions} onOpenSettings={() => props.onOpenSettings(alert)} />)}
    </section>
  );
}
