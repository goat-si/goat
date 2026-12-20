// GOAT 1 CuaGrantSteps.tsx:27-80 @ 916b5ccc1b2: refresh only while visible and mounted.
// The computer_use_permissions reply check and the shared host_status capability feed, used by Web
// (apps/web/src/host/computerUsePermissions.ts adds its console report) and Mobile.
import {
  hostStatusBotModelPolicy,
  type ClientFrame,
  type ComputerUseDriverInstall,
  type ComputerUseHelperSource,
  type ComputerUsePermissions,
  type HostFrame,
  type MachineRef,
} from "@goat2/contracts-rs";
import { extractRemoteHostCapabilities } from "./remoteCaps.ts";
import type { CommandResult } from "./wire.ts";

// Lane C's generated contract (C5-38, goat2 80285478915) plus CUA helper additive fields (562d6fb8fc6).
// Its enums are open, so the reply is still checked field by field below: a malformed or newer host
// never reads as granted, and optional additive fields reject null or mismatched wire types.
export type { ComputerUseDriverInstall, ComputerUseHelperSource, ComputerUsePermissions };

export type ComputerUseDisplayServer = "x11" | "xwayland" | "wayland" | "win32" | "quartz" | "headless";
export type ComputerUseInputMode = "background" | "foreground_only" | "mixed";
export type PlatformPreflightStatus = "ready" | "action_needed" | "waiting" | "limited" | "unavailable";

export interface PlatformPreflightItem {
  readonly id: string;
  readonly status: PlatformPreflightStatus;
  readonly title: string;
  readonly detail: string;
  readonly copyCommand?: string;
  readonly action?: "install_driver" | "repair_driver" | "reconnect_helper" | "verify_capture" | "open_os_settings";
}

export type ComputerUsePermissionsPayload = ComputerUsePermissions & {
  readonly displayServer?: ComputerUseDisplayServer | string;
  readonly inputMode?: ComputerUseInputMode | string;
  readonly driverVersion?: string | null;
  readonly preflightItems?: ReadonlyArray<PlatformPreflightItem>;
};

type Command = (body: { readonly type: "computer_use_permissions" }) => Promise<CommandResult>;

/** Sends one `computer_use_install_driver` (Web: `client.command`), keyed by `clientRequestId` when given. */
export type ComputerUseInstallDriverCommand = (
  body: { readonly type: "computer_use_install_driver"; readonly machine?: MachineRef },
  clientRequestId?: string,
) => Promise<CommandResult>;

/** A refused install: the host's own one-line message (never a path) and its reason code. */
export class ComputerUseDriverInstallError extends Error {
  readonly reason: string | null;
  readonly retryable: boolean;
  constructor(message: string, reason: string | null, retryable: boolean) {
    super(message);
    this.name = "ComputerUseDriverInstallError";
    this.reason = reason;
    this.retryable = retryable;
  }
}

/** True when this answer says the host can install the pinned driver itself (Settings > Install driver). */
export function canInstallComputerUseDriver(permissions: ComputerUsePermissions | null): boolean {
  return permissions?.driverState === "not_installed";
}

/**
 * Settings > Computer use > Install driver: asks the host (or, with `machine`, that Pen-linked machine) to
 * install the pinned, SHA-256 verified computer use driver. Resolves with the installed version and source;
 * throws {@link ComputerUseDriverInstallError} with the host's message when it refuses. It never turns
 * computer use on: check the permissions again afterwards.
 */
