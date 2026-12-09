// Multi-machine / fleet account-grouped quota aggregation (ToS-compliant & privacy-safe).
// Consumes ONLY each machine's already-sanctioned host-reported provider probe & ProviderWireUsage metadata.
// Deduplicates shared accounts across machines by (driver, normalizedAccountKey), picks the freshest reading
// per account (never double-counting), and preserves the exact list of machines signed into each account.
import type { MachineRef, MachineState, ServerProviderEntry } from "@goat2/contracts-rs";
import {
  buildQuotaView,
  driverDisplayLabel,
  driverToUsageProviderKind,
  PROVIDER_ORDER,
  providerOrderRank,
  type QuietProvider,
  type QuotaSection,
  type QuotaSectionStatus,
  type QuotaView,
  type QuotaWindowGroup,
  type QuotaWindowItem,
} from "@goat2/usage-model";

export type UsageProviderKind = (typeof PROVIDER_ORDER)[number];

export type FleetMachineFeedStatus = "live" | "loading" | "refused" | "offline";

export interface FleetMachineProviderSource {
  readonly machine: MachineRef;
  readonly isLocal: boolean;
  readonly state: MachineState;
  readonly lastSeenAt: string | null;
  readonly feedStatus: FleetMachineFeedStatus;
  readonly refusal?: string | null;
  readonly entries: ReadonlyArray<ServerProviderEntry> | null;
  /**
   * Where `entries` came from: the machine's own providers list (default), or its last subscribe_fleet_usage readings
   * (usageSources.ts), which carry usage only: no sign-in route, plan or endpoint.
   */
  readonly entriesFrom?: "providers" | "fleetUsage";
}

/**
 * How a card's readings were tied to one account: the host's account key, the signed-in email, nothing (one machine's
 * own reading, "local" here or "unattributed" remote), or "inferred": unattributed readings from several machines whose
 * windows reset at the same second (see {@link likelySameAccountSignature}).
 */
export type FleetAccountAttribution = "keyed" | "email" | "local" | "unattributed" | "inferred";

export interface FleetAccountMachineMember {
  readonly nodeId: string;
  readonly name: string;
  readonly isLocal: boolean;
  readonly online: boolean;
  readonly instanceId: string;
  readonly displayName: string | null;
  readonly checkedAt: string | null;
  readonly status: QuotaSectionStatus | "quiet";
}

export interface FleetAccountQuotaCard {
  readonly id: string;
  readonly driver: string;
  readonly providerKind: UsageProviderKind | null;
  readonly driverLabel: string;
  readonly displayName: string | null;
  /** Primary identity string when known (email or host-masked label); null when unattributed. */
  readonly accountIdentity: string | null;
  /** Raw email when reported locally/by probe (for RedactedSensitiveText); null when masked-only or unknown. */
  readonly accountEmail: string | null;
  /** Masked email or host-computed label (e.g. `a•••@gmail.com`) when available. */
  readonly maskedAccountLabel: string | null;
  /** Plan or auth tier label (e.g. `Pro`, `Max`) when distinct from the email identity. */
  readonly planLabel: string | null;
  readonly attribution: FleetAccountAttribution;
  readonly status: QuotaSectionStatus;
  readonly checkedAt: string | null;
  readonly freshestMachineId: string;
  readonly freshestMachineName: string;
  readonly windows: ReadonlyArray<QuotaWindowItem>;
  readonly groups: ReadonlyArray<QuotaWindowGroup>;
  readonly machines: ReadonlyArray<FleetAccountMachineMember>;
  readonly alsoVia: ReadonlyArray<string>;
}

export interface FleetProviderQuotaGroup {
  readonly driver: string;
  readonly providerKind: UsageProviderKind | null;
  readonly driverLabel: string;
  readonly accounts: ReadonlyArray<FleetAccountQuotaCard>;
  /** Distinct machines reporting at least one account for this provider. */
  readonly machineCount: number;
  readonly readyCount: number;
  readonly exhaustedCount: number;
  readonly staleCount: number;
}

