import type {
  FleetAppOrServerUpdateItem,
  FleetAutoUpdateState,
  FleetHostError,
  FleetRuntimeUpdateItem,
  FleetUpdateApplyInput,
  FleetUpdateApplyTarget,
  FleetUpdateCheckResult,
} from "../host/fleetUpdateRpc.ts";

export type FleetUpdateTab = "app_and_servers" | "runtimes";

export type RowProgressStatus =
  | "idle"
  | "updating"
  | "succeeded"
  | "failed"
  | "skipped"
  | "unknown_outcome"
  /** Not run because threads work on its machine (#4750); still selectable, and Force update now runs it. */
  | "waiting";

export interface RowProgressState {
  readonly status: RowProgressStatus;
  readonly error?: string | null;
  readonly stage?: string | null;
  readonly version?: string | null;
  /** Why a waiting row waits: busy (with its thread count when known) or activity unknown. */
  readonly waiting?: { readonly reason: string; readonly busyThreads?: number };
}

export type RowProgressMap = Readonly<Record<string, RowProgressState>>;

function compareAlpha(a: string, b: string): number {
  return a.localeCompare(b, undefined, { sensitivity: "base", numeric: true });
}

export function formatMachineDisplayName(hostName: string, hostSubtitle?: string): string {
  const name = hostName.trim();
  const subtitle = hostSubtitle?.trim() ?? "";
  if (subtitle.length === 0) return name;
  if (name.length === 0) return subtitle;
  if (name.toLowerCase().includes(subtitle.toLowerCase())) {
    return name;
  }
  return `${name} (${subtitle})`;
}

/** Older hosts send this English placeholder as their machine name even to localized clients. */
export function isLocalMachinePlaceholder(name: string, localLabel: string): boolean {
  return name === "This machine" || name === localLabel;
}

export function formatVersionDelta(
  currentVersion?: string | null,
  targetVersion?: string | null,
): string {
  const current = currentVersion?.trim() ?? "";
  const target = targetVersion?.trim() ?? "";
  if (current.length > 0 && target.length > 0) {
    return `${current} \u2192 ${target}`;
  }
  if (target.length > 0) {
    return `\u2192 ${target}`;
  }
  if (current.length > 0) {
    return current;
  }
  return "";
}

export function isNeedsPrepareItem(item: FleetAppOrServerUpdateItem): boolean {
  return item.needsPrepare === true || item.status === "needs_prepare";
}

/** goat2-host's reason on a GOAT desktop app row (fleet_updater.rs probe_server): only the app's own updater updates it. */
export const DESKTOP_APP_MANAGED_REASON = "managed by desktop app updater";

export function isThisMachineItem(item: FleetAppOrServerUpdateItem): boolean {
  return item.hostId === "local" || item.transport === "local";
}

export function isHubAppOrServerItem(item: FleetAppOrServerUpdateItem): boolean {
  return item.isHome === true || isThisMachineItem(item);
}

/** A remote Child server row that must wait for Hub updates to finish first. */
export function isChildServerItem(item: FleetAppOrServerUpdateItem): boolean {
  return item.kind === "server" && !isHubAppOrServerItem(item);
}

/** Whether the Hub (Desktop app or local/Home server) still has an available, in-flight, or failed update. */
export function isHubUpdatePending(
  check: FleetUpdateCheckResult | null,
  rowProgress: RowProgressMap,
  desktopAppNeedsUpdate = false,
): boolean {
  if (desktopAppNeedsUpdate) return true;
  if (!check) return false;
  // A Child reads the fleet through its Hub (a remote `isHome` row): that Hub, not this machine, goes first.
  const remoteHub = check.appAndServers.some((item) => item.isHome === true && !isThisMachineItem(item));
  return check.appAndServers.some((item) => {
    if (!isHubAppOrServerItem(item) || isDesktopManagedAppItem(item)) return false;
    if (remoteHub && item.isHome !== true) return false;
    const progress = rowProgress[item.id];
    if (progress?.status === "succeeded" || progress?.status === "skipped") return false;
    return (
      item.status === "update_available" ||
      item.status === "error" ||
      isNeedsPrepareItem(item) ||
      progress?.status === "failed" ||
      progress?.status === "updating" ||
      progress?.status === "unknown_outcome"
    );
  });
}

