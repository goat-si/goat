// Machine-scoped settings context and sentence picker (P1: Settings change only the machine the app is connected to).
// Adapted from GOAT 1 SettingsScopeContext.tsx, SettingsScopeSentence.tsx, and settingsScope.ts (@916b5ccc1b2, MIT;
// see docs/PROVENANCE.md). Stays hidden until host_status.remoteSettings === true and at least two machines exist
// (or a previously chosen machine was removed from the fleet).
import {
  createContext,
  useContext,
  useEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import type { FleetMachine, FleetSnapshot, MachineRef, MachineState } from "@goat2/contracts-rs";
import { findLocalFleetMachine } from "../fleet/localMachine.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { Chevron, FAINT, INK, LINE, MUTED, text } from "../providers/ui.tsx";

export const ALL_ENVIRONMENTS_VALUE = "__all__";

/** Device-local or host-only settings routes where the machine scope sentence stays hidden. */
export const SETTINGS_DEVICE_ONLY_PATHS: ReadonlySet<string> = new Set([
  "/settings/appearance",
  "/settings/keybindings",
  "/settings/snap-shot",
  "/settings/voice",
  "/settings/machines",
  "/settings/account",
  "/settings/about",
  "/settings/developer",
  "/settings/channels",
  "/settings/archived",
  "/settings/projects",
  "/settings/routines",
  "/settings/secrets",
  "/settings/permissions",
  "/settings/goat-bot",
  "/settings/notifications",
]);

/** Pages that configure exactly one machine at a time (no "All environments" option; v1 _chat.settings.providers.tsx). */
export const SETTINGS_SINGLE_ENVIRONMENT_PATHS: ReadonlySet<string> = new Set([
  "/settings/providers",
  // Device settings live in the connected host's <dataDir>/device/config.json, one machine at a time.
  "/settings/devices",
]);

export interface SettingsScopeMachine {
  readonly nodeId: string;
  readonly name: string;
  readonly ref: MachineRef;
  readonly isLocal: boolean;
  readonly online: boolean;
  readonly state: MachineState;
}

export type ResolvedSettingsMachineScope =
  | {
      readonly kind: "all";
      readonly label: "All environments";
      readonly machines: readonly SettingsScopeMachine[];
      readonly onlineMachines: readonly SettingsScopeMachine[];
      readonly localMachine: SettingsScopeMachine | null;
    }
  | {
      readonly kind: "environment";
      readonly label: string;
      readonly machine: SettingsScopeMachine | null;
      readonly isLocal: boolean;
      readonly online: boolean;
      readonly remoteMachine: MachineRef | null;
    }
  | {
      readonly kind: "loading";
      readonly label: string;
      readonly pendingMachineId: string;
    }
  | {
      readonly kind: "unavailable";
      readonly label: string;
      readonly message: string;
      readonly missingMachineId: string;
    };

export interface SettingsMachineScopeContextValue {
  readonly pathname: string;
  readonly visible: boolean;
  readonly remoteSettingsSupported: boolean | null;
  readonly singleEnvironment: boolean;
  readonly deviceOnly: boolean;
  readonly machines: readonly SettingsScopeMachine[];
  readonly selectedMachineId: string | null;
  readonly scope: ResolvedSettingsMachineScope;
  readonly selectMachine: (nodeId: string | null) => void;
}

const DEFAULT_LOCAL_SCOPE: ResolvedSettingsMachineScope = Object.freeze({
  kind: "environment",
  label: "This machine",
  machine: null,
  isLocal: true,
  online: true,
  remoteMachine: null,
});

function toScopeMachine(machine: FleetMachine, localNodeId: string | null): SettingsScopeMachine {
  const ref: MachineRef = machine.status.machine;
  const isLocal = localNodeId !== null && ref.nodeId === localNodeId;
  const state = machine.status.state;
  const label = ref.name.trim() || ref.nodeId;
  return {
    nodeId: ref.nodeId,
    name: label,
    ref: { nodeId: ref.nodeId, name: label },
    isLocal,
    online: state === "online",
    state,
  };
}

export function listSettingsScopeMachines(
  snapshot: FleetSnapshot | null,
): readonly SettingsScopeMachine[] {
  if (!snapshot || snapshot.machines.length === 0) return [];
  const local = findLocalFleetMachine(snapshot);
  const localNodeId = local?.status.machine.nodeId ?? null;
  const all = snapshot.machines.map((machine) => toScopeMachine(machine, localNodeId));
  const localEntry = all.find((machine) => machine.isLocal) ?? null;
  const remoteEntries = all.filter((machine) => !machine.isLocal);
  return localEntry ? [localEntry, ...remoteEntries] : all;
}

export function resolveSettingsMachineScope(input: {
  readonly pathname: string;
  readonly selectedMachineId: string | null;
  readonly machines: readonly SettingsScopeMachine[];
  readonly fleetLoaded: boolean;
  readonly remoteSettingsSupported: boolean | null;
}): {
  readonly visible: boolean;
  readonly singleEnvironment: boolean;
  readonly deviceOnly: boolean;
  readonly scope: ResolvedSettingsMachineScope;
} {
  const deviceOnly = SETTINGS_DEVICE_ONLY_PATHS.has(input.pathname);
  const singleEnvironment = SETTINGS_SINGLE_ENVIRONMENT_PATHS.has(input.pathname);
  const localMachine = input.machines.find((machine) => machine.isLocal) ?? null;
  const localScope: ResolvedSettingsMachineScope = localMachine
    ? {
        kind: "environment",
        label: localMachine.name,
        machine: localMachine,
        isLocal: true,
        online: true,
        remoteMachine: null,
      }
    : DEFAULT_LOCAL_SCOPE;

  // Device-only settings pages always stay hidden and local-only.
  if (deviceOnly) {
    return {
      visible: false,
      singleEnvironment,
      deviceOnly,
      scope: localScope,
    };
  }

  const trimmedSelection = input.selectedMachineId?.trim() || null;

  if (trimmedSelection !== null) {
    const matched = input.machines.find((machine) => machine.nodeId === trimmedSelection) ?? null;
    if (matched && matched.isLocal) {
      return {
        visible: input.remoteSettingsSupported === true && input.machines.length >= 2,
        singleEnvironment,
        deviceOnly,
        scope: {
          kind: "environment",
          label: matched.name,
          machine: matched,
          isLocal: true,
          online: matched.online,
          remoteMachine: null,
        },
      };
    }

    // Non-local or not-yet-resolved explicit selection: NEVER silently fall back to the local host.
    if (input.remoteSettingsSupported === false) {
      return {
        visible: false,
        singleEnvironment,
        deviceOnly,
        scope: {
          kind: "unavailable",
          label: matched?.name ?? "Unavailable selection",
          message:
            "This host runs an older GOAT 2; update it to manage settings on another machine.",
          missingMachineId: trimmedSelection,
        },
      };
    }

    if (input.remoteSettingsSupported === null) {
      return {
        visible: false,
        singleEnvironment,
        deviceOnly,
        scope: {
          kind: "loading",
          label: matched?.name ?? "Selected environment",
          pendingMachineId: trimmedSelection,
        },
      };
    }

    // remoteSettingsSupported === true:
    if (matched) {
      return {
        visible: true,
        singleEnvironment,
        deviceOnly,
        scope: {
          kind: "environment",
          label: matched.name,
          machine: matched,
          isLocal: false,
          online: matched.online,
          remoteMachine: matched.ref,
        },
      };
    }

    if (!input.fleetLoaded) {
      return {
        visible: false,
        singleEnvironment,
        deviceOnly,
        scope: {
          kind: "loading",
          label: "Selected environment",
          pendingMachineId: trimmedSelection,
        },
      };
    }

    return {
      visible: true,
      singleEnvironment,
      deviceOnly,
      scope: {
        kind: "unavailable",
        label: "Unavailable selection",
        message: "This environment is no longer available.",
        missingMachineId: trimmedSelection,
      },
    };
  }

  // No explicit machine selected: older host or unknown capability stays hidden and targets local.
  if (input.remoteSettingsSupported !== true) {
    return {
      visible: false,
      singleEnvironment,
      deviceOnly,
      scope: localScope,
    };
  }

  // Once the host confirms remoteSettings capability, wait for the fleet snapshot before choosing
  // local vs remote vs All environments so a remote-only fleet never briefly mounts local-only UI.
  if (!input.fleetLoaded) {
    return {
      visible: false,
      singleEnvironment,
      deviceOnly,
      scope: {
        kind: "loading",
        label: singleEnvironment ? "Loading environment" : "All environments",
        pendingMachineId: "",
      },
    };
  }

  if (singleEnvironment) {
    const primary =
      localMachine ??
      input.machines.find((machine) => machine.online) ??
      input.machines[0] ??
      null;
    if (!primary) {
      return {
        visible: false,
        singleEnvironment,
        deviceOnly,
        scope: DEFAULT_LOCAL_SCOPE,
      };
    }
    return {
      visible: input.machines.length >= 2 || !primary.isLocal,
      singleEnvironment,
      deviceOnly,
      scope: {
        kind: "environment",
        label: primary.name,
        machine: primary,
        isLocal: primary.isLocal,
        online: primary.online,
        remoteMachine: primary.isLocal ? null : primary.ref,
      },
    };
  }

  if (input.machines.length >= 2) {
    return {
      visible: true,
      singleEnvironment,
      deviceOnly,
      scope: {
        kind: "all",
        label: "All environments",
        machines: input.machines,
        onlineMachines: input.machines.filter((machine) => machine.online),
        localMachine,
      },
    };
  }

  const onlyMachine = input.machines[0] ?? null;
  if (onlyMachine && !onlyMachine.isLocal) {
    return {
      visible: true,
      singleEnvironment,
      deviceOnly,
      scope: {
        kind: "environment",
        label: onlyMachine.name,
        machine: onlyMachine,
        isLocal: false,
        online: onlyMachine.online,
        remoteMachine: onlyMachine.ref,
      },
    };
  }

  return {
    visible: false,
    singleEnvironment,
    deviceOnly,
    scope: localScope,
  };
}

const SettingsMachineScopeContext = createContext<SettingsMachineScopeContextValue | null>(null);

export function SettingsScopeProvider({
  pathname,
  selectedMachineId,
  onSelectMachine,
  children,
}: {
  readonly pathname: string;
  readonly selectedMachineId: string | null;
  readonly onSelectMachine: (nodeId: string | null) => void;
  readonly children: ReactNode;
}) {
  const client = useOptionalHostClient();
  const [remoteSettingsSupported, setRemoteSettingsSupported] = useState<boolean | null>(() =>
    client && typeof client.hasRemoteSettingsCapability === "function" && client.hasRemoteSettingsCapability()
      ? true
      : null,
  );
  const [fleetSnapshot, setFleetSnapshot] = useState<FleetSnapshot | null>(null);
  const [fleetLoaded, setFleetLoaded] = useState(false);

  // oxlint-disable-next-line goat/react-effect-budget -- subscribe to HostClient remoteSettings capability and live fleet snapshot
  useEffect(() => {
    if (!client) {
      setRemoteSettingsSupported(null);
      setFleetSnapshot(null);
      setFleetLoaded(false);
      return;
    }
    setRemoteSettingsSupported(
      typeof client.hasRemoteSettingsCapability === "function" && client.hasRemoteSettingsCapability()
        ? true
        : null,
    );
    setFleetSnapshot(null);
    setFleetLoaded(false);
    const stopCapability =
      typeof client.watchRemoteSettingsCapability === "function"
        ? client.watchRemoteSettingsCapability((enabled) => {
            setRemoteSettingsSupported(enabled);
          })
        : () => {};
    const stopFleet =
      typeof client.watchFleet === "function"
        ? client.watchFleet((feed) => {
            if (feed.snapshot !== null) {
              setFleetSnapshot(feed.snapshot);
              setFleetLoaded(true);
            } else if (feed.unavailable !== null) {
              setFleetLoaded(true);
            }
          })
        : () => {};
    return () => {
      stopCapability();
      stopFleet();
    };
  }, [client]);

  const machines = listSettingsScopeMachines(fleetSnapshot);
  const resolved = resolveSettingsMachineScope({
    pathname,
    selectedMachineId,
    machines,
    fleetLoaded,
    remoteSettingsSupported,
  });

  const value: SettingsMachineScopeContextValue = {
    pathname,
    visible: resolved.visible,
    remoteSettingsSupported,
    singleEnvironment: resolved.singleEnvironment,
    deviceOnly: resolved.deviceOnly,
    machines,
    selectedMachineId,
    scope: resolved.scope,
    selectMachine: onSelectMachine,
  };

  return (
    <SettingsMachineScopeContext.Provider value={value}>
      {children}
    </SettingsMachineScopeContext.Provider>
  );
}

export function useSettingsMachineScope(): SettingsMachineScopeContextValue | null {
  return useContext(SettingsMachineScopeContext);
}

/** GOAT 1 SettingsScopeSentence (@916b5ccc1b2): "Applying settings on [Mac B]" / "Applying settings across [All environments]". */
export function SettingsScopeSentence({
  compact = false,
}: {
  readonly compact?: boolean;
} = {}) {
  const ctx = useSettingsMachineScope();
  const [open, setOpen] = useState(false);
  const rootRef = useRef<HTMLDivElement | null>(null);

  // oxlint-disable-next-line goat/react-effect-budget -- close scope menu on outside pointerdown or Escape key while open
  useEffect(() => {
    if (!open) return;
    const onPointerDown = (event: MouseEvent) => {
      if (rootRef.current && event.target instanceof Node && !rootRef.current.contains(event.target)) {
        setOpen(false);
      }
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") setOpen(false);
    };
    document.addEventListener("mousedown", onPointerDown);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("mousedown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [open]);

  if (!ctx || !ctx.visible) return null;

  const { scope, machines, singleEnvironment, selectMachine } = ctx;
  const preposition = scope.kind === "all" ? "Applying settings across" : "Applying settings on";
  const triggerLabel = scope.label;
  const isSelectedOffline = scope.kind === "environment" && !scope.online;

  return (
    <div
      ref={rootRef}
      data-settings-scope-sentence=""
      style={{
        alignItems: "center",
        display: "flex",
        flexWrap: "wrap",
        gap: 6,
        paddingInline: compact ? 0 : 12,
        position: "relative",
        ...text(13, MUTED),
      }}
    >
      <span>{preposition}</span>
      <button
        type="button"
        aria-haspopup="menu"
        aria-expanded={open}
        aria-label={`Machine scope: ${triggerLabel}`}
        data-settings-scope-trigger=""
        onClick={() => setOpen((prev) => !prev)}
        style={{
          alignItems: "center",
          backgroundColor: "var(--goat2-surface, #FFFFFF)",
          border: `1px solid ${LINE}`,
          borderRadius: 6,
          cursor: "pointer",
          display: "inline-flex",
          gap: 6,
          padding: "3px 8px",
          ...text(13, INK, 500),
        }}
      >
        <span>{triggerLabel}</span>
        {isSelectedOffline ? (
          <span data-settings-scope-offline="" style={text(11, MUTED)}>
            Offline
          </span>
        ) : null}
        <Chevron open={open} />
      </button>

      {open ? (
        <div
          role="menu"
          aria-label="Machine scope"
          data-settings-scope-menu=""
          style={{
            backgroundColor: "var(--goat2-surface, #FFFFFF)",
            border: `1px solid ${LINE}`,
            borderRadius: 8,
            boxShadow: "0 8px 24px rgba(0, 0, 0, 0.10)",
            display: "flex",
            flexDirection: "column",
            gap: 2,
            left: compact ? 0 : 12,
            minWidth: 220,
            padding: 4,
            position: "absolute",
            top: "calc(100% + 4px)",
            zIndex: 50,
          }}
        >
          {!singleEnvironment ? (
            <button
              type="button"
              role="menuitemradio"
              aria-checked={scope.kind === "all"}
              data-settings-scope-option="all"
              onClick={() => {
                selectMachine(null);
                setOpen(false);
              }}
              style={{
                all: "unset",
                alignItems: "center",
                backgroundColor:
                  scope.kind === "all" ? "var(--goat2-row-selected, #E9E9E9)" : "transparent",
                borderRadius: 6,
                boxSizing: "border-box",
                cursor: "pointer",
                display: "flex",
                justifyContent: "space-between",
                padding: "6px 8px",
                width: "100%",
                ...text(13, INK, scope.kind === "all" ? 500 : undefined),
              }}
            >
              <span>All environments</span>
            </button>
          ) : null}
          {machines.map((machine) => {
            const checked =
              scope.kind === "environment" && scope.machine?.nodeId === machine.nodeId;
            return (
              <button
                key={machine.nodeId}
                type="button"
                role="menuitemradio"
                aria-checked={checked}
                data-settings-scope-option={machine.nodeId}
                onClick={() => {
                  selectMachine(machine.nodeId);
                  setOpen(false);
                }}
                style={{
                  all: "unset",
                  alignItems: "center",
                  backgroundColor: checked ? "var(--goat2-row-selected, #E9E9E9)" : "transparent",
                  borderRadius: 6,
                  boxSizing: "border-box",
                  cursor: "pointer",
                  display: "flex",
                  gap: 10,
                  justifyContent: "space-between",
                  padding: "6px 8px",
                  width: "100%",
                  ...text(13, INK, checked ? 500 : undefined),
                }}
              >
                <span
                  style={{
                    minWidth: 0,
                    overflow: "hidden",
                    textOverflow: "ellipsis",
                    whiteSpace: "nowrap",
                  }}
                >
                  {machine.name}
                </span>
                {!machine.online ? (
                  <span style={{ flexShrink: 0, ...text(11, FAINT) }}>Offline</span>
                ) : machine.isLocal ? (
                  <span style={{ flexShrink: 0, ...text(11, FAINT) }}>This machine</span>
                ) : null}
              </button>
            );
          })}
        </div>
      ) : null}

      {scope.kind === "unavailable" ? (
        <span role="status" data-settings-scope-unavailable="" style={text(12, MUTED)}>
          {scope.message}
        </span>
      ) : null}
    </div>
  );
}