export async function installComputerUseDriver(
  command: ComputerUseInstallDriverCommand,
  options: { readonly machine?: MachineRef | null; readonly clientRequestId?: string } = {},
): Promise<ComputerUseDriverInstall> {
  const body = options.machine
    ? { type: "computer_use_install_driver" as const, machine: options.machine }
    : { type: "computer_use_install_driver" as const };
  const result = await command(body, options.clientRequestId);
  if (!result.ok) {
    throw new ComputerUseDriverInstallError(
      result.error?.message ?? "Could not install the computer use driver.",
      result.error?.reason ?? null,
      result.error?.retryable === true,
    );
  }
  const installed = (result.value as { computerUseDriverInstall?: unknown } | undefined)?.computerUseDriverInstall;
  const record = installed !== null && typeof installed === "object" && !Array.isArray(installed)
    ? (installed as Record<string, unknown>)
    : null;
  if (!record || typeof record.driverVersion !== "string" || record.driverVersion.length === 0 || typeof record.source !== "string") {
    throw new ComputerUseDriverInstallError("Invalid computer use driver install response.", null, false);
  }
  return record as unknown as ComputerUseDriverInstall;
}

/** Hears a reply that failed the field check: the message names the first bad field, never a value. */
export type ComputerUsePermissionsReport = (message: string, detail: { readonly reqId: string } | undefined) => void;

/**
 * Sent only while host_status.computerUsePermissions is true (P3-U's host handler sets it). A malformed reply
 * is reported through `report` and reads as null (never granted); a refused command throws.
 */
export async function readComputerUsePermissions(
  enabled: boolean,
  command: Command,
  report: ComputerUsePermissionsReport,
): Promise<ComputerUsePermissions | null> {
  if (!enabled) return null;
  const result = await command({ type: "computer_use_permissions" });
  if (!result.ok) throw new Error(result.error?.message ?? "Could not check permissions.");
  const value = (result.value as { computerUsePermissions?: unknown } | undefined)?.computerUsePermissions;
  const record = (v: unknown): v is Record<string, unknown> => v !== null && typeof v === "object" && !Array.isArray(v);
  const strictPane = (v: unknown) => record(v) && typeof v.url === "string" && v.url.length > 0 && typeof v.name === "string" && v.name.length > 0;
  const optionalPane = (v: unknown) => v === undefined || v === null || (record(v) && typeof v.url === "string" && typeof v.name === "string");
  const isMac = record(value) && value.platform === "macos";
  const panesField = !record(value)
    ? null
    : isMac
      ? !record(value.panes)
        ? "panes"
        : !strictPane(value.panes.accessibility)
          ? "panes.accessibility"
          : !strictPane(value.panes.screenRecording)
            ? "panes.screenRecording"
            : null
      : value.panes === undefined || value.panes === null
        ? null
        : !record(value.panes)
          ? "panes"
          : !optionalPane(value.panes.accessibility)
            ? "panes.accessibility"
            : !optionalPane(value.panes.screenRecording)
              ? "panes.screenRecording"
              : null;
  const validPreflightItem = (v: unknown): boolean =>
    record(v) &&
    typeof v.id === "string" &&
    typeof v.status === "string" &&
    typeof v.title === "string" &&
    typeof v.detail === "string" &&
    (v.copyCommand === undefined || typeof v.copyCommand === "string") &&
    (v.action === undefined || typeof v.action === "string");
  const field = !record(value) ? "computerUsePermissions"
    : typeof value.platform !== "string" ? "platform"
    : typeof value.state !== "string" ? "state"
    : typeof value.accessibility !== "string" ? "accessibility"
    : typeof value.screenRecording !== "string" ? "screenRecording"
    : !(value.nextStep === null || typeof value.nextStep === "string") ? "nextStep"
    : panesField !== null ? panesField
    : value.grantee !== undefined && (!record(value.grantee) || typeof value.grantee.name !== "string" || typeof value.grantee.bundleId !== "string") ? "grantee"
    : value.enabled !== undefined && typeof value.enabled !== "boolean" ? "enabled"
    : value.helperSource !== undefined && typeof value.helperSource !== "string" ? "helperSource"
    : value.helperPath !== undefined && typeof value.helperPath !== "string" ? "helperPath"
    : value.showInFinderPath !== undefined && typeof value.showInFinderPath !== "string" ? "showInFinderPath"
    : value.needsRestart !== undefined && typeof value.needsRestart !== "boolean" ? "needsRestart"
    : value.diagnosticReason !== undefined && typeof value.diagnosticReason !== "string" ? "diagnosticReason"
    : value.displayServer !== undefined && typeof value.displayServer !== "string" ? "displayServer"
    : value.inputMode !== undefined && typeof value.inputMode !== "string" ? "inputMode"
    : value.driverVersion !== undefined && value.driverVersion !== null && typeof value.driverVersion !== "string" ? "driverVersion"
    : value.preflightItems !== undefined && (!Array.isArray(value.preflightItems) || !value.preflightItems.every(validPreflightItem)) ? "preflightItems"
    : typeof value.checkedAt !== "number" || !Number.isSafeInteger(value.checkedAt) || value.checkedAt < 0 ? "checkedAt" : null;
  if (field) {
    report(`Invalid computer-use permissions response: ${field}`, result.reqId ? { reqId: result.reqId } : undefined);
    return null;
  }
  return value as unknown as ComputerUsePermissions;
}

