// GOAT 2 seam (lane F, owner 2026-11-30; compact redesign 2026-12-01): the rail's bottom-left account & quick-actions
// avatar popover (ChatGPT macOS + Synara AccountFooterControl pattern). Keeps the popover compact (identity header,
// Settings with shortcut hint, Keyboard shortcuts, live 3-way Theme picker synced with Settings › Appearance via
// useTheme(), and a clickable build row opening Settings › About); the full 14-item Settings sidebar lives inside
// Settings mode.
import { RAIL_REORDER_KEYS } from "./ui-state/workspaceRailOrder.ts";
import { useState, useSyncExternalStore } from "react";
import type { FleetMachine } from "@goat2/contracts-rs";
import { findLocalFleetMachine } from "./fleet/localMachine";
import type { HostClient } from "./host/client";
import { useOptionalHostClient } from "./host/HostProvider";
import type { ConnectionState } from "./host/transport";
import { t as webT, useWebLocale, useWebT, type WebLocale, type WebTranslationKey } from "./i18n/index.ts";
import { avatarInitial, useMachineIdentity } from "./identity/machineIdentity.ts";
import { openIdentityEditor } from "./onboarding/identityEditorStore.ts";
import { prefetchFirstRunIdentityViews } from "./onboarding/FirstRunIdentityGate.tsx";
import {
  BookOpenIcon,
  BugIcon,
  InfoIcon,
  KeyboardIcon,
  LaptopIcon,
  MonitorIcon,
  MoonIcon,
  PencilIcon,
  SettingsIcon,
  SunIcon,
  UserRoundIcon,
  type IconComponent,
} from "./components/solar/index.tsx";
import {
  Menu,
  MenuGroup,
  MenuGroupLabel,
  MenuItem,
  MenuPopup,
  MenuRadioGroup,
  MenuRadioItem,
  MenuSeparator,
  MenuShortcut,
  MenuTrigger,
} from "./components/ui/menu";
import { Tooltip, TooltipPopup, TooltipTrigger } from "./components/ui/tooltip";
import { isMacPlatform } from "./lib/utils";
import { effectiveShortcutsForCommand, formatShortcutLabel } from "./keybindings";
import { useResolvedKeybindings } from "./keybindingsStore.ts";
import { useTheme, type ThemeMode } from "./hooks/useTheme";
import { V1Boundary } from "./V1Boundary";
import { HintTooltip } from "./HintTooltip.tsx";

const ACCOUNT_SETTINGS_PATH = "/settings/account";
const DEFAULT_SETTINGS_PATH = "/settings/general";
const KEYBINDINGS_SETTINGS_PATH = "/settings/keybindings";
const ABOUT_SETTINGS_PATH = "/settings/about";

export type RailAccountConnectionTone = "connected" | "connecting" | "attention" | "offline";

export interface AccountHostStatus {
  readonly connection: ConnectionState;
  readonly everConnected: boolean;
  readonly demo: string | null;
}

export interface RailAccountIdentity {
  readonly name: string;
  readonly subtitle?: string | undefined;
}

export interface DerivedRailAccountIdentity {
  readonly name: string;
  readonly subtitle: string;
  readonly connectionTone: RailAccountConnectionTone | null;
}

export interface DeriveRailAccountIdentityInput {
  readonly identity?: RailAccountIdentity | null | undefined;
  /** The owner name and account state from the host (Part 10 identity_read), when it answered. */
  readonly owner?: { readonly ownerName: string; readonly anonymous: boolean } | null | undefined;
  readonly hostStatus: AccountHostStatus | null;
  readonly localMachine: FleetMachine | null;
  readonly locale?: WebLocale | undefined;
}

// Tint the theme's secondary ink so the initial keeps its contrast in either theme.
const INITIAL_TONES = ["--goat2-accent-blue", "--goat2-fleet-ok", "--goat2-fleet-hot", "--goat2-muted"];