export interface FleetMachineSummary {
  readonly nodeId: string;
  readonly name: string;
  readonly isLocal: boolean;
  readonly state: MachineState;
  readonly online: boolean;
  readonly lastSeenAt: string | null;
  readonly feedStatus: FleetMachineFeedStatus;
  readonly refusal: string | null;
  /** Distinct signed-in/reporting provider accounts on this machine. */
  readonly signedInAccountCount: number;
  /** Number of provider entries with live/stale/exhausted quota windows on this machine. */
  readonly reportingProviderCount: number;
}

export interface FleetProviderSidebarItem {
  readonly kind: UsageProviderKind;
  readonly driver: string;
  readonly label: string;
  readonly accountCount: number;
  readonly machineCount: number;
  /**
   * True when at least one machine reports a reading for this provider, or has it installed and usable (not signed
   * out, not in an error state). False for a provider that is only listed: not installed, signed out or failing
   * everywhere.
   */
  readonly setUp: boolean;
}

export interface FleetReportingSummary {
  readonly totalMachines: number;
  readonly onlineMachines: number;
  readonly offlineMachines: number;
  readonly reportingMachines: number;
  readonly loadingMachines: number;
  readonly refusedMachines: number;
}

export interface FleetQuotaView {
  readonly providers: ReadonlyArray<FleetProviderQuotaGroup>;
  readonly accounts: ReadonlyArray<FleetAccountQuotaCard>;
  readonly quiet: ReadonlyArray<QuietProvider & { readonly machineId: string; readonly machineName: string }>;
  readonly machines: ReadonlyArray<FleetMachineSummary>;
  readonly sidebarProviders: ReadonlyArray<FleetProviderSidebarItem>;
  readonly reporting: FleetReportingSummary;
  readonly totalAccountCount: number;
  readonly totalReportingMachineCount: number;
}

const VALID_ACCOUNT_KEY_RE = /^acct[1-9][0-9]{0,2}_[0-9a-f]{32}$/;

function trimmedNonEmpty(value: string | null | undefined): string | null {
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : null;
}

function normalizedEmail(value: string | null | undefined): string | null {
  const trimmed = trimmedNonEmpty(value);
  if (trimmed === null) return null;
  const lower = trimmed.toLowerCase();
  const at = lower.lastIndexOf("@");
  if (at <= 0 || at >= lower.length - 1) return null;
  if (/[\s\u0000-\u001f\u007f]/.test(lower)) return null;
  return lower;
}

function parseTimestamp(iso: string | null): number {
  if (iso === null) return Number.NEGATIVE_INFINITY;
  const parsed = Date.parse(iso);
  return Number.isFinite(parsed) ? parsed : Number.NEGATIVE_INFINITY;
}

interface ResolvedAccountIdentity {
  readonly dedupeKey: string;
  readonly emailIndexKey: string | null;
  readonly attribution: FleetAccountAttribution;
  readonly accountIdentity: string | null;
  readonly accountEmail: string | null;
  readonly maskedAccountLabel: string | null;
  readonly planLabel: string | null;
}

/**
 * Resolves a ToS-compliant, privacy-safe account grouping key for one provider entry on one machine.
 *
 * Priority:
 * 1. Host-computed `usage.accountKey` (`acct1_<32hex>` from `goat2_p6_fleet_usage` identity rule) — byte-equal merge.
 * 2. Sanctioned `probe.auth.email` (+ optional `workspaceId`) when authenticated without a custom endpoint.
 * 3. Otherwise scoped to `(machine.nodeId, instanceId)` with honest `"local"` or `"unattributed"` attribution; only
 *    {@link mergeLikelySameAccounts} may later fold such entries from several machines into one `"inferred"` card.
 */
