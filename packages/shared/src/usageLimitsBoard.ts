import type { ServerProvider, UsageLimitSourceSnapshots } from "@goat2/contracts";

import { freshWindows, isWindowExhausted, type VerdictWindow } from "./quotaVerdict.ts";
import {
  collectLimitAccounts,
  collectLimitPools,
  displayLimitWindows,
  formatDuration,
  limitAccountKeys,
  limitsNotice,
  localLimits,
  providersWithLimits,
  routedThroughOpenCodex,
  sourceAccountName,
  type LimitAccount,
  type LimitOrigin,
  type LimitPool,
  type LimitPoolWindow,
  type LimitPresentations,
} from "./usageLimits.ts";
import { availabilityText, collectOpenCodexPools } from "./usageLimitsOpenCodex.ts";

/** Usage › Limits as people read it: per provider, accounts grouped by where GOAT learned of them. */
export type LimitRowStatus = "ready" | "blocked" | "unknown" | "paused" | "reauth";

export interface LimitBoardRow {
  readonly key: string;
  readonly driver: ServerProvider["driver"];
  readonly name: string | null;
  readonly email: string | undefined;
  readonly plan: string | undefined;
  /** Null for an account that reports no reading, which never joins pooled math. */
  readonly account: LimitAccount | null;
  readonly status: LimitRowStatus;
  /** When every exhausted window has reset; null when a reset time is unknown. */
  readonly releaseAt: number | null;
  readonly note: string | undefined;
  readonly alsoVia: readonly string[];
  /** Counts toward the provider's verdict. */
  readonly active: boolean;
}

export interface LimitBoardGroup {
  readonly key: string;
  readonly kind: LimitOrigin["kind"];
  readonly title: string;
  readonly detail: string | undefined;
  /** Why GOAT could not read this pool; the group has no rows then. */
  readonly unreadable: string | undefined;
  /** The pool's own readings as OpenCodex reports them, as quota left. */
  readonly poolReadings: string | undefined;
  /** Pool-wide blocks for this pool only. */
  readonly blocks: readonly string[];
  readonly pool: LimitPool | undefined;
  readonly windows: readonly LimitPoolWindow[];
  readonly rows: readonly LimitBoardRow[];
}

export interface LimitBoardSection {
  readonly driver: ServerProvider["driver"];
  readonly verdict: { readonly tone: "ready" | "blocked" | "unknown"; readonly text: string };
  readonly groups: readonly LimitBoardGroup[];
}

const ORIGIN_RANK: Record<LimitOrigin["kind"], number> = { pool: 0, login: 1, proxy: 2 };
/** Only Codex and Claude route through an OpenCodex pool. */
const DRIVER_NAME: Partial<Record<string, string>> = { codex: "Codex", claudeAgent: "Claude" };
const SHOWN_IN: Record<LimitOrigin["kind"], number> = { login: 0, pool: 1, proxy: 2 };
const STATUS_RANK: Record<LimitRowStatus, number> = {
  ready: 0,
  blocked: 1,
  unknown: 2,
  paused: 3,
  reauth: 4,
};

/** OpenCodex Home ids are `home_<hex>`; six hex digits tell Homes apart without the full id. */
function homeLabel(homeId: string | undefined, sourceLabel: string): string {
  if (homeId === undefined) return sourceLabel.replace(/^via /, "");
  const hex = /^home_([0-9a-f]{6})/i.exec(homeId)?.[1];
  return `Home ${hex ?? homeId}`;
}

function originName(origin: LimitOrigin): string {
  if (origin.kind === "login") return "a direct login";
  if (origin.kind === "pool") return `OpenCodex pool ${homeLabel(origin.homeId, origin.label)}`;
  return origin.label;
}

function primaryOrigin(origins: readonly LimitOrigin[]): LimitOrigin {
  return (
    [...origins].sort((left, right) => SHOWN_IN[left.kind] - SHOWN_IN[right.kind])[0] ?? {
      kind: "login",
    }
  );
}

function groupKey(origin: LimitOrigin, account: LimitAccount | null, environments: string[]) {
  if (origin.kind === "pool") return `pool:${origin.homeId ?? origin.label}`;
  if (origin.kind === "proxy") return `proxy:${origin.label}`;
  void account;
  return `login:${[...environments].sort().join("\u0000")}`;
}