function initialStyle(initial: string) {
  if (!initial) return undefined;
  const tone = INITIAL_TONES[initial.charCodeAt(0) % INITIAL_TONES.length];
  return {
    backgroundColor: `color-mix(in oklab, var(--goat2-ink-secondary) 60%, var(${tone}))`,
    color: "var(--goat2-primary-ink)",
    fontSize: 12,
  };
}

const CONNECTION_DOT_CLASS: Record<RailAccountConnectionTone, string> = {
  connected: "bg-[var(--goat2-status-ready)]",
  connecting: "bg-[var(--goat2-status-warn)]",
  attention: "bg-[var(--goat2-status-warn)]",
  offline: "bg-[var(--goat2-status-idle)]",
};

const noopSubscribe = () => () => {};
const getNullHostStatus = (): AccountHostStatus | null => null;
const getNullLocalMachine = (): FleetMachine | null => null;
const hostStatusCache = new WeakMap<HostClient, AccountHostStatus>();
function readAccountHostStatus(client: HostClient): AccountHostStatus {
  const snap = client.getSnapshot();
  const everConnected = snap.everConnected === true;
  const prev = hostStatusCache.get(client);
  if (
    prev !== undefined &&
    prev.connection === snap.connection &&
    prev.everConnected === everConnected &&
    prev.demo === snap.demo
  ) {
    return prev;
  }
  const next: AccountHostStatus = {
    connection: snap.connection,
    everConnected,
    demo: snap.demo,
  };
  hostStatusCache.set(client, next);
  return next;
}

interface FleetClientStore {
  localMachine: FleetMachine | null;
  readonly listeners: Set<() => void>;
  stopWatch: (() => void) | null;
  readonly subscribe: (onStoreChange: () => void) => () => void;
}

const fleetStoreCache = new WeakMap<HostClient, FleetClientStore>();

function sameRailLocalMachine(a: FleetMachine | null, b: FleetMachine | null): boolean {
  if (a === b) return true;
  if (a === null || b === null) return false;
  return (
    a.status.machine.nodeId === b.status.machine.nodeId &&
    a.status.machine.name === b.status.machine.name &&
    a.status.state === b.status.state
  );
}

function getFleetClientStore(client: HostClient): FleetClientStore {
  const existing = fleetStoreCache.get(client);
  if (existing !== undefined) return existing;
  const store: FleetClientStore = {
    localMachine: null,
    listeners: new Set(),
    stopWatch: null,
    subscribe: (onStoreChange: () => void) => {
      store.listeners.add(onStoreChange);
      if (store.stopWatch === null) {
        const watch = typeof client.watchFleetSummary === "function" ? client.watchFleetSummary.bind(client) : client.watchFleet.bind(client);
        store.stopWatch = watch((feed) => {
          if (feed.snapshot === null) return;
          const next = findLocalFleetMachine(feed.snapshot);
          if (!sameRailLocalMachine(store.localMachine, next)) {
            store.localMachine = next;
            for (const listener of [...store.listeners]) listener();
          }
        });
      }
      return () => {
        store.listeners.delete(onStoreChange);
        if (store.listeners.size === 0 && store.stopWatch !== null) {
          const stop = store.stopWatch;
          store.stopWatch = null;
          stop();
        }
      };
    },
  };
  fleetStoreCache.set(client, store);
  return store;
}

function getFleetSubscribe(client: HostClient): (onStoreChange: () => void) => () => void {
  return getFleetClientStore(client).subscribe;
}

function readCachedLocalMachine(client: HostClient): FleetMachine | null {
  return fleetStoreCache.get(client)?.localMachine ?? null;
}