export function resolveEntryAccountIdentity(
  entry: ServerProviderEntry,
  machine: MachineRef,
  isLocal: boolean,
): ResolvedAccountIdentity {
  const driver = entry.driver;
  const usageKey = trimmedNonEmpty(entry.usage?.accountKey);
  const usageLabel = trimmedNonEmpty(entry.usage?.accountLabel);
  const rawEmail = normalizedEmail(entry.probe.auth.email);
  const workspaceId = trimmedNonEmpty(entry.probe.auth.workspaceId);
  const hasCustomEndpoint = trimmedNonEmpty(entry.probe.auth.endpoint) !== null;
  const rawPlan = trimmedNonEmpty(entry.probe.auth.label);
  const planLabel =
    rawPlan && rawPlan.toLowerCase() !== rawEmail && rawPlan !== usageLabel ? rawPlan : null;

  const emailIndexKey =
    rawEmail !== null && !hasCustomEndpoint && entry.probe.auth.status !== "unauthenticated"
      ? `${driver}:email:${rawEmail}${workspaceId ? `:${workspaceId}` : ""}`
      : null;

  if (usageKey !== null && VALID_ACCOUNT_KEY_RE.test(usageKey)) {
    return {
      dedupeKey: `${driver}:acct:${usageKey}`,
      emailIndexKey,
      attribution: "keyed",
      accountIdentity: rawEmail ?? usageLabel,
      accountEmail: rawEmail,
      maskedAccountLabel: usageLabel,
      planLabel,
    };
  }

  if (emailIndexKey !== null && rawEmail !== null) {
    return {
      dedupeKey: emailIndexKey,
      emailIndexKey,
      attribution: "email",
      accountIdentity: rawEmail,
      accountEmail: rawEmail,
      maskedAccountLabel: usageLabel,
      planLabel,
    };
  }

  return {
    dedupeKey: `${driver}:unattributed:${machine.nodeId}:${entry.instanceId}`,
    emailIndexKey: null,
    attribution: isLocal ? "local" : "unattributed",
    accountIdentity: null,
    accountEmail: null,
    maskedAccountLabel: null,
    planLabel,
  };
}

interface CandidateReading {
  readonly entry: ServerProviderEntry;
  readonly section: QuotaSection;
  readonly identity: ResolvedAccountIdentity;
  readonly source: FleetMachineProviderSource;
  readonly checkedAtMs: number;
}

function isReadingFresher(candidate: CandidateReading, current: CandidateReading): boolean {
  if (candidate.checkedAtMs !== current.checkedAtMs) {
    return candidate.checkedAtMs > current.checkedAtMs;
  }
  const candOnline = candidate.source.state === "online" ? 1 : 0;
  const currOnline = current.source.state === "online" ? 1 : 0;
  if (candOnline !== currOnline) return candOnline > currOnline;
  const candWindows = candidate.section.windows.length;
  const currWindows = current.section.windows.length;
  if (candWindows !== currWindows) return candWindows > currWindows;
  const candLocal = candidate.source.isLocal ? 1 : 0;
  const currLocal = current.source.isLocal ? 1 : 0;
  if (candLocal !== currLocal) return candLocal > currLocal;
  return candidate.source.machine.nodeId.localeCompare(current.source.machine.nodeId) < 0;
}

/**
 * The no-telemetry fallback for readings no account key or email ties to an account (Codex through OpenCodex or another
 * custom endpoint: the limits are the upstream account's, which the host cannot name). Two such readings are likely
 * the same account when they come from the same driver over the same kind of route (custom endpoint or native login,
 * never mixed), name the same plan, and every window has the same id, kind and length and resets at the same second.
 * At least one of those resets must fall off the whole minute: a rolling window (Codex's 5-hour and weekly windows)
 * resets a fixed length after the account's own first request, at an arbitrary second, while a calendar reset
 * (billing month, midnight) is shared by many accounts and lands on a whole minute, so it never counts as evidence on
 * its own. Two accounts then match only when their rolling windows started in the same second. Null when the reading
 * is attributed or has no such reset. The data never leaves the client: it is the readings each machine already reports.
 */
function likelySameAccountSignature(bucket: AccountBucket): string | null {
  const { winner } = bucket;
  const { attribution } = winner.identity;
  if (attribution !== "unattributed" && attribution !== "local") return null;
  // A fleet usage reading carries only the route the host read from the probe (Track C-2), no plan. A custom-route
  // reading compares as plan-less, as an OpenCodex login names none; a native one, or one from an older host (no
  // route), is never evidence that two readings share an account.
  let route: string;
  let plan: string;
  if (winner.source.entriesFrom === "fleetUsage") {
    if (winner.entry.usage?.route !== "custom") return null;
    route = "custom";
    plan = "";
  } else {
    const auth = winner.entry.probe.auth;
    route = trimmedNonEmpty(auth.endpoint) !== null ? "custom" : "native";
    plan = trimmedNonEmpty(auth.label)?.toLowerCase() ?? "";
  }
  const windows: string[] = [];
  let rollingResets = 0;
  for (const item of winner.section.windows) {
    const resetMs = item.resetsAt === null ? Number.NaN : Date.parse(item.resetsAt);
    const resetSecond = Number.isFinite(resetMs) ? Math.floor(resetMs / 1000) : null;
    if (resetSecond !== null && resetSecond % 60 !== 0) rollingResets += 1;
    windows.push([item.id, item.kind, item.window.windowDurationMins ?? "-", resetSecond ?? "-"].join(":"));
  }
  if (rollingResets === 0) return null;
  windows.sort();
  return JSON.stringify([winner.section.driver, route, plan, windows]);
}