export function isBlockedByHubFirst(
  item: FleetAppOrServerUpdateItem,
  hubNeedsUpdate: boolean,
): boolean {
  return hubNeedsUpdate && isChildServerItem(item);
}

/** Suppress the checkbox and reason only for the desktop updater's marker. Other app errors must stay visible. */
export function isDesktopManagedAppItem(item: FleetAppOrServerUpdateItem): boolean {
  return item.kind === "app" && item.error?.trim() === DESKTOP_APP_MANAGED_REASON;
}

/** The desktop updater owns the local app row even when the host detects no macOS bundle or version override. */
export function withDesktopAppRow(check: FleetUpdateCheckResult, fallbackName: string): FleetUpdateCheckResult {
  let found = false;
  const appAndServers = check.appAndServers.map((item) => {
    if (item.kind !== "app" || !isThisMachineItem(item)) return item;
    found = true;
    return { ...item, status: "error" as const, needsPrepare: false, error: DESKTOP_APP_MANAGED_REASON };
  });
  if (found) return { ...check, appAndServers };
  const server = check.appAndServers.find((item) => item.kind === "server" && isThisMachineItem(item));
  const app: FleetAppOrServerUpdateItem = {
    id: "local:desktop",
    kind: "app",
    hostId: server?.hostId ?? "local",
    hostName: server?.hostName ?? fallbackName,
    ...(server?.hostSubtitle !== undefined ? { hostSubtitle: server.hostSubtitle } : {}),
    transport: "local",
    status: "error",
    error: DESKTOP_APP_MANAGED_REASON,
  };
  return { ...check, appAndServers: [app, ...appAndServers] };
}

function isTerminalOrUnknownProgress(progress?: RowProgressState): boolean {
  return (
    progress?.status === "succeeded" ||
    progress?.status === "skipped" ||
    progress?.status === "unknown_outcome"
  );
}

export function isSelectableAppServerItem(
  item: FleetAppOrServerUpdateItem,
  progress?: RowProgressState,
  options?: { readonly hubNeedsUpdate?: boolean },
): boolean {
  return (
    item.status === "update_available" &&
    !isNeedsPrepareItem(item) &&
    !isTerminalOrUnknownProgress(progress) &&
    !isBlockedByHubFirst(item, options?.hubNeedsUpdate === true)
  );
}

export function selectableAppServerIds(
  items: ReadonlyArray<FleetAppOrServerUpdateItem>,
  rowProgress: RowProgressMap,
  options?: { readonly hubNeedsUpdate?: boolean },
): ReadonlyArray<string> {
  return items
    .filter((item) => isSelectableAppServerItem(item, rowProgress[item.id], options))
    .map((item) => item.id);
}

export function isSelectableRuntimeItem(
  item: FleetRuntimeUpdateItem,
  progress?: RowProgressState,
): boolean {
  return isRuntimeUpdate(item) && !isTerminalOrUnknownProgress(progress);
}

// An unknown latest version is visible but cannot count as a selectable update.
function isRuntimeUpdate(item: FleetRuntimeUpdateItem): boolean {
  return item.status === "update_available" && (item.targetVersion?.trim() ?? "").length > 0;
}

const VERSION_UNKNOWN_REASONS = new Set([
  "latest_version_unknown",
  "unable to determine latest release version",
]);
const VERSION_REASON_NOTES = {
  latest_version_no_feed: "no_feed",
  latest_version_feed_unreachable: "feed_unreachable",
  latest_version_platform_unknown: "platform_unknown",
} as const;
const INTERNAL_REASON_CODE = /^[a-z][a-z0-9]*(?:_[a-z0-9]+)+$/u;

export type FleetRowNote =
  | { readonly kind: "version_unknown" }
  | { readonly kind: (typeof VERSION_REASON_NOTES)[keyof typeof VERSION_REASON_NOTES] }
  /** An update only that machine can apply (goat2-host fleet_member UPDATE_ON_MACHINE, #4264). */
  | { readonly kind: "update_on_machine" }
  | { readonly kind: "error"; readonly message: string | null };