export function deriveRailAccountIdentity(
  input: DeriveRailAccountIdentityInput,
): DerivedRailAccountIdentity {
  const tr = (key: WebTranslationKey) => webT(key, undefined, input.locale);
  const explicitName = input.identity?.name?.trim() ?? "";
  const ownerName = input.owner?.ownerName.trim() ?? "";
  const machineName = input.localMachine?.status.machine.name?.trim() ?? "";
  const name =
    explicitName.length > 0
      ? explicitName
      : ownerName.length > 0
        ? ownerName
        : machineName.length > 0
          ? machineName
          : input.hostStatus !== null
            ? tr("rail.account.localHost")
            : tr("rail.account.localMode");

  const explicitSubtitle = input.identity?.subtitle?.trim() ?? "";
  if (explicitSubtitle.length > 0) {
    return { name, subtitle: explicitSubtitle, connectionTone: null };
  }
  // A2: the owner without an account reaches the other machines over Tailscale only (owner decision 2026-11-29).
  if (input.owner && ownerName.length > 0 && explicitName.length === 0) {
    const subtitle = input.owner.anonymous ? tr("rail.account.noAccountTailscale") : tr("rail.account.accountLinked");
    const tone: RailAccountConnectionTone =
      input.hostStatus?.connection === "open" ? "connected" : input.hostStatus?.connection === "connecting" ? "connecting" : "offline";
    return { name, subtitle, connectionTone: input.hostStatus === null ? null : tone };
  }

  const hostStatus = input.hostStatus;
  if (hostStatus === null) {
    return { name, subtitle: tr("rail.account.settingsPreferences"), connectionTone: null };
  }

  if (hostStatus.connection === "open") {
    if (hostStatus.demo !== null) {
      return { name, subtitle: tr("rail.account.statusDemoConnected"), connectionTone: "connected" };
    }
    const machineState = input.localMachine?.status.state;
    if (machineState === "blocked") {
      return { name, subtitle: tr("rail.account.statusNeedsAttention"), connectionTone: "attention" };
    }
    if (machineState === "update_needed") {
      return { name, subtitle: tr("rail.account.statusUpdateAvailable"), connectionTone: "attention" };
    }
    return { name, subtitle: tr("rail.account.statusConnected"), connectionTone: "connected" };
  }

  if (hostStatus.connection === "connecting") {
    return {
      name,
      subtitle: hostStatus.everConnected
        ? tr("rail.account.statusReconnecting")
        : tr("rail.account.statusConnecting"),
      connectionTone: "connecting",
    };
  }

  return {
    name,
    subtitle: hostStatus.everConnected
      ? tr("rail.account.statusDisconnected")
      : tr("rail.account.statusOffline"),
    connectionTone: "offline",
  };
}

export interface RailAccountMenuProps {
  /** Settings is open (the avatar shows as the current place, as the gear did). */
  readonly active: boolean;
  /** The build line at the end of the menu ("<commit> · <branch>", or "Demo"); clickable to open About; none when unknown. */
  readonly build: string | null;
  /** Path opened by the primary Settings action (defaults to "/settings/general"). */
  readonly settingsPath?: string | undefined;
  /** Optional local/owner identity shown in the top header; falls back honestly to "Local mode". */
  readonly identity?: RailAccountIdentity | null | undefined;
  /** Platform string override (defaults to navigator.platform) for shortcut hints (⌘, vs Ctrl+,). */
  readonly platform?: string | undefined;
  readonly onOpen: (path: string) => void;
  /** Opens the machine list (rail Machines / Fleet); the menu shows "Machines" only when set. */
  readonly onOpenMachines?: (() => void) | undefined;
  /** Opens the built-in Help & Capabilities dialog; shown only when set. */
  readonly onOpenHelp?: (() => void) | undefined;
  /** Opens the in-app Report a Problem modal; shown only when set. */
  readonly onOpenReportProblem?: (() => void) | undefined;
}

const THEME_OPTIONS: ReadonlyArray<{
  readonly value: ThemeMode;
  readonly labelKey: "rail.account.themeSystem" | "rail.account.themeLight" | "rail.account.themeDark";
  readonly icon: IconComponent;
}> = [
  { value: "system", labelKey: "rail.account.themeSystem", icon: MonitorIcon },
  { value: "light", labelKey: "rail.account.themeLight", icon: SunIcon },
  { value: "dark", labelKey: "rail.account.themeDark", icon: MoonIcon },
];

function isThemeMode(value: unknown): value is ThemeMode {
  return value === "system" || value === "light" || value === "dark";
}