/** One time policy for every verdict: stale and passed readings drop out; exhaustion wins. */
function limitRowStatus(
  account: Pick<LimitAccount, "limits" | "state" | "observedAt">,
  now: number,
): Pick<LimitBoardRow, "status" | "releaseAt" | "note"> {
  if (account.state === "paused") return { status: "paused", releaseAt: null, note: undefined };
  if (account.state === "reauth") return { status: "reauth", releaseAt: null, note: undefined };
  const readings = freshWindows<VerdictWindow>(
    [...account.limits.windows, ...(account.limits.availability ?? [])],
    account.limits.checkedAt,
    now,
  );
  const gates = readings.filter((window) => window.scopeModel === undefined);
  const spent = gates.filter((window) => isWindowExhausted(window, now));
  const scoped = readings
    .filter((window) => window.scopeModel !== undefined && isWindowExhausted(window, now))
    .map((window) => (window.scopeModel ?? "").replace(/^family:/, ""));
  const note = scoped.length > 0 ? `${scoped.join(", ")} blocked` : undefined;
  if (spent.length > 0) {
    const resets = spent.map((window) =>
      window.resetsAt === undefined ? Number.NaN : Date.parse(window.resetsAt),
    );
    const known = resets.every(Number.isFinite);
    return { status: "blocked", releaseAt: known ? Math.max(...resets) : null, note };
  }
  // OpenCodex can judge an account exhausted from a window GOAT cannot show (one with no
  // percentage), so a fresh "exhausted" state blocks on its own; a stale one proves nothing.
  const observed = Date.parse(account.observedAt ?? account.limits.checkedAt);
  if (account.state === "exhausted" && now - observed <= STATE_MAX_AGE_MS)
    return { status: "blocked", releaseAt: null, note };
  if (gates.length === 0)
    return { status: "unknown", releaseAt: null, note: note ?? "No current reading" };
  return { status: "ready", releaseAt: null, note };
}

/** Matches quotaVerdict's freshness window for readings. */
const STATE_MAX_AGE_MS = 5 * 60 * 1000;

/** OpenCodex's pool-wide block outranks member readings, but only inside that pool's group. */
function underPoolBlock(rows: readonly LimitBoardRow[], blocks: ReadonlyArray<VerdictWindow>) {
  const gate = blocks.filter((block) => block.scopeModel === undefined);
  if (gate.length === 0) return rows;
  const resets = gate.map((block) =>
    block.resetsAt === undefined ? Number.NaN : Date.parse(block.resetsAt),
  );
  const releaseAt = resets.every(Number.isFinite) ? Math.max(...resets) : null;
  return rows.map((row) => {
    if (row.status === "ready" || row.status === "unknown")
      return {
        ...row,
        status: "blocked" as const,
        releaseAt,
        note: "OpenCodex reports every account blocked",
      };
    if (row.status !== "blocked") return row;
    // Usable only once both its own block and the pool's have lifted.
    const later =
      row.releaseAt === null || releaseAt === null ? null : Math.max(row.releaseAt, releaseAt);
    return { ...row, releaseAt: later };
  });
}

/** The tightest quota left among the readings that decide the status. */
function headroom(row: LimitBoardRow, now: number) {
  const limits = row.account?.limits;
  if (limits === undefined) return 0;
  return Math.min(
    ...freshWindows(limits.windows, limits.checkedAt, now)
      .filter((window) => window.scopeModel === undefined)
      .map((window) => 100 - window.usedPercent),
  );
}

const compareRows = (now: number) => (left: LimitBoardRow, right: LimitBoardRow) =>
  STATUS_RANK[left.status] - STATUS_RANK[right.status] ||
  (left.status === "ready" ? headroom(right, now) - headroom(left, now) : 0) ||
  (left.status === "blocked"
    ? (left.releaseAt ?? Number.POSITIVE_INFINITY) - (right.releaseAt ?? Number.POSITIVE_INFINITY)
    : 0) ||
  (left.name ?? left.email ?? left.key).localeCompare(right.name ?? right.email ?? right.key);