/** What a row says under its name; `message: null` means an internal code with no wording. */
export function describeFleetRowNote(error: string | null | undefined): FleetRowNote | null {
  const raw = error?.trim() ?? "";
  if (raw.length === 0) return null;
  if (VERSION_UNKNOWN_REASONS.has(raw)) return { kind: "version_unknown" };
  if (raw === "update_on_machine") return { kind: "update_on_machine" };
  if (Object.hasOwn(VERSION_REASON_NOTES, raw)) {
    return { kind: VERSION_REASON_NOTES[raw as keyof typeof VERSION_REASON_NOTES] };
  }
  return { kind: "error", message: INTERNAL_REASON_CODE.test(raw) ? null : raw };
}

export function isOpenCodexRuntime(item: FleetRuntimeUpdateItem): boolean {
  return item.runtime.toLowerCase() === "opencodex";
}

function openCodexFamilyRank(item: FleetRuntimeUpdateItem): number {
  const runtime = item.runtime.toLowerCase();
  if (runtime === "opencodex") return 0;
  return runtime === "opencodex-desktop" ? 1 : 2;
}

function appServerDisplayBucket(item: FleetAppOrServerUpdateItem): number {
  if (isNeedsPrepareItem(item)) return 2;
  if (item.status === "up_to_date") return 3;
  if (item.kind === "app") return 0;
  if (item.status === "update_available") return 1;
  return 3;
}

export function sortAppServerItemsForDisplay(
  items: ReadonlyArray<FleetAppOrServerUpdateItem>,
): ReadonlyArray<FleetAppOrServerUpdateItem> {
  return [...items].sort((a, b) => {
    const bucketDiff = appServerDisplayBucket(a) - appServerDisplayBucket(b);
    if (bucketDiff !== 0) return bucketDiff;

    if (a.kind !== b.kind) {
      return a.kind === "app" ? -1 : 1;
    }

    const aHome = a.isHome === true ? 0 : 1;
    const bHome = b.isHome === true ? 0 : 1;
    if (aHome !== bHome) return aHome - bHome;

    const hostDiff = compareAlpha(a.hostName, b.hostName);
    if (hostDiff !== 0) return hostDiff;

    return compareAlpha(a.id, b.id);
  });
}

function runtimeDisplayBucket(item: FleetRuntimeUpdateItem): number {
  if (isOpenCodexRuntime(item)) {
    return item.isHome === true ? 0 : 1;
  }
  return 2;
}

export function sortRuntimeItemsForDisplay(
  items: ReadonlyArray<FleetRuntimeUpdateItem>,
): ReadonlyArray<FleetRuntimeUpdateItem> {
  return [...items].sort((a, b) => {
    const bucketDiff = runtimeDisplayBucket(a) - runtimeDisplayBucket(b);
    if (bucketDiff !== 0) return bucketDiff;

    const machineDiff = compareAlpha(
      formatMachineDisplayName(a.hostName, a.hostSubtitle),
      formatMachineDisplayName(b.hostName, b.hostSubtitle),
    );
    if (machineDiff !== 0) return machineDiff;

    const labelDiff = compareAlpha(a.runtimeLabel, b.runtimeLabel);
    if (labelDiff !== 0) return labelDiff;

    return compareAlpha(a.id, b.id);
  });
}

export interface RuntimeMachineGroup {
  /** The host the fleet check names the machine by (`local` for this machine). */
  readonly key: string;
  readonly name: string;
  readonly isThisMachine: boolean;
  readonly openCodexRole: "home" | "child" | null;
  /** OpenCodex first, then by runtime name. */
  readonly items: ReadonlyArray<FleetRuntimeUpdateItem>;
  /** The machine did not answer the check in time. */
  readonly offline: boolean;
  /** Why the machine could not be checked, in the host's words. */
  readonly status: string | null;
  /** The status only says this machine reads the fleet through that machine, its Hub, which did not answer: calm. */
  readonly hubNotice?: boolean;
  readonly serverUpdate: { readonly currentVersion: string | null; readonly targetVersion: string } | null;
  readonly autoUpdate: FleetAutoUpdateState | null;
}

