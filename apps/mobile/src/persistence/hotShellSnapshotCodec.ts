import { utf8ByteLength as sharedUtf8ByteLength } from "@goat2/client";

export const HOT_SHELL_SCHEMA_VERSION = 1 as const;
export const HOT_SHELL_MAX_BYTES = 256 * 1024;
export const HOT_SHELL_MAX_MACHINES = 30;
export const HOT_SHELL_MAX_CARDS = 50;
export const HOT_SHELL_SNAPSHOT_KEY = "hot-shell:v1";

export type CompactMachineStatus = "online" | "idle" | "sleeping" | "offline" | "error";
export type CompactRouteKind = "direct" | "relayed" | "via-home" | "none";

export interface CompactMachineSummary {
  readonly id: string;
  readonly name: string;
  readonly status: CompactMachineStatus;
  readonly route: CompactRouteKind;
  readonly waiting: number;
  readonly running: number;
  readonly unread: number;
  readonly lastActivityMs: number;
  readonly summarySeq: number;
}

export interface HotShellCardSummary {
  readonly environmentId: string;
  readonly threadId: string;
  readonly projectId: string;
  readonly title: string;
  readonly status: "pinned" | "active" | "waiting" | "idle";
  readonly updatedAtMs: number;
  readonly preview?: string;
}

export interface HotShellBotSummary {
  readonly environmentId: string;
  readonly botId: string;
  readonly name: string;
  readonly pinned: boolean;
  readonly unreadCount: number;
}

export interface HotShellInboxCounts {
  readonly needsYou: number;
  readonly unread: number;
  readonly pendingApprovals: number;
}

export interface HotShellSnapshot {
  readonly schemaVersion: typeof HOT_SHELL_SCHEMA_VERSION;
  readonly savedAt: number;
  readonly lastRoute: string | null;
  readonly activeMachineId: string | null;
  readonly machines: ReadonlyArray<CompactMachineSummary>;
  readonly cards: ReadonlyArray<HotShellCardSummary>;
  readonly pinnedBots: ReadonlyArray<HotShellBotSummary>;
  readonly inboxCounts: HotShellInboxCounts;
  readonly cursors: Readonly<Record<string, string>>;
  readonly composerDrafts: Readonly<Record<string, string>>;
  readonly outboxCount: number;
}

export interface HotShellWriteResult {
  readonly bytes: number;
  readonly snapshot: HotShellSnapshot;
}

const CARD_PRIORITY: Readonly<Record<HotShellCardSummary["status"], number>> = {
  pinned: 0,
  waiting: 1,
  active: 2,
  idle: 3,
};

/** The whole UTF-8 length (one argument: a second one never caps it). */
export function utf8ByteLength(value: string): number {
  return sharedUtf8ByteLength(value);
}

export function isHotShellRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function normalizeMachine(machine: CompactMachineSummary): CompactMachineSummary {
  return {
    id: machine.id,
    name: machine.name.slice(0, 32),
    status: machine.status,
    route: machine.route,
    waiting: Math.max(0, Math.floor(machine.waiting)),
    running: Math.max(0, Math.floor(machine.running)),
    unread: Math.max(0, Math.floor(machine.unread)),
    lastActivityMs: Math.floor(machine.lastActivityMs),
    summarySeq: Math.max(0, Math.floor(machine.summarySeq)),
  };
}

function normalizeCards(cards: ReadonlyArray<HotShellCardSummary>): Array<HotShellCardSummary> {
  return [...cards]
    .sort((left, right) => {
      const priorityDiff = CARD_PRIORITY[left.status] - CARD_PRIORITY[right.status];
      if (priorityDiff !== 0) return priorityDiff;
      return right.updatedAtMs - left.updatedAtMs;
    })
    .slice(0, HOT_SHELL_MAX_CARDS)
    .map((card) => ({
      environmentId: card.environmentId,
      threadId: card.threadId,
      projectId: card.projectId,
      title: card.title.slice(0, 120),
      status: card.status,
      updatedAtMs: Math.floor(card.updatedAtMs),
      ...(card.preview !== undefined ? { preview: card.preview.slice(0, 200) } : {}),
    }));
}

function trimRecordEntries(
  record: Readonly<Record<string, string>>,
  maxEntryLength: number,
  maxCount: number,
): Record<string, string> {
  const result: Record<string, string> = {};
  let count = 0;
  for (const [key, value] of Object.entries(record)) {
    if (count >= maxCount) break;
    result[key] = value.slice(0, maxEntryLength);
    count += 1;
  }
  return result;
}