/** Host capability flags advertised on `host_status` (absent or false keeps split features disabled), plus
 * `hostStatus`: true once the host answered at all, for reads every goat2 host serves. */
export type HostCapabilityField =
  | "computerUsePermissions"
  | "computerUseApps"
  | "desktopApps"
  | "keepAwakeWhileAgentsWork"
  | "forge"
  | "vcsLiveStatus"
  | "remotePanels"
  | "remoteSettings"
  | "multiFolderThreads"
  | "remoteThreadContext"
  | "sshConnect"
  | "machineIdentity"
  | "tailnetPeers"
  | "codeJoin"
  | "machineInvite"
  | "keybindings"
  | "storageMeasure"
  | "storageCompact"
  | "remoteSkillsMcp"
  | "remoteMcpEdit"
  | "remoteSourceControl"
  | "remoteComputerUse"
  | "remoteDevices"
  | "remoteMemory"
  | "remoteBots"
  | "remoteSecrets"
  | "remoteFleetRouting"
  | "remoteUsageLedger"
  | "botModelPolicy"
  | "botTurnEconomy"
  | "botCacheKeepwarm"
  | "botTools"
  | "botSkillsDenylist"
  | "botWorkLedger"
  | "botStallAlerts"
  | "botStallStop"
  | "codexHooks"
  | "hostStatus";

type HostCapabilityFrame = Pick<
  Extract<HostFrame, { type: "host_status" }>,
  Exclude<HostCapabilityField, "hostStatus" | "botModelPolicy">
>;

const EMPTY_CAPABILITIES: Record<HostCapabilityField, boolean | null> = {
  computerUsePermissions: null,
  computerUseApps: null,
  desktopApps: null,
  keepAwakeWhileAgentsWork: null,
  forge: null,
  vcsLiveStatus: null,
  remotePanels: null,
  remoteSettings: null,
  multiFolderThreads: null,
  remoteThreadContext: null,
  sshConnect: null,
  machineIdentity: null,
  tailnetPeers: null,
  codeJoin: null,
  machineInvite: null,
  keybindings: null,
  storageMeasure: null,
  storageCompact: null,
  remoteSkillsMcp: null,
  remoteMcpEdit: null,
  remoteSourceControl: null,
  remoteComputerUse: null,
  remoteDevices: null,
  remoteMemory: null,
  remoteBots: null,
  remoteSecrets: null,
  remoteFleetRouting: null,
  remoteUsageLedger: null,
  botModelPolicy: null,
  botTurnEconomy: null,
  botCacheKeepwarm: null,
  botTools: null,
  botSkillsDenylist: null,
  botWorkLedger: null,
  botStallAlerts: null,
  botStallStop: null,
  codexHooks: null,
  hostStatus: null,
};

type HostStatusWatcherSource = {
  watch(
    cb: (
      status: Extract<HostFrame, { type: "host_status" }> | null,
      event?: "status" | "error" | "reset",
    ) => void,
  ): () => void;
};