/** A short stable id for an inferred card: FNV-1a of its signature (reset times, no identity). */
function signatureId(signature: string): string {
  let hash = 0x811c9dc5;
  for (let i = 0; i < signature.length; i += 1) {
    hash ^= signature.charCodeAt(i);
    hash = Math.imul(hash, 0x01000193) >>> 0;
  }
  return hash.toString(16).padStart(8, "0");
}

/**
 * Folds unattributed buckets from two or more machines with the same {@link likelySameAccountSignature} into one
 * "inferred" bucket: the freshest reading wins and every machine is listed. Keyed and email buckets never take part,
 * and a group with two instances on one machine is left alone (which of them would the machine's row show?). The
 * card id comes from the signature, so it stays put while machines join or leave the group.
 */
function mergeLikelySameAccounts(target: Map<string, AccountBucket>): void {
  const keysBySignature = new Map<string, string[]>();
  for (const [key, bucket] of target) {
    const signature = likelySameAccountSignature(bucket);
    if (signature === null) continue;
    const keys = keysBySignature.get(signature);
    if (keys) keys.push(key);
    else keysBySignature.set(signature, [key]);
  }
  for (const [signature, keys] of keysBySignature) {
    const buckets = keys.map((key) => target.get(key)).filter((b): b is AccountBucket => b !== undefined);
    const first = buckets[0];
    const memberIds = buckets.flatMap((bucket) => [...bucket.membersByNode.keys()]);
    const machineIds = new Set(memberIds);
    if (first === undefined || machineIds.size < 2 || machineIds.size !== memberIds.length) continue;
    let winner = first.winner;
    const membersByNode = new Map<string, FleetAccountMachineMember>();
    const alsoVia = new Set<string>();
    for (const bucket of buckets) {
      if (isReadingFresher(bucket.winner, winner)) winner = bucket.winner;
      for (const [nodeId, member] of bucket.membersByNode) {
        const previous = membersByNode.get(nodeId);
        if (!previous || parseTimestamp(member.checkedAt) > parseTimestamp(previous.checkedAt)) {
          membersByNode.set(nodeId, member);
        }
      }
      for (const via of bucket.alsoVia) alsoVia.add(via);
    }
    for (const key of keys) target.delete(key);
    // Two signatures whose 32-bit ids collide keep both cards: the later one takes a suffix.
    const baseKey = `${winner.section.driver}:likely:${signatureId(signature)}`;
    let mergedKey = baseKey;
    for (let n = 2; target.has(mergedKey); n += 1) mergedKey = `${baseKey}-${n}`;
    target.set(mergedKey, {
      winner: { ...winner, identity: { ...winner.identity, dedupeKey: mergedKey, attribution: "inferred" } },
      membersByNode,
      alsoVia,
    });
  }
}

/** {@link FleetProviderSidebarItem.setUp} for one entry without a reading. */
function entryIsSetUp(entry: ServerProviderEntry): boolean {
  return (
    entry.enabled &&
    entry.probe.installed &&
    entry.probe.auth.status !== "unauthenticated" &&
    entry.probe.status !== "error" &&
    entry.probe.status !== "disabled"
  );
}

function compareMembers(left: FleetAccountMachineMember, right: FleetAccountMachineMember): number {
  if (left.isLocal !== right.isLocal) return left.isLocal ? -1 : 1;
  if (left.online !== right.online) return left.online ? -1 : 1;
  return left.name.localeCompare(right.name) || left.nodeId.localeCompare(right.nodeId);
}

