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
import type { FleetMachine, FleetSnapshot, MachineRef } from "@goat2/contracts-rs";
import { findLocalFleetMachine } from "../fleet/localMachine.ts";
import { fleetMachineState, type FleetMachineState } from "../fleet/machineState.ts";
import { readyPoolOwner } from "../host/hostStatus.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { t, useWebLocale, useWebT, type WebLocale } from "../i18n/index.ts";
import { Chevron, FAINT, INK, LINE, MUTED, text } from "../providers/ui.tsx";
import { consumeEscape } from "../ui-state/escapeStack.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { SettingsFleetSvg, SettingsMachinesSvg } from "./settingsNavIcons.tsx";

/** Device-local or host-only settings routes where the machine scope sentence stays hidden. */
export const SETTINGS_DEVICE_ONLY_PATHS: ReadonlySet<string> = new Set([
  "/settings/appearance",
  "/settings/keybindings",
  "/settings/snap-shot",
  "/settings/voice",
  "/settings/fleet",
  "/settings/machines",
  "/settings/account",
  "/settings/about",
  "/settings/developer",
  "/settings/channels",
  "/settings/archived",
  "/settings/projects",
  "/settings/routines",
  "/settings/permissions",
  "/settings/goat-bot",
]);

/** Tabs ("path#tab") that never follow the selected machine although their page does: they show or change this app, or
 * (Archived) every machine's threads. Most were device-only pages of their own before the pages merged. */
export const SETTINGS_DEVICE_ONLY_TABS: ReadonlySet<string> = new Set([
  "/settings/general#shortcuts",
  "/settings/memory-storage#archived",
  "/settings/security-system#developer",
  "/settings/security-system#about",
]);

/** Pages that configure exactly one machine at a time (no "All environments" option; v1 _chat.settings.providers.tsx). */
export const SETTINGS_SINGLE_ENVIRONMENT_PATHS: ReadonlySet<string> = new Set([
  "/settings/providers",
  // Device settings live in the connected host's <dataDir>/device/config.json, one machine at a time.
  "/settings/devices",
  // Bots and their channels live on one machine (its bot store and Slack bridge), one machine at a time.
  "/settings/bots-channels",
  // Vault & Secrets live on one machine, one machine at a time.
  "/settings/secrets",
  // Security & System's secrets vault lives on one machine, one machine at a time.
  "/settings/security-system",
]);

export interface SettingsScopeMachine {
  readonly nodeId: string;
  readonly name: string;
  readonly ref: MachineRef;
  readonly isLocal: boolean;
  readonly online: boolean;
  readonly state: FleetMachineState;
}

export type ResolvedSettingsMachineScope =
  | {
      readonly kind: "all";
      readonly label: string;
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
  readonly tab?: string | undefined;
  readonly visible: boolean;
  readonly remoteSettingsSupported: boolean | null;
  readonly singleEnvironment: boolean;
  readonly deviceOnly: boolean;
  readonly machines: readonly SettingsScopeMachine[];
  readonly selectedMachineId: string | null;
  readonly scope: ResolvedSettingsMachineScope;
  readonly selectMachine: (nodeId: string | null) => void;
}

function defaultLocalScope(locale?: WebLocale): ResolvedSettingsMachineScope {
  return {
    kind: "environment",
    label: t("settings.scope.thisMachine", undefined, locale),
    machine: null,
    isLocal: true,
    online: true,
    remoteMachine: null,
  };
}