/** A shared status subscription owned by its active watchers; reconnects reset the capability. */
export class HostCapabilityFeed {
  private watchers = new Map<(enabled: boolean | null) => void, HostCapabilityField>();
  private subId: string | null = null;
  private open = false;
  private enabled: Record<HostCapabilityField, boolean | null> = { ...EMPTY_CAPABILITIES };
  private readonly send: ((frame: ClientFrame) => void) | null;
  private readonly nextId: (() => string) | null;
  private readonly statusFeed: HostStatusWatcherSource | null;
  private stopStatusFeed: (() => void) | null = null;
  constructor(send: (frame: ClientFrame) => void, nextId: () => string);
  constructor(statusFeed: HostStatusWatcherSource);
  constructor(
    sendOrFeed: ((frame: ClientFrame) => void) | HostStatusWatcherSource,
    nextId?: () => string,
  ) {
    if (typeof sendOrFeed === "function") {
      this.send = sendOrFeed;
      this.nextId = nextId ?? (() => "");
      this.statusFeed = null;
    } else {
      this.send = null;
      this.nextId = null;
      this.statusFeed = sendOrFeed;
    }
  }
  watch(cb: (enabled: boolean | null) => void, field: HostCapabilityField = "computerUsePermissions"): () => void {
    this.watchers.set(cb, field);
    if (this.statusFeed !== null) {
      if (this.watchers.size === 1) {
        // `statusFeed.watch` replays its latest frame synchronously into `this.set`, delivering the initial value to `cb`.
        this.stopStatusFeed = this.statusFeed.watch((status, event) =>
          this.set(status, event === "error"),
        );
      } else {
        cb(this.enabled[field]);
      }
    } else {
      cb(this.enabled[field]);
      if (this.watchers.size === 1 && this.open) this.subscribe();
    }
    return () => {
      this.watchers.delete(cb);
      if (this.watchers.size === 0) {
        if (this.statusFeed !== null) {
          this.stopStatusFeed?.();
          this.stopStatusFeed = null;
        } else if (this.subId && this.open && this.send) {
          this.send({ type: "unsubscribe", subId: this.subId });
        }
        this.subId = null;
        this.enabled = { ...EMPTY_CAPABILITIES };
      }
    };
  }
  onOpen() {
    if (this.statusFeed !== null) return;
    this.open = true;
    this.set(null);
    if (this.watchers.size) this.subscribe();
  }
  onClosed() {
    if (this.statusFeed !== null) return;
    this.open = false;
    this.subId = null;
    this.set(null);
  }
  onFrame(frame: HostFrame): boolean {
    if (this.statusFeed !== null) return false;
    if (!this.subId || !("subId" in frame) || frame.subId !== this.subId) return false;
    if (frame.type === "host_status") this.set(frame);
    else if (frame.type === "error") this.set(null, true);
    return true;
  }
  private subscribe() {
    if (!this.send || !this.nextId) return;
    this.subId = this.nextId();
    this.send({ type: "subscribe_host_status", subId: this.subId });
  }
  private set(value: null | HostCapabilityFrame, errored = false) {
    const remote = value === null ? null : extractRemoteHostCapabilities(value);
    this.enabled = {
      computerUsePermissions: value === null ? (errored ? false : null) : value.computerUsePermissions === true,
      computerUseApps: value === null ? null : value.computerUseApps === true,
      desktopApps: value === null ? null : value.desktopApps === true,
      keepAwakeWhileAgentsWork: value === null ? null : value.keepAwakeWhileAgentsWork === true,
      forge: value === null ? null : value.forge === true,
      vcsLiveStatus: value === null ? null : value.vcsLiveStatus === true,
      remotePanels: remote === null ? null : remote.remotePanels,
      remoteSettings: remote === null ? (errored ? false : null) : remote.remoteSettings,
      multiFolderThreads: value === null ? null : value.multiFolderThreads === true,
      remoteThreadContext: remote === null ? (errored ? false : null) : remote.remoteThreadContext,
      sshConnect: value === null ? null : value.sshConnect === true,
      machineIdentity: value === null ? null : value.machineIdentity === true,
      tailnetPeers: value === null ? null : value.tailnetPeers === true,
      codeJoin: value === null ? null : value.codeJoin === true,
      machineInvite: value === null ? null : value.machineInvite === true,
      keybindings: value === null ? (errored ? false : null) : value.keybindings === true,
      storageMeasure: value === null ? (errored ? false : null) : value.storageMeasure === true,
      storageCompact: value === null ? (errored ? false : null) : value.storageCompact === true,
      // R2 remote parity S2: Settings > Skills & MCP for another machine (an older host acts on itself).
      remoteSkillsMcp: remote === null ? (errored ? false : null) : remote.remoteSkillsMcp,
      // Adding and changing whole MCP servers there (command, arguments, URL, secret values) came later.
      remoteMcpEdit: remote === null ? (errored ? false : null) : remote.remoteMcpEdit,
      // Settings > Source Control for another machine (its git and forge CLIs, its GitHub App sign-in).
      remoteSourceControl: remote === null ? (errored ? false : null) : remote.remoteSourceControl,
      // Settings > Computer use for another machine (its permissions and its threads' allowed apps).
      remoteComputerUse: remote === null ? (errored ? false : null) : remote.remoteComputerUse,
      // Settings > Devices for another machine (its device service).
      remoteDevices: remote === null ? (errored ? false : null) : remote.remoteDevices,
      // Settings > Memory for another machine (its files, history, dreams, maintenance).
      remoteMemory: remote === null ? (errored ? false : null) : remote.remoteMemory,
      // Settings > Bots & Channels for another machine (its bots and Slack channel).
      remoteBots: remote === null ? (errored ? false : null) : remote.remoteBots,
      // Settings > Security & System > Secrets for another machine (its vault).
      remoteSecrets: remote === null ? (errored ? false : null) : remote.remoteSecrets,
      // Fleet > Routing's Remote MCP Connect for another machine.
      remoteFleetRouting: remote === null ? (errored ? false : null) : remote.remoteFleetRouting,
      // Usage > Tokens & cost for another machine and the whole fleet (query_usage machine / fleet).
      remoteUsageLedger: remote === null ? (errored ? false : null) : remote.remoteUsageLedger,
      // S5c-C1b: read without the generated field so this builds before and after it lands.
      botModelPolicy: value === null ? null : hostStatusBotModelPolicy(value),
      // B-13: BotProfile.fastRouting / cachePolicy and ThreadCard.cacheKeepWarm.
      botTurnEconomy: value === null ? null : value.botTurnEconomy === true,
      // B-13: an engine of the host serves cache keepwarm and expiry compaction.
      botCacheKeepwarm: value === null ? null : value.botCacheKeepwarm === true,
      // goat2_p7_host_events S1: BotProfile.tools and update_bot.tools (GOAT2_BOT_TOOLS on the host).
      botTools: value === null ? null : value.botTools === true,
      // B-14: tools.skills may be {"except": [...]} (every skill but the named ones).
      botSkillsDenylist: value === null ? null : value.botSkillsDenylist === true,
      // goat2_p7_host_events S5 / S2 (GOAT2_BOT_WATCHDOG on the host): ledger rows and the stall Stop/Wait line.
      botWorkLedger: value === null ? null : value.botWorkLedger === true,
      botStallAlerts: value === null ? null : value.botStallAlerts === true,
      // goat2_p7_host_events S2b: work_stall_stop, a stop fenced to the stalled run and quiet stretch.
      botStallStop: value === null ? null : value.botStallStop === true,
      codexHooks: value === null ? (errored ? false : null) : value.codexHooks === true,
      hostStatus: value === null ? null : true,
    };
    for (const [cb, field] of this.watchers) cb(this.enabled[field]);
  }
}
