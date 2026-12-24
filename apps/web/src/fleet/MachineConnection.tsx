import "../i18n/groups/settings.ts";
import { useState, useSyncExternalStore } from "react";
import type { HostClient } from "../host/client.ts";
import type { MachineStatus } from "@goat2/contracts-rs";
import type { CommandBody, CommandResult } from "../host/wire.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useWebLocale, useWebT } from "../i18n/index.ts";
import { HostErrorText } from "../i18n/HostErrorText.tsx";
import { getClientSettings } from "../hooks/useSettings";
import { formatFullTimestamp } from "../timestampFormat.ts";

class PendingStore {
  private keys = new Set<string>();
  private listeners = new Set<() => void>();
  subscribe = (fn: () => void) => { this.listeners.add(fn); return () => { this.listeners.delete(fn); }; };
  has = (key: string) => this.keys.has(key);
  set(key: string, value: boolean) { if (value) this.keys.add(key); else this.keys.delete(key); for (const fn of this.listeners) fn(); }
}
const stores = new WeakMap<HostClient, PendingStore>();
function storeFor(client: HostClient) { let store = stores.get(client); if (!store) { store = new PendingStore(); stores.set(client, store); } return store; }

type Action = CommandBody<"set_machine_enabled"> | CommandBody<"retry_machine">;
export function MachineConnection({ status, live, send, store: suppliedStore, compact = false }: { readonly status: MachineStatus; readonly live: boolean; readonly send: (action: Action) => Promise<CommandResult>; readonly store?: PendingStore; readonly compact?: boolean }) {
  const t = useWebT();
  const [localStore] = useState(() => new PendingStore());
  const store = suppliedStore ?? localStore;
  const key = status.machine.nodeId;
  const pending = useSyncExternalStore(store.subscribe, () => store.has(key), () => false);
  const [error, setError] = useState<{ key: string; message: string } | null>(null);
  const [selectedKey, setSelectedKey] = useState(key);
  if (selectedKey !== key) {
    setSelectedKey(key);
    setError(null);
  }
  const link = status.link;
  const retry = live && status.enabled !== false && link !== undefined && (link.phase === "idle" || link.phase === "reconnecting") && (status.state === "offline" || status.state === "online" || status.state === "goat_off");
  const run = async (action: Action) => {
    if (store.has(key) || !live) return;
    store.set(key, true); setError(null);
    try {
      const result = await send(action);
      setError(result.ok ? null : {
        key,
        message: result.error?.reason === "identity_changed"
          ? t("fleet.security.identityChanged")
          : result.error?.reason === "machine_not_found"
            ? t("fleet.security.machineNotFound")
            : result.error?.message ?? t("app.hostRefused"),
      });
    }
    catch {
      // Inline cleanup as finally did, also when reporting the error throws (React Compiler cannot lower finally).
      try { setError({ key, message: t("app.hostRefused") }); }
      catch (reportError) { store.set(key, false); throw reportError; }
    }
    store.set(key, false);
  };
  if (!live) return null;
  const compactButtonStyle = compact
    ? {
        flexShrink: 0,
        height: 26,
        minHeight: 26,
        paddingBlock: 0,
        paddingInline: 8,
        whiteSpace: "nowrap" as const,
      }
    : undefined;
  return (
    <div
      onClick={(event) => event.stopPropagation()}
      data-machine-connection-compact={compact ? "" : undefined}
      style={{
        display: "flex",
        gap: compact ? 5 : 6,
        alignItems: "center",
        flexWrap: compact ? "nowrap" : "wrap",
        ...(compact ? { flexShrink: 0, whiteSpace: "nowrap" } : {}),
      }}
    >
      {compact ? null : <MachineConnectionStatus status={status} />}
      {status.enabled === undefined ? null : (
        <button type="button" role="switch" className="goat2-switch-pill" aria-label={t("fleet.machineConnection.enabled", { name: status.machine.name })}
          aria-checked={status.enabled} disabled={!live || pending}
          style={compactButtonStyle}
          onClick={() => void run({ type: "set_machine_enabled", machine: status.machine, enabled: !status.enabled })}>
          {status.enabled ? t("fleet.machineConnection.on") : t("fleet.machineConnection.off")}
        </button>
      )}
      {retry ? (
        <button type="button" className="goat2-btn goat2-btn--sm" data-machine-retry="" disabled={pending}
          style={compactButtonStyle}
          onClick={() => void run({ type: "retry_machine", machine: status.machine })}>
          {t("fleet.machineConnection.retryNow")}
        </button>
      ) : null}
      {error?.key === key ? (
        <span
          role="alert"
          style={compact ? { minWidth: 0, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap", maxWidth: 140 } : undefined}
        >
          <HostErrorText message={error.message} />
        </span>
      ) : null}
    </div>
  );
}
export function MachineConnectionStatus({ status }: { readonly status: MachineStatus }) {
  const t = useWebT();
  const locale = useWebLocale();
  const link = status.link;
  const phase = status.enabled === false ? null
    : link?.phase === "connecting" ? t("settings.channels.status.connecting")
    : link?.phase === "reconnecting" ? t("common.machinesStatusReconnecting") : null;
  const reason = link?.reason === "unreachable" ? t("fleet.machineConnection.unreachable")
    : link?.reason === "timeout" ? t("fleet.machineConnection.timeout")
    : link?.reason === "refused" ? t("fleet.machineConnection.refused")
    : link?.reason === "disconnected" ? t("fleet.machineConnection.disconnected") : null;
  const date = link?.retryAt === undefined ? null : new Date(link.retryAt);
  const retryTime = date !== null && Number.isFinite(date.getTime()) ? formatFullTimestamp(date.toISOString(), getClientSettings().timestampFormat, locale) : null;
  return status.enabled !== false && (phase || reason) ? (
    <span>{phase}{phase && reason ? ": " : ""}{reason}{retryTime ? ` · ${t("fleet.machineConnection.retryAt", { time: retryTime })}` : ""}</span>
  ) : null;
}

export function HostMachineConnection({ status, live, compact = false }: { readonly status: MachineStatus; readonly live: boolean; readonly compact?: boolean }) {
  const client = useOptionalHostClient();
  if (client === null) return null;
  return <MachineConnection status={status} live={live} compact={compact} store={storeFor(client)} send={(action) => { if (client.getSnapshot().connection !== "open") return Promise.reject(new Error("disconnected")); return client.command(action); }} />;
}