function isEffectiveMacPlatform(platform?: string): boolean {
  const effectivePlatform =
    platform ?? (typeof navigator !== "undefined" ? navigator.platform : "");
  return isMacPlatform(effectivePlatform);
}

export function RailAccountMenu({
  active,
  build,
  settingsPath,
  identity,
  platform,
  onOpen,
  onOpenMachines,
  onOpenHelp,
  onOpenReportProblem,
}: RailAccountMenuProps) {
  const translate = useWebT();
  const { theme, resolvedTheme, setAppearanceMode } = useTheme();
  const [menuOpen, setMenuOpen] = useState(false);
  const client = useOptionalHostClient();
  const hostStatus = useSyncExternalStore(
    client ? (client.subscribeConnection ?? client.subscribe) : noopSubscribe,
    client ? () => readAccountHostStatus(client) : getNullHostStatus,
    client ? () => readAccountHostStatus(client) : getNullHostStatus,
  );
  const localMachine = useSyncExternalStore(
    client && menuOpen ? getFleetSubscribe(client) : noopSubscribe,
    client ? () => readCachedLocalMachine(client) : getNullLocalMachine,
    client ? () => readCachedLocalMachine(client) : getNullLocalMachine,
  );
  const primarySettingsPath =
    settingsPath && settingsPath.trim().length > 0 ? settingsPath : DEFAULT_SETTINGS_PATH;
  const { state: machineIdentity } = useMachineIdentity();
  const hostIdentity = machineIdentity.status === "ready" ? machineIdentity.identity : null;
  const owner =
    hostIdentity?.ownerName != null && hostIdentity.ownerName.trim().length > 0
      ? { ownerName: hostIdentity.ownerName, anonymous: hostIdentity.account === "anonymous" }
      : null;
  const derivedIdentity = deriveRailAccountIdentity({ identity, owner, hostStatus, localMachine, locale: useWebLocale() });
  const initial = owner && !identity?.name?.trim() ? avatarInitial(owner.ownerName) : "";
  const avatarStyle = initialStyle(initial);
  const avatarClass = `flex shrink-0 items-center justify-center rounded-full text-xs font-semibold leading-none ${
    initial ? "inset-ring-1 inset-ring-current/15" : "bg-muted text-muted-foreground"
  }`;
  const canEditNames = hostIdentity !== null && hostIdentity.machineName != null;
  const effectivePlatform =
    platform ?? (typeof navigator !== "undefined" ? navigator.platform : "");
  const isMac = isEffectiveMacPlatform(platform);
  const keybindings = useResolvedKeybindings();
  const settingsBinding =
    effectiveShortcutsForCommand(keybindings, "settings.open", {
      platform: effectivePlatform,
      context: { terminalFocus: false },
    })[0] ?? null;
  const settingsShortcut = settingsBinding ? formatShortcutLabel(settingsBinding, effectivePlatform) : null;
  const settingsAriaKeyShortcut = settingsBinding
    ? [
        settingsBinding.ctrlKey || (settingsBinding.modKey && !isMac) ? "Control" : null,
        settingsBinding.altKey ? "Alt" : null,
        settingsBinding.shiftKey ? "Shift" : null,
        settingsBinding.metaKey || (settingsBinding.modKey && isMac) ? "Meta" : null,
        settingsBinding.key === " " ? "Space" : settingsBinding.key.length === 1 ? settingsBinding.key.toUpperCase() : settingsBinding.key,
      ]
        .filter((part): part is string => part !== null)
        .join("+")
    : undefined;
  const resolvedThemeLabel =
    resolvedTheme === "dark"
      ? translate("rail.account.themeDark")
      : translate("rail.account.themeLight");
  const themeStatusLabel =
    theme === "system"
      ? translate("rail.account.themeAuto", { mode: resolvedThemeLabel })
      : theme === "dark"
        ? translate("rail.account.themeDark")
        : translate("rail.account.themeLight");

  return (
    <V1Boundary data-rail-account="" style={{ display: "contents" }}>
      <Menu open={menuOpen} onOpenChange={(open) => {
        // The menu offers the identity editor and the welcome replay: fetch their chunks while it is open.
        if (open) void prefetchFirstRunIdentityViews();
        setMenuOpen(open);
      }}>
        <Tooltip>
          <TooltipTrigger
            render={
              <MenuTrigger
                // A press can become a rail drag. Let Base UI toggle on the completed click or keyboard activation.
                onPointerDown={(event) => event.preventBaseUIHandler()}
                onMouseDown={(event) => event.preventBaseUIHandler()}
                render={
                  <button
                    type="button"
                    data-rail-hover-target=""
                    aria-keyshortcuts={RAIL_REORDER_KEYS}
                    aria-label={translate("rail.account.triggerAria")}
                    data-active={active || undefined}
                    aria-current={active ? "page" : undefined}
                    className="flex size-[30px] shrink-0 cursor-pointer items-center justify-center rounded-lg hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring data-[active=true]:bg-accent data-popup-open:bg-accent"
                  />
                }
              />
            }
          >
            <span
              aria-hidden
              data-rail-account-avatar=""
              style={avatarStyle}
              className={`${avatarClass} ${initial ? "size-4/5" : "size-5.5"}`}
            >
              {initial ? <span data-rail-account-initial="">{initial}</span> : <UserRoundIcon className="size-3.5" />}
            </span>
          </TooltipTrigger>
          <TooltipPopup side="right">{translate("rail.account.triggerAria")}</TooltipPopup>
        </Tooltip>
        <MenuPopup side="right" align="end" className="w-[18rem] min-w-[280px]">
          <div
            data-rail-account-header=""
            className="flex items-center gap-2.5 px-2 py-1.5 select-none"
          >
            <span
              aria-hidden
              style={avatarStyle}
              className={`${avatarClass} size-7 ${initial ? "" : "ring-1 ring-border/50"}`}
            >
              {initial ? initial : <UserRoundIcon className="size-3.5" />}
            </span>
            <div className="min-w-0 flex-1">
              <div
                data-rail-account-name=""
                className="truncate text-sm font-medium leading-tight text-foreground"
              >
                {derivedIdentity.name}
              </div>
              <div
                data-rail-account-subtitle=""
                className="flex items-center gap-1.5 text-xs leading-tight text-muted-foreground"
              >
                {derivedIdentity.connectionTone !== null ? (
                  <span
                    aria-hidden="true"
                    data-rail-account-connection={derivedIdentity.connectionTone}
                    className={`size-1.5 shrink-0 rounded-full ${CONNECTION_DOT_CLASS[derivedIdentity.connectionTone]}`}
                  />
                ) : null}
                <span className="truncate">{derivedIdentity.subtitle}</span>
              </div>
            </div>
            {canEditNames ? (
              <HintTooltip label={translate("rail.account.editNames")}>
                <button
                  type="button"
                  aria-label={translate("rail.account.editNames")}
                  data-rail-account-edit-names=""
                  onClick={() => {
                    setMenuOpen(false);
                    openIdentityEditor();
                  }}
                  className="flex size-6 shrink-0 cursor-pointer items-center justify-center rounded-[calc(var(--radius-mark)+1px)] text-muted-foreground hover:bg-accent hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                >
                  <PencilIcon className="size-3.5" />
                </button>
              </HintTooltip>
            ) : null}
          </div>

          <MenuSeparator />

          <MenuGroup>
            {onOpenMachines ? (
              <MenuItem data-rail-account-action="machines" onClick={() => onOpenMachines()}>
                <LaptopIcon />
                <span>
                  {hostIdentity !== null && hostIdentity.machines > 0
                    ? translate("rail.account.machines", { count: hostIdentity.machines })
                    : translate("rail.account.machinesPlain")}
                </span>
              </MenuItem>
            ) : null}
            <MenuItem
              data-rail-account-action="account"
              onClick={() => onOpen(ACCOUNT_SETTINGS_PATH)}
            >
              <UserRoundIcon />
              <span>{translate("rail.account.actionAccount")}</span>
            </MenuItem>
            <MenuItem
              data-rail-account-action="settings"
              aria-keyshortcuts={settingsAriaKeyShortcut}
              onClick={() => onOpen(primarySettingsPath)}
            >
              <SettingsIcon />
              <span>{translate("rail.account.actionSettings")}</span>
              {settingsShortcut ? <MenuShortcut aria-hidden="true">{settingsShortcut}</MenuShortcut> : null}
            </MenuItem>
            <MenuItem
              data-rail-account-action="shortcuts"
              onClick={() => onOpen(KEYBINDINGS_SETTINGS_PATH)}
            >
              <KeyboardIcon />
              <span>{translate("rail.account.actionShortcuts")}</span>
            </MenuItem>
            {onOpenHelp ? (
              <MenuItem
                data-rail-account-action="help"
                onClick={() => {
                  setMenuOpen(false);
                  onOpenHelp();
                }}
              >
                <BookOpenIcon />
                <span>{translate("rail.account.actionHelp")}</span>
              </MenuItem>
            ) : null}
            {onOpenReportProblem ? (
              <MenuItem
                data-rail-account-action="report-problem"
                onClick={() => {
                  setMenuOpen(false);
                  onOpenReportProblem();
                }}
              >
                <BugIcon />
                <span>{translate("rail.account.actionReportProblem")}</span>
              </MenuItem>
            ) : null}
          </MenuGroup>

          <MenuSeparator />

          <MenuGroup>
            <MenuGroupLabel className="flex items-center justify-between px-2 pt-1 pb-1 text-xs font-medium text-muted-foreground">
              <span>{translate("rail.account.themeLabel")}</span>
              <span data-rail-account-theme-status="" className="font-normal text-muted-foreground">
                {themeStatusLabel}
              </span>
            </MenuGroupLabel>
            <div className="px-1.5 pb-1">
              <MenuRadioGroup
                aria-label={translate("rail.account.themeLabel")}
                className="grid grid-cols-3 gap-0.5 rounded-[calc(var(--radius-control)-2px)] bg-foreground/[0.045] p-0.5 dark:bg-foreground/[0.06]"
                value={theme}
                onValueChange={(next) => {
                  if (isThemeMode(next)) setAppearanceMode(next);
                }}
              >
                {THEME_OPTIONS.map((option) => {
                  const Icon = option.icon;
                  return (
                    <MenuRadioItem
                      key={option.value}
                      value={option.value}
                      closeOnClick={false}
                      data-rail-account-theme={option.value}
                      className="min-h-6 min-w-0 justify-center overflow-hidden rounded-[max(1px,calc(var(--radius-control)-4px))] px-1.5 py-1 text-xs font-medium text-muted-foreground sm:min-h-6 sm:text-xs [&_svg]:mx-0 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring data-checked:bg-popover data-checked:text-foreground data-checked:ring-1 data-checked:ring-border/60 dark:data-checked:bg-foreground/[0.12] dark:data-checked:ring-foreground/12 data-highlighted:bg-foreground/[0.06] data-highlighted:text-foreground data-checked:data-highlighted:bg-popover dark:data-checked:data-highlighted:bg-foreground/[0.16]"
                    >
                      <span className="inline-flex w-full items-center justify-center gap-1 whitespace-nowrap">
                        <Icon className="size-3.5 shrink-0" />
                        <span>{translate(option.labelKey)}</span>
                      </span>
                    </MenuRadioItem>
                  );
                })}
              </MenuRadioGroup>
            </div>
          </MenuGroup>

          {build !== null ? (
            <>
              <MenuSeparator />
              <MenuItem
                data-rail-account-build=""
                aria-label={translate("rail.account.aboutAria", { build })}
                onClick={() => onOpen(ABOUT_SETTINGS_PATH)}
                className="text-xs text-muted-foreground sm:text-xs"
              >
                <InfoIcon className="size-3.5 shrink-0" />
                <span className="min-w-0 flex-1 truncate font-mono text-xs">{build}</span>
              </MenuItem>
            </>
          ) : null}
        </MenuPopup>
      </Menu>
    </V1Boundary>
  );
}