function openCodexRoleOf(item: FleetRuntimeUpdateItem): "home" | "child" | null {
  if (!isOpenCodexRuntime(item)) return null;
  if (item.openCodexRole !== undefined) return item.openCodexRole;
  return item.isHome === true ? "home" : "child";
}

function machineRank(group: RuntimeMachineGroup): number {
  if (group.isThisMachine) return 0;
  return group.openCodexRole === "home" ? 1 : 2;
}

/** A failed check may leave only an SSH alias. Strip generated Pen prefixes and preserve custom aliases. */
function machineNameOfAlias(host: string): string {
  for (const prefix of ["goat2-dev-pen-", "goat2-pen-"]) {
    if (host.startsWith(prefix) && host.length > prefix.length) return host.slice(prefix.length);
  }
  return host;
}

export function fleetMachineName(check: FleetUpdateCheckResult, host: string): string {
  const row = check.appAndServers.find((item) => item.hostId === host) ?? check.runtimes.find((item) => item.hostId === host);
  return row ? formatMachineDisplayName(row.hostName, row.hostSubtitle) : machineNameOfAlias(host);
}

/** Reasons a Child gives when the Hub it reads the fleet through could not answer (goat2-contracts FleetHostErrorReason). */
const HUB_REASONS: ReadonlySet<string> = new Set(["hub_unreachable", "hub_too_old"]);

/** What a machine's Retry checks again: the whole fleet for a Hub notice (the Hub answers for every other machine). */
export function retryScope(check: FleetUpdateCheckResult | null, host: string): { readonly hosts?: ReadonlyArray<string> } {
  const hub = (check?.errors ?? []).some((entry) => entry.host === host && HUB_REASONS.has(entry.reason ?? ""));
  return hub ? {} : { hosts: [host] };
}

export function groupRuntimeItemsByMachine(
  check: FleetUpdateCheckResult | null,
  /** Words one machine's check problem (by its `reason` when known); the host's text otherwise. */
  describe: (entry: FleetHostError, machineName: string) => string = (entry) => entry.error,
): ReadonlyArray<RuntimeMachineGroup> {
  if (!check) return [];
  const byHost = new Map<string, FleetRuntimeUpdateItem[]>();
  for (const item of check.runtimes) {
    const list = byHost.get(item.hostId);
    if (list) list.push(item);
    else byHost.set(item.hostId, [item]);
  }
  const timedOut = new Set(check.timedOutHosts ?? []);
  const errorsByHost = new Map<string, FleetHostError[]>();
  for (const entry of check.errors ?? []) {
    const list = errorsByHost.get(entry.host) ?? [];
    list.push(entry);
    errorsByHost.set(entry.host, list);
  }
  const hosts = new Set([...byHost.keys(), ...timedOut, ...errorsByHost.keys()]);

  const groups: RuntimeMachineGroup[] = [];
  for (const host of hosts) {
    const items = [...(byHost.get(host) ?? [])].sort((a, b) => {
      const ocx = openCodexFamilyRank(a) - openCodexFamilyRank(b);
      if (ocx !== 0) return ocx;
      return compareAlpha(a.runtimeLabel, b.runtimeLabel) || compareAlpha(a.id, b.id);
    });
    const servers = check.appAndServers.filter((entry) => entry.hostId === host);
    const first = items[0] ?? servers[0];
    const name = first ? formatMachineDisplayName(first.hostName, first.hostSubtitle) : machineNameOfAlias(host);
    const server = servers.find(
      (entry) => entry.kind === "server" && entry.status === "update_available" && (entry.targetVersion?.trim() ?? "") !== "",
    );
    const role = items.map(openCodexRoleOf).find((value) => value !== null) ?? null;
    const errors = errorsByHost.get(host) ?? [];
    const statuses = [...new Set(errors.map((entry) => describe(entry, name)))];
    groups.push({
      key: host,
      name,
      isThisMachine: host === "local" || items.some((item) => item.targetId === "local"),
      openCodexRole: role,
      items,
      offline: timedOut.has(host),
      status: statuses.length > 0 ? statuses.join(" ") : null,
      ...(errors.length > 0 && errors.every((entry) => HUB_REASONS.has(entry.reason ?? "")) ? { hubNotice: true } : {}),
      serverUpdate: server
        ? { currentVersion: server.currentVersion ?? null, targetVersion: server.targetVersion ?? "" }
        : null,
      autoUpdate: check.autoUpdate?.find((entry) => entry.host === host)?.state ?? null,
    });
  }
  return groups.sort(
    (a, b) => machineRank(a) - machineRank(b) || compareAlpha(a.name, b.name) || compareAlpha(a.key, b.key),
  );
}