function compareMachineSummaries(left: FleetMachineSummary, right: FleetMachineSummary): number {
  if (left.isLocal !== right.isLocal) return left.isLocal ? -1 : 1;
  if (left.online !== right.online) return left.online ? -1 : 1;
  return left.name.localeCompare(right.name) || left.nodeId.localeCompare(right.nodeId);
}

function compareAccountCards(left: FleetAccountQuotaCard, right: FleetAccountQuotaCard): number {
  const rankDiff = providerOrderRank(left.driver) - providerOrderRank(right.driver);
  if (rankDiff !== 0) return rankDiff;
  const exhaustedDiff = (left.status === "exhausted" ? 0 : 1) - (right.status === "exhausted" ? 0 : 1);
  if (exhaustedDiff !== 0) return exhaustedDiff;
  const machineDiff = right.machines.length - left.machines.length;
  if (machineDiff !== 0) return machineDiff;
  const leftName = left.accountIdentity ?? left.displayName ?? left.freshestMachineName;
  const rightName = right.accountIdentity ?? right.displayName ?? right.freshestMachineName;
  return leftName.localeCompare(rightName) || left.id.localeCompare(right.id);
}

function countSignedInAccounts(entries: ReadonlyArray<ServerProviderEntry>, machine: MachineRef, isLocal: boolean): number {
  const keys = new Set<string>();
  for (const entry of entries) {
    if (!entry.enabled) continue;
    const hasWindows = Array.isArray(entry.usage?.windows) && entry.usage.windows.length > 0;
    const isAuthenticated = entry.probe.auth.status === "authenticated";
    if (!hasWindows && !isAuthenticated) continue;
    keys.add(resolveEntryAccountIdentity(entry, machine, isLocal).dedupeKey);
  }
  return keys.size;
}

interface AccountBucket {
  winner: CandidateReading;
  readonly membersByNode: Map<string, FleetAccountMachineMember>;
  readonly alsoVia: Set<string>;
}

/**
 * Aggregates sanctioned provider quota readings across all fleet machines into account-grouped cards.
 *
 * - Groups readings by `(driver, normalizedAccountKey)` so e.g. 4 Antigravity accounts shared across
 *   20 machines render as 4 account cards (never 20 duplicate quota cards).
 * - Picks the freshest reading per account while tracking every machine signed into that account.
 * - Keeps unattributed entries separate per machine unless their windows reset at the same second (one
 *   "Likely the same account" card), and reports offline/loading/refused counts honestly.
 */