function limitVerdict(rows: readonly LimitBoardRow[], now: number) {
  const active = rows.filter((row) => row.active);
  const count = (status: LimitRowStatus) => active.filter((row) => row.status === status).length;
  const excluded = rows.filter((row) => row.status === "paused" || row.status === "reauth").length;
  const suffix = excluded > 0 ? ` · ${excluded} paused or signed out` : "";
  const ready = count("ready");
  const blocked = count("blocked");
  const unknown = count("unknown");
  if (active.length === 0) return { tone: "unknown" as const, text: `No active accounts${suffix}` };
  if (ready > 0)
    return { tone: "ready" as const, text: `${ready} of ${active.length} ready${suffix}` };
  const releases = active.flatMap((row) =>
    row.status === "blocked" && row.releaseAt !== null ? [row.releaseAt] : [],
  );
  const parts =
    blocked === active.length
      ? ["All active accounts blocked"]
      : [blocked > 0 ? `${blocked} blocked` : "", unknown > 0 ? `${unknown} no reading` : ""];
  const next =
    releases.length > 0
      ? ` · next frees in ${formatDuration(Math.min(...releases) - now)}`
      : blocked > 0
        ? " · release time unknown"
        : "";
  return {
    tone: blocked > 0 ? ("blocked" as const) : ("unknown" as const),
    text: parts.filter(Boolean).join(" · ") + next + suffix,
  };
}

interface Pending {
  readonly origin: LimitOrigin;
  readonly environments: string[];
  readonly row: LimitBoardRow;
}

function readingRow(account: LimitAccount, now: number): Pending {
  const origins = account.origins ?? [{ kind: "login" as const }];
  const origin = primaryOrigin(origins);
  return {
    origin,
    environments: account.environments.map((environment) => environment.label),
    row: {
      key: account.key,
      driver: account.driver,
      name: account.poolName ?? account.displayName,
      email: account.email,
      plan: account.plan,
      account,
      ...limitRowStatus(account, now),
      alsoVia: origins.filter((other) => other !== origin).map(originName),
      active: account.aggregated !== false,
    },
  };
}

function noReadingRow(
  base: Omit<LimitBoardRow, "account" | "status" | "releaseAt" | "alsoVia" | "active" | "note">,
  report: { readonly state?: LimitAccount["state"]; readonly observedAt?: string | undefined },
  note: string,
  now: number,
): LimitBoardRow {
  const { state, observedAt } = report;
  // A fresh "exhausted" can be OpenCodex's only evidence when its window has no percentage.
  const exhausted =
    state === "exhausted" &&
    observedAt !== undefined &&
    now - Date.parse(observedAt) <= STATE_MAX_AGE_MS;
  const status =
    state === "paused"
      ? "paused"
      : state === "reauth"
        ? "reauth"
        : exhausted
          ? "blocked"
          : "unknown";
  return {
    ...base,
    account: null,
    status,
    releaseAt: null,
    note: status === "unknown" ? note : undefined,
    alsoVia: [],
    active: status === "unknown" || status === "blocked",
  };
}

function newestSources(presentations: LimitPresentations) {
  const newest = new Map<string, UsageLimitSourceSnapshots[number]>();
  for (const presentation of presentations.values()) {
    for (const source of presentation.serverConfig?.usageLimitSources ?? []) {
      if (source.homeId === undefined) continue;
      const previous = newest.get(source.homeId);
      if (previous === undefined || Date.parse(source.checkedAt) > Date.parse(previous.checkedAt))
        newest.set(source.homeId, source);
    }
  }
  return newest;
}