export function selectableRuntimeIds(
  items: ReadonlyArray<FleetRuntimeUpdateItem>,
  rowProgress: RowProgressMap,
): ReadonlyArray<string> {
  return items.filter((item) => isSelectableRuntimeItem(item, rowProgress[item.id])).map((item) => item.id);
}

function hasRowProgress(progress?: RowProgressState): boolean {
  return progress !== undefined && progress.status !== "idle";
}

/** Keep progress visible even after the runtime reaches the latest version. */
export function isRuntimeRowShown(item: FleetRuntimeUpdateItem, progress?: RowProgressState): boolean {
  if (hasRowProgress(progress) || isRuntimeUpdate(item)) return true;
  return item.status !== "up_to_date" && describeFleetRowNote(item.error) !== null;
}

export function isAppServerRowShown(item: FleetAppOrServerUpdateItem, progress?: RowProgressState): boolean {
  return item.status !== "up_to_date" || hasRowProgress(progress);
}

export interface ListedRuntimeMachine {
  readonly group: RuntimeMachineGroup;
  readonly rows: ReadonlyArray<FleetRuntimeUpdateItem>;
  /** Rows that can still be picked for an update. */
  readonly updateIds: ReadonlyArray<string>;
  /** No update to pick, but a runtime check did not finish. */
  readonly checkFailed: boolean;
}

/** Rechecking cannot fix a missing feed or an externally managed runtime. Neither alone warrants a listing. */
function isOutOfReachRow(item: FleetRuntimeUpdateItem): boolean {
  if (item.status === "up_to_date" || isRuntimeUpdate(item)) return false;
  const note = describeFleetRowNote(item.error);
  return note?.kind === "no_feed" || (note?.kind === "error" && note.message !== null);
}

export interface OutOfReachRuntimeMachine {
  readonly group: RuntimeMachineGroup;
  readonly rows: ReadonlyArray<FleetRuntimeUpdateItem>;
}

/** Keep unchecked machines separate from those verified up to date. */
export function listRuntimeMachines(
  groups: ReadonlyArray<RuntimeMachineGroup>,
  rowProgress: RowProgressMap,
): {
  readonly listed: ReadonlyArray<ListedRuntimeMachine>;
  readonly outOfReach: ReadonlyArray<OutOfReachRuntimeMachine>;
  readonly upToDate: ReadonlyArray<RuntimeMachineGroup>;
} {
  const listed: ListedRuntimeMachine[] = [];
  const outOfReach: OutOfReachRuntimeMachine[] = [];
  const upToDate: RuntimeMachineGroup[] = [];
  for (const group of groups) {
    const rows = group.items.filter((item) => isRuntimeRowShown(item, rowProgress[item.id]));
    const updateIds = selectableRuntimeIds(rows, rowProgress);
    // An update only that machine can apply is still an update to list, never a failed check.
    const active = rows.filter(
      (item) => isRuntimeUpdate(item) || hasRowProgress(rowProgress[item.id]) || describeFleetRowNote(item.error)?.kind === "update_on_machine",
    );
    const outOfReachRows = rows.filter((item) => !active.includes(item) && isOutOfReachRow(item));
    const failedRows = rows.filter((item) => !active.includes(item) && !outOfReachRows.includes(item));
    const worthListing =
      group.offline ||
      group.status !== null ||
      group.autoUpdate?.outcome === "failed" ||
      failedRows.length > 0 ||
      active.length > 0;
    if (worthListing) {
      listed.push({ group, rows, updateIds, checkFailed: updateIds.length === 0 && failedRows.length > 0 });
    } else if (outOfReachRows.length > 0) {
      outOfReach.push({ group, rows: outOfReachRows });
    } else {
      upToDate.push(group);
    }
  }
  return { listed, outOfReach, upToDate };
}