export function compactHotShellSnapshot(
  input: HotShellSnapshot,
  maxBytes = HOT_SHELL_MAX_BYTES,
): { readonly snapshot: HotShellSnapshot; readonly encoded: string; readonly bytes: number } {
  const budget = Math.max(256, maxBytes);
  let candidate: HotShellSnapshot = {
    schemaVersion: HOT_SHELL_SCHEMA_VERSION,
    savedAt: Math.floor(input.savedAt),
    lastRoute: input.lastRoute,
    activeMachineId: input.activeMachineId,
    machines: input.machines.slice(0, HOT_SHELL_MAX_MACHINES).map(normalizeMachine),
    cards: normalizeCards(input.cards),
    pinnedBots: input.pinnedBots.slice(0, HOT_SHELL_MAX_MACHINES),
    inboxCounts: {
      needsYou: Math.max(0, Math.floor(input.inboxCounts.needsYou)),
      unread: Math.max(0, Math.floor(input.inboxCounts.unread)),
      pendingApprovals: Math.max(0, Math.floor(input.inboxCounts.pendingApprovals)),
    },
    cursors: { ...input.cursors },
    composerDrafts: { ...input.composerDrafts },
    outboxCount: Math.max(0, Math.floor(input.outboxCount)),
  };

  let encoded = JSON.stringify(candidate);
  let bytes = utf8ByteLength(encoded);
  if (bytes <= budget) {
    return { snapshot: candidate, encoded, bytes };
  }

  // Pass 1: drop optional card previews first.
  candidate = {
    ...candidate,
    cards: candidate.cards.map(({ preview: _preview, ...rest }) => rest),
  };
  encoded = JSON.stringify(candidate);
  bytes = utf8ByteLength(encoded);
  if (bytes <= budget) {
    return { snapshot: candidate, encoded, bytes };
  }

  // Pass 2: trim composer drafts to stay compact.
  for (const [maxLen, maxEntries] of [
    [512, 20],
    [128, 10],
    [0, 0],
  ] as const) {
    candidate = {
      ...candidate,
      composerDrafts:
        maxEntries === 0 ? {} : trimRecordEntries(candidate.composerDrafts, maxLen, maxEntries),
    };
    encoded = JSON.stringify(candidate);
    bytes = utf8ByteLength(encoded);
    if (bytes <= budget) {
      return { snapshot: candidate, encoded, bytes };
    }
  }

  // Pass 3: drop lower-priority cards until within budget.
  let cards = [...candidate.cards];
  while (cards.length > 0 && bytes > budget) {
    cards = cards.slice(0, Math.floor(cards.length / 2));
    candidate = { ...candidate, cards };
    encoded = JSON.stringify(candidate);
    bytes = utf8ByteLength(encoded);
  }
  if (bytes <= budget) {
    return { snapshot: candidate, encoded, bytes };
  }

  // Pass 4: trim cursors and pinned bots if an unusually tight budget was requested.
  candidate = { ...candidate, cursors: {}, pinnedBots: [] };
  encoded = JSON.stringify(candidate);
  bytes = utf8ByteLength(encoded);
  if (bytes <= budget) {
    return { snapshot: candidate, encoded, bytes };
  }

  // Pass 5: trim machines until within budget.
  let machines = [...candidate.machines];
  while (machines.length > 0 && bytes > budget) {
    machines = machines.slice(0, Math.floor(machines.length / 2));
    candidate = { ...candidate, machines };
    encoded = JSON.stringify(candidate);
    bytes = utf8ByteLength(encoded);
  }

  return { snapshot: candidate, encoded, bytes };
}

export function decodeHotShellSnapshot(raw: string): HotShellSnapshot | null {
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return null;
  }
  if (!isHotShellRecord(parsed)) return null;
  if (parsed.schemaVersion !== HOT_SHELL_SCHEMA_VERSION) return null;
  if (
    typeof parsed.savedAt !== "number" ||
    (parsed.lastRoute !== null && typeof parsed.lastRoute !== "string") ||
    (parsed.activeMachineId !== null && typeof parsed.activeMachineId !== "string") ||
    !Array.isArray(parsed.machines) ||
    !Array.isArray(parsed.cards) ||
    !Array.isArray(parsed.pinnedBots) ||
    !isHotShellRecord(parsed.inboxCounts) ||
    !isHotShellRecord(parsed.cursors) ||
    !isHotShellRecord(parsed.composerDrafts) ||
    typeof parsed.outboxCount !== "number"
  ) {
    return null;
  }
  return parsed as unknown as HotShellSnapshot;
}