/** Rows and pool states collectLimitAccounts leaves out because they carry no reading. */
function withoutReadings(presentations: LimitPresentations, now: number) {
  const pending: Pending[] = [];
  const unreadable = new Map<ServerProvider["driver"], { messages: Set<string>; via: string[] }>();
  // Same identity as collectLimitAccounts: an account with a reading anywhere, or one already
  // listed without one, is not listed again.
  const resolveKey = limitAccountKeys(presentations);
  const known = new Set<string>();
  const newest = newestSources(presentations);
  const nativeLimits = (limits: NonNullable<ServerProvider["usageLimits"]>) =>
    routedThroughOpenCodex(limits) ? localLimits(limits)?.limits : limits;
  for (const presentation of presentations.values()) {
    for (const provider of providersWithLimits(presentation.serverConfig?.providers ?? [])) {
      const limits = provider.usageLimits && nativeLimits(provider.usageLimits);
      if (limits === undefined || limitsNotice(limits) !== null) continue;
      const key = resolveKey({ ...provider.auth, driver: provider.driver, usageLimits: limits });
      if (key !== null) known.add(key);
    }
    for (const source of presentation.serverConfig?.usageLimitSources ?? []) {
      // Only each Home's newest snapshot counts, as in collectLimitAccounts.
      if (source.homeId !== undefined && newest.get(source.homeId) !== source) continue;
      for (const account of source.accounts) {
        const key = limitsNotice(account.usageLimits) === null ? resolveKey(account) : null;
        if (key !== null) known.add(key);
      }
    }
  }
  const fresh = (key: string | null) => {
    if (key === null) return true;
    if (known.has(key)) return false;
    known.add(key);
    return true;
  };
  const login = (
    environmentLabel: string,
    provider: ServerProvider,
    limits: NonNullable<ServerProvider["usageLimits"]>,
    key: string,
    note: string,
  ) => {
    if (!fresh(resolveKey({ ...provider.auth, driver: provider.driver, usageLimits: limits })))
      return;
    pending.push({
      origin: { kind: "login" },
      environments: [environmentLabel],
      row: noReadingRow(
        {
          key,
          driver: provider.driver,
          name: provider.displayName?.trim() || null,
          email: provider.auth.email,
          plan: provider.auth.label,
        },
        {},
        note,
        now,
      ),
    });
  };
  for (const [environmentId, presentation] of presentations) {
    const label = presentation.entry.target.label;
    for (const provider of providersWithLimits(presentation.serverConfig?.providers ?? [])) {
      const limits = provider.usageLimits;
      if (limits === undefined || limits.unavailable?.reason === "unsupported") continue;
      if (routedThroughOpenCodex(limits)) {
        if (limits.quotaPool === undefined) {
          const entry = unreadable.get(provider.driver) ?? { messages: new Set(), via: [] };
          entry.messages.add(limitsNotice(limits) ?? "The OpenCodex pool could not be read.");
          entry.via.push(
            `${provider.displayName?.trim() || provider.accountName?.trim() || (DRIVER_NAME[provider.driver] ?? "An instance")} on ${label}`,
          );
          unreadable.set(provider.driver, entry);
        }
        const own = localLimits(limits);
        const notice = own === undefined ? null : limitsNotice(own.limits);
        if (own !== undefined && notice !== null)
          login(
            label,
            provider,
            own.limits,
            `${environmentId}:${provider.instanceId}:login`,
            notice,
          );
        continue;
      }
      const notice = limitsNotice(limits);
      if (notice !== null)
        login(label, provider, limits, `${environmentId}:${provider.instanceId}`, notice);
    }
    for (const source of presentation.serverConfig?.usageLimitSources ?? []) {
      if (source.homeId !== undefined && newest.get(source.homeId) !== source) continue;
      for (const account of source.accounts) {
        const notice = limitsNotice(account.usageLimits);
        if (notice === null || !fresh(resolveKey(account))) continue;
        pending.push({
          origin:
            source.kind === "opencodex"
              ? { kind: "pool", homeId: source.homeId, label: source.label }
              : { kind: "proxy", label: source.label },
          environments: [],
          row: noReadingRow(
            {
              key: `${source.id}:${account.id}`,
              driver: account.driver,
              name: sourceAccountName(source.kind, account),
              email: account.email,
              plan: account.plan,
            },
            account,
            notice,
            now,
          ),
        });
      }
    }
  }
  return { pending, unreadable };
}

function sourceNotices(presentations: LimitPresentations): string[] {
  const notices = new Set<string>();
  for (const presentation of presentations.values()) {
    const prefix = presentations.size > 1 ? `${presentation.entry.target.label} · ` : "";
    for (const source of presentation.serverConfig?.usageLimitSources ?? []) {
      if (source.error) notices.add(`${prefix}${source.label}: ${source.error}`);
      else if (source.accounts.length === 0)
        notices.add(`${prefix}${source.label}: No accounts reported.`);
    }
  }
  return [...notices];
}

function groupPool(accounts: readonly LimitAccount[], now: number) {
  // A group's own accounts set its columns; a routed login is the whole of its group.
  const counted = accounts.map((account) =>
    account.aggregated === false && account.state !== "paused" && account.state !== "reauth"
      ? { ...account, aggregated: true }
      : account,
  );
  return collectLimitPools(counted, now)[0];
}