/** Machines whose every app and server row is already on the latest version, by display name. */
export function upToDateAppServerMachines(
  items: ReadonlyArray<FleetAppOrServerUpdateItem>,
  rowProgress: RowProgressMap,
): ReadonlyArray<{ readonly key: string; readonly name: string }> {
  const shownHosts = new Set(
    items.filter((item) => isAppServerRowShown(item, rowProgress[item.id])).map((item) => item.hostId),
  );
  const machines = new Map<string, string>();
  for (const item of items) {
    if (shownHosts.has(item.hostId) || machines.has(item.hostId)) continue;
    machines.set(item.hostId, formatMachineDisplayName(item.hostName, item.hostSubtitle));
  }
  return Array.from(machines, ([key, name]) => ({ key, name }));
}

export function selectAllState(
  ids: ReadonlyArray<string>,
  selectedIds: ReadonlySet<string>,
): "checked" | "unchecked" | "mixed" {
  const picked = ids.filter((id) => selectedIds.has(id)).length;
  if (picked === 0) return "unchecked";
  return picked === ids.length ? "checked" : "mixed";
}

export function orderSelectedTargetsForApply(
  check: FleetUpdateCheckResult,
  selectedIds: ReadonlySet<string>,
  rowProgress?: RowProgressMap,
  options?: { readonly tab?: FleetUpdateTab; readonly hubNeedsUpdate?: boolean },
): FleetUpdateApplyInput & {
  readonly itemIds: ReadonlyArray<string>;
  readonly targets: ReadonlyArray<FleetUpdateApplyTarget>;
} {
  const targets: FleetUpdateApplyTarget[] = [];
  const seen = new Set<string>();
  const includeAppAndServers = options?.tab === undefined || options.tab === "app_and_servers";
  const includeRuntimes = options?.tab === undefined || options.tab === "runtimes";

  if (includeAppAndServers) {
    for (const item of sortAppServerItemsForDisplay(check.appAndServers)) {
      if (!selectedIds.has(item.id) || seen.has(item.id)) continue;
      if (!isSelectableAppServerItem(item, rowProgress?.[item.id], options)) continue;
      seen.add(item.id);
      targets.push({
        id: item.id,
        category: "app_and_servers",
        kind: item.kind,
        hostId: item.hostId,
        ...(item.targetVersion !== undefined ? { targetVersion: item.targetVersion } : {}),
      });
    }
  }

  if (includeRuntimes) {
    for (const item of sortRuntimeItemsForDisplay(check.runtimes)) {
      if (!selectedIds.has(item.id) || seen.has(item.id)) continue;
      if (!isSelectableRuntimeItem(item, rowProgress?.[item.id])) continue;
      seen.add(item.id);
      targets.push({
        id: item.id,
        category: "runtimes",
        kind: "runtime",
        hostId: item.hostId,
        runtime: item.runtime,
        ...(item.targetVersion !== undefined ? { targetVersion: item.targetVersion } : {}),
      });
    }
  }

  return {
    itemIds: targets.map((target) => target.id),
    targets,
    serverIds: targets.filter((target) => target.category === "app_and_servers").map((target) => target.id),
    runtimeIds: targets.filter((target) => target.category === "runtimes").map((target) => target.id),
  };
}