export function buildFleetAccountQuotaView(input: {
  readonly sources: ReadonlyArray<FleetMachineProviderSource>;
  readonly now: number;
  readonly hiddenProviders?: ReadonlySet<UsageProviderKind>;
}): FleetQuotaView {
  const { sources, now, hiddenProviders = new Set<UsageProviderKind>() } = input;

  const machineSummaries: FleetMachineSummary[] = [];
  const allBuckets = new Map<string, AccountBucket>();
  const allByEmailKey = new Map<string, string>();
  const filteredBuckets = new Map<string, AccountBucket>();
  const filteredByEmailKey = new Map<string, string>();
  const filteredQuiet: Array<QuietProvider & { readonly machineId: string; readonly machineName: string }> = [];
  const pendingQuiet: Array<{
    readonly item: QuietProvider;
    readonly entry: ServerProviderEntry;
    readonly source: FleetMachineProviderSource;
    readonly online: boolean;
  }> = [];

  let onlineMachines = 0;
  let offlineMachines = 0;
  let reportingMachines = 0;
  let loadingMachines = 0;
  let refusedMachines = 0;

  for (const source of sources) {
    const online = source.state === "online";
    if (online) onlineMachines += 1;
    else offlineMachines += 1;

    if (source.feedStatus === "live" && source.entries !== null) {
      reportingMachines += 1;
    } else if (source.feedStatus === "loading") {
      loadingMachines += 1;
    } else if (source.feedStatus === "refused") {
      refusedMachines += 1;
    }

    const entries = source.entries ?? [];
    const entryById = new Map<string, ServerProviderEntry>();
    for (const entry of entries) {
      entryById.set(entry.instanceId, entry);
    }

    // Build unfiltered view once to compute accurate sidebar provider & machine counts.
    const unfilteredView: QuotaView = buildQuotaView(entries, now, new Set());
    const signedInAccountCount = countSignedInAccounts(entries, source.machine, source.isLocal);

    machineSummaries.push({
      nodeId: source.machine.nodeId,
      name: source.machine.name.trim() || source.machine.nodeId,
      isLocal: source.isLocal,
      state: source.state,
      online,
      lastSeenAt: source.lastSeenAt,
      feedStatus: source.feedStatus,
      refusal: source.refusal ?? null,
      signedInAccountCount,
      reportingProviderCount: unfilteredView.sections.length,
    });

    const addSectionToBuckets = (
      target: Map<string, AccountBucket>,
      emailIndex: Map<string, string>,
      section: QuotaSection,
    ) => {
      const entry = entryById.get(section.instanceId);
      if (!entry) return;
      const identity = resolveEntryAccountIdentity(entry, source.machine, source.isLocal);
      const checkedAtMs = parseTimestamp(section.checkedAt);
      const candidate: CandidateReading = {
        entry,
        section,
        identity,
        source,
        checkedAtMs,
      };
      const member: FleetAccountMachineMember = {
        nodeId: source.machine.nodeId,
        name: source.machine.name.trim() || source.machine.nodeId,
        isLocal: source.isLocal,
        online,
        instanceId: entry.instanceId,
        displayName: section.displayName,
        checkedAt: section.checkedAt,
        status: section.status,
      };

      const matchedKey = target.has(identity.dedupeKey)
        ? identity.dedupeKey
        : identity.emailIndexKey
          ? emailIndex.get(identity.emailIndexKey)
          : undefined;
      const existing = matchedKey ? target.get(matchedKey) : undefined;
      if (!matchedKey || !existing) {
        const membersByNode = new Map<string, FleetAccountMachineMember>();
        membersByNode.set(member.nodeId, member);
        target.set(identity.dedupeKey, {
          winner: candidate,
          membersByNode,
          alsoVia: new Set(section.alsoVia),
        });
        if (identity.emailIndexKey) {
          emailIndex.set(identity.emailIndexKey, identity.dedupeKey);
        }
        return;
      }

      // Promote an email-only bucket to the canonical keyed acct1_ ID when a keyed reading arrives later.
      let bucketKey = matchedKey;
      if (identity.attribution === "keyed" && existing.winner.identity.attribution !== "keyed") {
        target.delete(bucketKey);
        bucketKey = identity.dedupeKey;
        target.set(bucketKey, existing);
        if (existing.winner.identity.emailIndexKey) {
          emailIndex.set(existing.winner.identity.emailIndexKey, bucketKey);
        }
      }
      if (identity.emailIndexKey) {
        emailIndex.set(identity.emailIndexKey, bucketKey);
      }

      // Preserve the best reading per machine if the same machine has 2 instances of the same account.
      const prevMember = existing.membersByNode.get(member.nodeId);
      if (!prevMember || parseTimestamp(member.checkedAt) > parseTimestamp(prevMember.checkedAt)) {
        existing.membersByNode.set(member.nodeId, member);
      }
      for (const via of section.alsoVia) existing.alsoVia.add(via);

      const mergeRichIdentity = (
        primary: ResolvedAccountIdentity,
        secondary: ResolvedAccountIdentity,
      ): ResolvedAccountIdentity => {
        const accountEmail = primary.accountEmail ?? secondary.accountEmail;
        const maskedAccountLabel = primary.maskedAccountLabel ?? secondary.maskedAccountLabel;
        const planLabel = primary.planLabel ?? secondary.planLabel;
        const attribution =
          primary.attribution === "keyed" || secondary.attribution === "keyed"
            ? "keyed"
            : primary.attribution;
        const dedupeKey =
          primary.attribution === "keyed"
            ? primary.dedupeKey
            : secondary.attribution === "keyed"
              ? secondary.dedupeKey
              : primary.dedupeKey;
        return {
          ...primary,
          dedupeKey,
          emailIndexKey: primary.emailIndexKey ?? secondary.emailIndexKey,
          attribution,
          accountEmail,
          maskedAccountLabel,
          planLabel,
          accountIdentity: accountEmail ?? maskedAccountLabel ?? primary.accountIdentity ?? secondary.accountIdentity,
        };
      };

      if (isReadingFresher(candidate, existing.winner)) {
        existing.winner = {
          ...candidate,
          identity: mergeRichIdentity(candidate.identity, existing.winner.identity),
        };
      } else {
        existing.winner = {
          ...existing.winner,
          identity: mergeRichIdentity(existing.winner.identity, candidate.identity),
        };
      }
    };

    for (const section of unfilteredView.sections) {
      addSectionToBuckets(allBuckets, allByEmailKey, section);
      if (section.providerKind === null || !hiddenProviders.has(section.providerKind)) {
        addSectionToBuckets(filteredBuckets, filteredByEmailKey, section);
      }
    }

    for (const item of unfilteredView.quiet) {
      const entry = entryById.get(item.instanceId);
      if (!entry) continue;
      pendingQuiet.push({ item, entry, source, online });
    }
  }

  // Second pass: attach quiet entries after all machines' live sections are bucketed so attachment
  // is completely order-independent and merges email-only quiet entries into matching keyed buckets.
  const findBucket = (
    target: Map<string, AccountBucket>,
    emailIndex: Map<string, string>,
    identity: ResolvedAccountIdentity,
  ): AccountBucket | undefined => {
    const direct = target.get(identity.dedupeKey);
    if (direct) return direct;
    if (!identity.emailIndexKey) return undefined;
    const mappedKey = emailIndex.get(identity.emailIndexKey);
    return mappedKey ? target.get(mappedKey) : undefined;
  };

  for (const { item, entry, source, online } of pendingQuiet) {
    const identity = resolveEntryAccountIdentity(entry, source.machine, source.isLocal);
    const isVisible = item.providerKind === null || !hiddenProviders.has(item.providerKind);

    const allMatch = findBucket(allBuckets, allByEmailKey, identity);
    if (allMatch && !allMatch.membersByNode.has(source.machine.nodeId)) {
      allMatch.membersByNode.set(source.machine.nodeId, {
        nodeId: source.machine.nodeId,
        name: source.machine.name.trim() || source.machine.nodeId,
        isLocal: source.isLocal,
        online,
        instanceId: entry.instanceId,
        displayName: item.displayName,
        checkedAt: null,
        status: "quiet",
      });
    }

    if (!isVisible) continue;
    // A CLI that is not installed on the machine has no reading to wait for, whatever its sign-in or availability
    // state; the sidebar's "Not set up" row and Providers cover it. Listing it per machine would name every missing
    // CLI on every machine of the fleet.
    if (!item.installed) continue;

    const filteredMatch = findBucket(filteredBuckets, filteredByEmailKey, identity);
    if (filteredMatch) {
      if (!filteredMatch.membersByNode.has(source.machine.nodeId)) {
        filteredMatch.membersByNode.set(source.machine.nodeId, {
          nodeId: source.machine.nodeId,
          name: source.machine.name.trim() || source.machine.nodeId,
          isLocal: source.isLocal,
          online,
          instanceId: entry.instanceId,
          displayName: item.displayName,
          checkedAt: null,
          status: "quiet",
        });
      }
    } else {
      filteredQuiet.push({
        ...item,
        machineId: source.machine.nodeId,
        machineName: source.machine.name.trim() || source.machine.nodeId,
      });
    }
  }

  mergeLikelySameAccounts(allBuckets);
  mergeLikelySameAccounts(filteredBuckets);

  const bucketToCard = (key: string, bucket: AccountBucket): FleetAccountQuotaCard => {
    const { winner } = bucket;
    const members = [...bucket.membersByNode.values()].sort(compareMembers);
    const freshestMachineName =
      winner.source.machine.name.trim() || winner.source.machine.nodeId;
    return {
      id: key,
      driver: winner.section.driver,
      providerKind: winner.section.providerKind,
      driverLabel: winner.section.driverLabel,
      displayName: winner.section.displayName,
      accountIdentity: winner.identity.accountIdentity,
      accountEmail: winner.identity.accountEmail,
      maskedAccountLabel: winner.identity.maskedAccountLabel,
      planLabel: winner.identity.planLabel,
      attribution: winner.identity.attribution,
      status: winner.section.status,
      checkedAt: winner.section.checkedAt,
      freshestMachineId: winner.source.machine.nodeId,
      freshestMachineName,
      windows: winner.section.windows,
      groups: winner.section.groups,
      machines: members,
      alsoVia: [...bucket.alsoVia],
    };
  };

  const accounts = [...filteredBuckets.entries()]
    .map(([key, bucket]) => bucketToCard(key, bucket))
    .sort(compareAccountCards);

  // Group visible account cards by driver for crisp section headers ("Antigravity · 4 accounts across 20 machines").
  const groupMap = new Map<string, FleetAccountQuotaCard[]>();
  for (const card of accounts) {
    const list = groupMap.get(card.driver);
    if (list) list.push(card);
    else groupMap.set(card.driver, [card]);
  }

  const providers: FleetProviderQuotaGroup[] = [...groupMap.entries()]
    .map(([driver, groupAccounts]) => {
      const machineIds = new Set<string>();
      let readyCount = 0;
      let exhaustedCount = 0;
      let staleCount = 0;
      for (const account of groupAccounts) {
        for (const member of account.machines) machineIds.add(member.nodeId);
        if (account.status === "live") readyCount += 1;
        else if (account.status === "exhausted") exhaustedCount += 1;
        else staleCount += 1;
      }
      return {
        driver,
        providerKind: driverToUsageProviderKind(driver),
        driverLabel: driverDisplayLabel(driver),
        accounts: groupAccounts,
        machineCount: machineIds.size,
        readyCount,
        exhaustedCount,
        staleCount,
      };
    })
    .sort((left, right) => providerOrderRank(left.driver) - providerOrderRank(right.driver));

  // Build unfiltered sidebar provider counts so filtering by one provider never hides the other sidebar rows.
  const sidebarProviderMap = new Map<
    UsageProviderKind,
    { driver: string; label: string; accountKeys: Set<string>; machineIds: Set<string>; setUp: boolean }
  >();
  for (const [key, bucket] of allBuckets.entries()) {
    const kind = bucket.winner.section.providerKind;
    if (kind === null) continue;
    let item = sidebarProviderMap.get(kind);
    if (!item) {
      item = {
        driver: bucket.winner.section.driver,
        label: bucket.winner.section.driverLabel,
        accountKeys: new Set(),
        machineIds: new Set(),
        setUp: true,
      };
      sidebarProviderMap.set(kind, item);
    }
    item.accountKeys.add(key);
    for (const memberId of bucket.membersByNode.keys()) item.machineIds.add(memberId);
  }
  // Also include enabled providers that exist in entries even if they have no quota reading yet.
  for (const source of sources) {
    for (const entry of source.entries ?? []) {
      if (!entry.enabled) continue;
      const kind = driverToUsageProviderKind(entry.driver);
      if (kind === null) continue;
      const existing = sidebarProviderMap.get(kind);
      if (existing) {
        if (!existing.setUp && entryIsSetUp(entry)) existing.setUp = true;
      } else {
        sidebarProviderMap.set(kind, {
          driver: entry.driver,
          label: driverDisplayLabel(entry.driver),
          accountKeys: new Set(),
          machineIds: new Set(),
          setUp: entryIsSetUp(entry),
        });
      }
    }
  }

  const sidebarProviders: FleetProviderSidebarItem[] = [...sidebarProviderMap.entries()]
    .map(([kind, info]) => ({
      kind,
      driver: info.driver,
      label: info.label,
      accountCount: info.accountKeys.size,
      machineCount: info.machineIds.size,
      setUp: info.setUp,
    }))
    .sort((left, right) => providerOrderRank(left.driver) - providerOrderRank(right.driver));

  const distinctReportingMachines = new Set<string>();
  for (const account of accounts) {
    for (const member of account.machines) distinctReportingMachines.add(member.nodeId);
  }

  machineSummaries.sort(compareMachineSummaries);

  return {
    providers,
    accounts,
    quiet: filteredQuiet,
    machines: machineSummaries,
    sidebarProviders,
    reporting: {
      totalMachines: sources.length,
      onlineMachines,
      offlineMachines,
      reportingMachines,
      loadingMachines,
      refusedMachines,
    },
    totalAccountCount: accounts.length,
    totalReportingMachineCount: distinctReportingMachines.size,
  };
}