/** The whole Limits view; notices are only what no group or row already shows. */
export function limitBoard(presentations: LimitPresentations, now: number) {
  const accounts = collectLimitAccounts(presentations);
  const { pending, unreadable } = withoutReadings(presentations, now);
  const all = [...accounts.map((account) => readingRow(account, now)), ...pending];
  const lines = collectOpenCodexPools(presentations);
  const drivers = [
    ...new Set([
      ...all.map((entry) => entry.row.driver),
      ...lines.map((line) => line.driver),
      ...unreadable.keys(),
    ]),
  ];
  const sections = drivers.map((driver): LimitBoardSection => {
    const groups = new Map<
      string,
      { origin: LimitOrigin; environments: string[]; rows: LimitBoardRow[] }
    >();
    for (const entry of all.filter((candidate) => candidate.row.driver === driver)) {
      const key = groupKey(entry.origin, entry.row.account, entry.environments);
      const group = groups.get(key) ?? {
        origin: entry.origin,
        environments: entry.environments,
        rows: [],
      };
      group.rows.push(entry.row);
      groups.set(key, group);
    }
    for (const line of lines.filter((candidate) => candidate.driver === driver)) {
      const key = `pool:${line.homeId}`;
      if (!groups.has(key))
        groups.set(key, {
          origin: { kind: "pool", homeId: line.homeId, label: "" },
          environments: [],
          rows: [],
        });
    }
    const built = [...groups].map(([key, group]): LimitBoardGroup => {
      const pool = groupPool(
        group.rows.flatMap((row) => (row.account ? [row.account] : [])),
        now,
      );
      const { origin } = group;
      const line =
        origin.kind === "pool"
          ? lines.find(
              (candidate) => candidate.driver === driver && candidate.homeId === origin.homeId,
            )
          : undefined;
      const excluded = line?.accounts.excluded;
      const poolBlocks = line
        ? freshWindows(line.availability, line.checkedAt, now).filter((block) => block.exhausted)
        : [];
      return {
        key,
        kind: origin.kind,
        title:
          origin.kind === "pool"
            ? "OpenCodex pool"
            : origin.kind === "proxy"
              ? origin.label
              : group.environments.length > 0
                ? `Signed in on ${group.environments.join(", ")}`
                : "Signed in",
        detail:
          origin.kind === "pool"
            ? [
                homeLabel(origin.homeId, origin.label),
                line
                  ? `${line.accounts.available} of ${line.accounts.total} available` +
                    (excluded ? ` · ${excluded} paused or signed out` : "")
                  : "",
              ]
                .filter(Boolean)
                .join(" · ")
            : origin.kind === "proxy"
              ? "CLI Proxy"
              : undefined,
        unreadable: undefined,
        poolReadings: line
          ? freshWindows(line.windows, line.checkedAt, now)
              .map((window) => `${window.label} ${Math.round(100 - window.usedPercent)}% left`)
              .join(" · ") || undefined
          : undefined,
        blocks: poolBlocks.map((block) => availabilityText(block, now)),
        pool,
        windows: pool ? displayLimitWindows(pool) : [],
        rows: [...underPoolBlock(group.rows, poolBlocks)].sort(compareRows(now)),
      };
    });
    const missing = unreadable.get(driver);
    if (missing)
      built.push({
        key: `unreadable:${driver}`,
        kind: "pool",
        title: "OpenCodex pool",
        detail: `Routed: ${missing.via.join(", ")}`,
        unreadable: [...missing.messages].join(" "),
        poolReadings: undefined,
        blocks: [],
        pool: undefined,
        windows: [],
        rows: [],
      });
    const ordered = [...built].sort(
      (left, right) =>
        ORIGIN_RANK[left.kind] - ORIGIN_RANK[right.kind] || left.title.localeCompare(right.title),
    );
    const rows = ordered.flatMap((group) => group.rows);
    return {
      driver,
      verdict:
        rows.length === 0 && missing
          ? { tone: "unknown" as const, text: "Can't read the pool" }
          : limitVerdict(rows, now),
      groups: ordered,
    };
  });
  return { sections, notices: sourceNotices(presentations) };
}