export function mergeFleetUpdateCheckSelection(
  prevCheck: FleetUpdateCheckResult | null,
  nextCheck: FleetUpdateCheckResult,
  prevSelected: ReadonlySet<string>,
  rowProgress: RowProgressMap,
): Set<string> {
  const prevSeenSelectable = new Set<string>();
  if (prevCheck) {
    for (const item of prevCheck.appAndServers) {
      if (isSelectableAppServerItem(item)) {
        prevSeenSelectable.add(item.id);
      }
    }
    for (const item of prevCheck.runtimes) {
      if (isSelectableRuntimeItem(item)) {
        prevSeenSelectable.add(item.id);
      }
    }
  }

  const nextSelected = new Set<string>();
  for (const item of nextCheck.appAndServers) {
    if (!isSelectableAppServerItem(item, rowProgress[item.id])) continue;
    if (!prevSeenSelectable.has(item.id) || prevSelected.has(item.id)) {
      nextSelected.add(item.id);
    }
  }

  for (const item of nextCheck.runtimes) {
    if (!isSelectableRuntimeItem(item, rowProgress[item.id])) continue;
    if (!prevSeenSelectable.has(item.id) || prevSelected.has(item.id)) {
      nextSelected.add(item.id);
    }
  }

  return nextSelected;
}

export function countFleetUpdateTabs(
  check: FleetUpdateCheckResult | null,
  rowProgress: RowProgressMap,
): { readonly appAndServers: number; readonly runtimes: number; readonly total: number } {
  if (!check) {
    return { appAndServers: 0, runtimes: 0, total: 0 };
  }

  let appAndServers = 0;
  for (const item of check.appAndServers) {
    const progress = rowProgress[item.id];
    if (
      (item.status === "update_available" || isNeedsPrepareItem(item)) &&
      progress?.status !== "succeeded" &&
      progress?.status !== "skipped"
    ) {
      appAndServers += 1;
    }
  }

  let runtimes = 0;
  for (const item of check.runtimes) {
    const progress = rowProgress[item.id];
    if (
      isRuntimeUpdate(item) &&
      progress?.status !== "succeeded" &&
      progress?.status !== "skipped"
    ) {
      runtimes += 1;
    }
  }

  return {
    appAndServers,
    runtimes,
    total: appAndServers + runtimes,
  };
}

// Show confirmed partial results; an empty partial round is still unknown.
// Tab counts remain row counts.
export function countFleetUpdateMachines(
  check: FleetUpdateCheckResult | null,
  rowProgress: RowProgressMap,
): number | null {
  if (!check) return null;
  const hosts = new Set<string>();
  for (const item of check.appAndServers) {
    if (isSelectableAppServerItem(item, rowProgress[item.id])) {
      hosts.add(item.targetId ?? item.hostId);
    }
  }
  for (const item of check.runtimes) {
    if (isSelectableRuntimeItem(item, rowProgress[item.id])) {
      hosts.add(item.targetId ?? item.hostId);
    }
  }
  return hosts.size === 0 && check.checkingMore ? null : hosts.size;
}

export function countSelectedActionable(
  check: FleetUpdateCheckResult | null,
  selectedIds: ReadonlySet<string>,
  rowProgress: RowProgressMap,
  options?: { readonly tab?: FleetUpdateTab; readonly hubNeedsUpdate?: boolean },
): number {
  if (!check || selectedIds.size === 0) return 0;
  const counted = new Set<string>();
  const includeAppAndServers = options?.tab === undefined || options.tab === "app_and_servers";
  const includeRuntimes = options?.tab === undefined || options.tab === "runtimes";

  if (includeAppAndServers) {
    for (const item of check.appAndServers) {
      if (!selectedIds.has(item.id) || counted.has(item.id)) continue;
      if (isSelectableAppServerItem(item, rowProgress[item.id], options)) {
        counted.add(item.id);
      }
    }
  }

  if (includeRuntimes) {
    for (const item of check.runtimes) {
      if (!selectedIds.has(item.id) || counted.has(item.id)) continue;
      if (isSelectableRuntimeItem(item, rowProgress[item.id])) {
        counted.add(item.id);
      }
    }
  }

  return counted.size;
}

export function resolveDefaultActiveTab(
  check: FleetUpdateCheckResult | null,
  rowProgress: RowProgressMap,
): FleetUpdateTab {
  const counts = countFleetUpdateTabs(check, rowProgress);
  if (counts.appAndServers > 0 || counts.total === 0) {
    return "app_and_servers";
  }
  return "runtimes";
}