function toScopeMachine(machine: FleetMachine, localNodeId: string | null): SettingsScopeMachine {
  const ref: MachineRef = machine.status.machine;
  const isLocal = localNodeId !== null && ref.nodeId === localNodeId;
  // A machine switched Off here has no link, so its settings cannot be read (#4778).
  const state = fleetMachineState(machine.status);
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
  readonly tab?: string | undefined;
  readonly selectedMachineId: string | null;
  readonly machines: readonly SettingsScopeMachine[];
  readonly fleetLoaded: boolean;
  readonly remoteSettingsSupported: boolean | null;
  /** Ready Auto-Hub owner node id from host_status.poolOwner, when in a pooled fleet (#6827). */
  readonly poolHubNodeId?: string | null;
  /** Language for the labels and messages; the active one when omitted. */
  readonly locale?: WebLocale;
}): {
  readonly visible: boolean;
  readonly singleEnvironment: boolean;
  readonly deviceOnly: boolean;
  readonly scope: ResolvedSettingsMachineScope;
} {
  const tr = (key: Parameters<typeof t>[0]) => t(key, undefined, input.locale);
  const deviceOnly =
    SETTINGS_DEVICE_ONLY_PATHS.has(input.pathname) ||
    (input.tab !== undefined && SETTINGS_DEVICE_ONLY_TABS.has(input.pathname + "#" + input.tab));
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
    : defaultLocalScope(input.locale);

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
          label: matched?.name ?? tr("settings.scope.unavailableSelection"),
          message: tr("settings.scope.olderHost"),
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
          label: matched?.name ?? tr("settings.scope.selectedEnvironment"),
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
          label: tr("settings.scope.selectedEnvironment"),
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
        label: tr("settings.scope.unavailableSelection"),
        message: tr("settings.scope.noLongerAvailable"),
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
        label: singleEnvironment
          ? tr("settings.scope.loadingEnvironment")
          : tr("settings.scope.allEnvironments"),
        pendingMachineId: "",
      },
    };
  }

  if (singleEnvironment) {
    const hubDefault =
      input.pathname === "/settings/bots-channels" && input.poolHubNodeId
        ? input.machines.find((machine) => machine.nodeId === input.poolHubNodeId) ?? null
        : null;
    const primary =
      hubDefault ??
      localMachine ??
      input.machines.find((machine) => machine.online) ??
      input.machines[0] ??
      null;
    if (!primary) {
      return {
        visible: false,
        singleEnvironment,
        deviceOnly,
        scope: defaultLocalScope(input.locale),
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
        label: tr("settings.scope.allEnvironments"),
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
  tab,
  selectedMachineId,
  onSelectMachine,
  children,
}: {
  readonly pathname: string;
  readonly tab?: string | undefined;
  readonly selectedMachineId: string | null;
  readonly onSelectMachine: (nodeId: string | null) => void;
  readonly children: ReactNode;
}) {
  const client = useOptionalHostClient();
  const locale = useWebLocale();
  const [remoteSettingsSupported, setRemoteSettingsSupported] = useState<boolean | null>(() =>
    client && typeof client.hasRemoteSettingsCapability === "function" && client.hasRemoteSettingsCapability()
      ? true
      : null,
  );
  const [fleetSnapshot, setFleetSnapshot] = useState<FleetSnapshot | null>(null);
  const [fleetLoaded, setFleetLoaded] = useState(false);
  const [poolHubNodeId, setPoolHubNodeId] = useState<string | null>(null);

  // oxlint-disable-next-line goat/react-effect-budget -- subscribe to HostClient remoteSettings capability, host_status poolOwner and live fleet snapshot
  useEffect(() => {
    if (!client) {
      setRemoteSettingsSupported(null);
      setFleetSnapshot(null);
      setFleetLoaded(false);
      setPoolHubNodeId(null);
      return;
    }
    setRemoteSettingsSupported(
      typeof client.hasRemoteSettingsCapability === "function" && client.hasRemoteSettingsCapability()
        ? true
        : null,
    );
    setFleetSnapshot(null);
    setFleetLoaded(false);
    setPoolHubNodeId(null);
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
    const stopHostStatus =
      typeof client.watchHostStatus === "function"
        ? client.watchHostStatus((status) => {
            const owner = status ? readyPoolOwner(status) : null;
            setPoolHubNodeId(owner && owner !== "waiting" ? owner.nodeId : null);
          })
        : () => {};
    return () => {
      stopCapability();
      stopFleet();
      stopHostStatus();
    };
  }, [client]);

  const machines = listSettingsScopeMachines(fleetSnapshot);
  const resolved = resolveSettingsMachineScope({
    pathname,
    tab,
    selectedMachineId,
    machines,
    fleetLoaded,
    remoteSettingsSupported,
    poolHubNodeId,
    locale,
  });

  const value: SettingsMachineScopeContextValue = {
    pathname,
    tab,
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
  const webT = useWebT();
  const [open, setOpen] = useState(false);
  const rootRef = useRef<HTMLDivElement | null>(null);
  const triggerRef = useRef<HTMLButtonElement | null>(null);

  // oxlint-disable-next-line goat/react-effect-budget -- close scope menu on outside pointerdown or Escape/arrow keys while open
  useEffect(() => {
    if (!open) return;
    const onPointerDown = (event: MouseEvent) => {
      if (rootRef.current && event.target instanceof Node && !rootRef.current.contains(event.target)) {
        setOpen(false);
      }
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (isImeComposingEvent(event)) return;
      if (event.key === "Escape") {
        consumeEscape(event);
        setOpen(false);
        triggerRef.current?.focus();
        return;
      }
      if (
        event.key === "ArrowDown" ||
        event.key === "ArrowUp" ||
        event.key === "Home" ||
        event.key === "End"
      ) {
        const items = Array.from(
          rootRef.current?.querySelectorAll<HTMLButtonElement>('[data-settings-scope-option]') ?? [],
        );
        if (items.length === 0) return;
        event.preventDefault();
        const activeIdx = items.indexOf(document.activeElement as HTMLButtonElement);
        let nextIdx = 0;
        if (event.key === "ArrowDown") nextIdx = activeIdx >= 0 ? (activeIdx + 1) % items.length : 0;
        else if (event.key === "ArrowUp") nextIdx = activeIdx >= 0 ? (activeIdx - 1 + items.length) % items.length : items.length - 1;
        else if (event.key === "End") nextIdx = items.length - 1;
        items[nextIdx]?.focus();
      }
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
  // Another machine says so in the picker itself; this machine carries the same tag as its menu row.
  const remoteSelected = scope.kind === "environment" && !scope.isLocal;
  const localTag = scope.kind === "environment" && scope.isLocal && scope.machine !== null ? webT("settings.scope.thisMachine") : null;
  const triggerLabel = remoteSelected ? webT("settings.scope.remoteMachine", { machine: scope.label }) : scope.label;
  const TriggerGlyph = scope.kind === "all" ? SettingsFleetSvg : SettingsMachinesSvg;
  // The sentence template holds the machine picker at {machine}, so each language orders the words itself.
  const sentence = webT(scope.kind === "all" ? "settings.scope.applyingAcross" : "settings.scope.applyingOn");
  const machineAt = sentence.indexOf("{machine}");
  const beforePicker = (machineAt >= 0 ? sentence.slice(0, machineAt) : sentence).trim();
  const afterPicker = machineAt >= 0 ? sentence.slice(machineAt + "{machine}".length).trim() : "";
  const isSelectedOffline = scope.kind === "environment" && !scope.online;
  // A machine switched Off here (#4778) says so; only an unreachable one reads Offline.
  const unreachableLabel = (state: FleetMachineState | undefined) =>
    webT(state === "switched_off" ? "settings.scope.switchedOff" : "settings.scope.offline");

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
      {beforePicker ? <span>{beforePicker}</span> : null}
      <button
        ref={triggerRef}
        type="button"
        aria-haspopup="menu"
        aria-expanded={open}
        aria-label={webT("settings.scope.triggerAria", { machine: localTag ? triggerLabel + ", " + localTag : triggerLabel })}
        data-settings-scope-trigger={remoteSelected ? "remote" : scope.kind === "all" ? "all" : "local"}
        onClick={() => setOpen((prev) => !prev)}
        style={{
          alignItems: "center",
          cursor: "pointer",
          display: "inline-flex",
          gap: 6,
          padding: "3px 8px",
          ...text(13, INK, 500),
        }}
      >
        <TriggerGlyph size={14} />
        <span>{triggerLabel}</span>
        {localTag && !isSelectedOffline ? <span data-settings-scope-local-tag="" style={text(12, MUTED)}>{localTag}</span> : null}
        {isSelectedOffline ? (
          <span data-settings-scope-offline="" style={text(12, MUTED)}>
            {unreachableLabel(scope.kind === "environment" ? scope.machine?.state : undefined)}
          </span>
        ) : null}
        <Chevron open={open} />
      </button>

      {open ? (
        <div
          role="menu"
          aria-label={webT("settings.scope.menuAria")}
          data-settings-scope-menu=""
          style={{
            backgroundColor: "var(--surface-popover, var(--goat2-surface, #FFFFFF))",
            border: "1px solid var(--border-bevel-inner, var(--goat2-border-strong, #DADADA))",
            borderRadius: 8,
            boxShadow: "0 8px 24px rgba(0, 0, 0, 0.14)",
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
                alignItems: "center",
                boxSizing: "border-box",
                cursor: "pointer",
                display: "flex",
                justifyContent: "space-between",
                padding: "6px 8px",
                width: "100%",
                ...text(13, INK, scope.kind === "all" ? 500 : undefined),
              }}
            >
              <span>{webT("settings.scope.allEnvironments")}</span>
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
                  alignItems: "center",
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
                  <span style={{ flexShrink: 0, ...text(12, FAINT) }}>{unreachableLabel(machine.state)}</span>
                ) : machine.isLocal ? (
                  <span style={{ flexShrink: 0, ...text(12, FAINT) }}>{webT("settings.scope.thisMachine")}</span>
                ) : null}
              </button>
            );
          })}
        </div>
      ) : null}

      {afterPicker ? <span>{afterPicker}</span> : null}

      {scope.kind === "unavailable" ? (
        <span role="status" data-settings-scope-unavailable="" style={text(12, MUTED)}>
          {scope.message}
        </span>
      ) : null}
    </div>
  );
}
