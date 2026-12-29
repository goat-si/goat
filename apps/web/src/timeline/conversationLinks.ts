// GOAT 2 seam (G25-5): deterministic click-resolution for Antigravity `conversation://<uuid>` links.
// Pure helpers kept outside apps/web/src/agents/* so P3-A owns agents/* independently while both
// V1ThreadTimeline (lines/running) and ThreadMode (agents.entries + rightPanel.openAgents) plug in cleanly.
import { isKnownTurnItem, type LogLine, type ThreadCard, type TurnItem } from "@goat2/contracts-rs";

export interface ConversationSubagentCandidate {
  readonly key: string;
  readonly origin?: string | null | undefined;
  readonly parentThreadId?: string | null | undefined;
  readonly driver?: string | null | undefined;
  readonly itemId?: string | null | undefined;
  readonly childThreadId?: string | null | undefined;
  /** Phase 2: provider-native child session / conversation UUID (e.g. Antigravity child_session_id). */
  readonly childSessionId?: string | null | undefined;
  readonly subagentId?: string | null | undefined;
  readonly title?: string | null | undefined;
  readonly task?: string | null | undefined;
  readonly summary?: string | null | undefined;
  readonly progress?: string | null | undefined;
  readonly canOpen?: boolean | undefined;
  readonly canOpenDetail?: boolean | undefined;
}

export type ConversationLinkResolution =
  | { readonly kind: "thread"; readonly threadId: string; readonly title: string | null }
  | { readonly kind: "subagent"; readonly agentKey: string; readonly title: string | null }
  | { readonly kind: "agents_panel" }
  | { readonly kind: "unlinked" };

function nonEmptyString(value: unknown): string | null {
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : null;
}

function readChildSessionId(record: unknown): string | null {
  if (!record || typeof record !== "object") return null;
  const obj = record as Record<string, unknown>;
  return nonEmptyString(obj.childSessionId) ?? nonEmptyString(obj.child_session_id);
}

function normalizedEquals(value: string | null | undefined, target: string): boolean {
  const cleaned = nonEmptyString(value);
  return cleaned !== null && cleaned.toLowerCase() === target;
}

// Lazily built once per cards map reference so many conversation:// links share a single O(1) index
// instead of allocating Object.values(cards) and scanning 4,200+ cards per link on every update.
const cardsByLowerIdCache = new WeakMap<Readonly<Record<string, ThreadCard>>, ReadonlyMap<string, ThreadCard>>();

function cardsByLowerId(cards: Readonly<Record<string, ThreadCard>>): ReadonlyMap<string, ThreadCard> {
  const cached = cardsByLowerIdCache.get(cards);
  if (cached !== undefined) return cached;
  const index = new Map<string, ThreadCard>();
  for (const key in cards) {
    const card = cards[key];
    if (!card || typeof card.id !== "string") continue;
    const lower = card.id.toLowerCase();
    if (!index.has(lower)) index.set(lower, card);
  }
  cardsByLowerIdCache.set(cards, index);
  return index;
}

function findCardById(
  cards: Readonly<Record<string, ThreadCard>>,
  targetLower: string,
): ThreadCard | null {
  if (Object.hasOwn(cards, targetLower)) {
    const direct = cards[targetLower];
    if (direct) return direct;
  }
  return cardsByLowerId(cards).get(targetLower) ?? null;
}

/**
 * Matches a normalized lowercase conversation UUID against the thread's subagent candidates.
 * Matches ONLY on an exact (case-insensitive) match of:
 * 1. `childThreadId`
 * 2. `childSessionId` (or snake_case `child_session_id`)
 * 3. `subagentId`
 *
 * Never performs substring matching on `task`/`title`/`progress`/`summary` or partial IDs so a
 * prompt or progress string quoting another agent's UUID cannot open the wrong agent; unmatched
 * links fall through to the Agents panel or the unlinked toast.
 */
export function matchConversationSubagent(
  conversationId: string,
  subagents: ReadonlyArray<ConversationSubagentCandidate>,
): ConversationSubagentCandidate | null {
  const target = conversationId.trim().toLowerCase();
  if (!target || subagents.length === 0) return null;

  for (const entry of subagents) {
    if (normalizedEquals(entry.childThreadId, target)) return entry;
  }
  for (const entry of subagents) {
    if (normalizedEquals(readChildSessionId(entry), target)) return entry;
  }
  for (const entry of subagents) {
    if (normalizedEquals(entry.subagentId, target)) return entry;
  }

  return null;
}

/**
 * Resolves a clicked `conversation://<uuid>` link deterministically:
 * 1. Matching subagent on the current thread -> select it in the Agents panel when available.
 * 2. Otherwise, a real thread card matching `uuid` opens directly.
 * 3. Fallback when the thread has subagents and a right panel -> open the Right Panel `"agents"` tab.
 * 4. Otherwise -> `"unlinked"` (caller shows a calm info toast).
 */
export function resolveConversationLink(input: {
  readonly conversationId: string;
  readonly cards: Readonly<Record<string, ThreadCard>>;
  readonly subagents: ReadonlyArray<ConversationSubagentCandidate>;
  readonly canOpenAgentsPanel: boolean;
}): ConversationLinkResolution {
  const target = input.conversationId.trim().toLowerCase();
  if (!target) return { kind: "unlinked" };

  const matched = matchConversationSubagent(target, input.subagents);
  if (matched) {
    if (input.canOpenAgentsPanel) {
      return { kind: "subagent", agentKey: matched.key, title: nonEmptyString(matched.title) };
    }
    const childThreadId = nonEmptyString(matched.childThreadId);
    if (childThreadId) {
      const childCard = findCardById(input.cards, childThreadId.toLowerCase());
      if (childCard) {
        return {
          kind: "thread",
          threadId: childCard.id,
          title: childCard.title.trim() || nonEmptyString(matched.title),
        };
      }
      if (matched.origin === "app_owned" && matched.canOpen !== false) {
        return {
          kind: "thread",
          threadId: childThreadId,
          title: nonEmptyString(matched.title),
        };
      }
    }
    if (input.canOpenAgentsPanel) {
      return {
        kind: "subagent",
        agentKey: matched.key,
        title: nonEmptyString(matched.title),
      };
    }
    return { kind: "unlinked" };
  }

  const directCard = findCardById(input.cards, target);
  if (directCard) {
    return { kind: "thread", threadId: directCard.id, title: directCard.title.trim() || null };
  }

  if (input.canOpenAgentsPanel && input.subagents.length > 0) {
    return { kind: "agents_panel" };
  }

  return { kind: "unlinked" };
}

type SubagentTurnItem = Extract<TurnItem, { readonly type: "subagent" }>;

function collectRawSubagentItems(
  lines: ReadonlyArray<LogLine>,
  running?: Readonly<Record<string, TurnItem>>,
): ReadonlyArray<SubagentTurnItem> {
  const byId = new Map<string, SubagentTurnItem>();
  for (const line of lines) {
    if (line.type !== "item.completed" || !isKnownTurnItem(line.item) || line.item.type !== "subagent") continue;
    byId.set(line.item.id, line.item);
  }
  if (running) {
    for (const item of Object.values(running)) {
      if (isKnownTurnItem(item) && item.type === "subagent") {
        byId.set(item.id, item);
      }
    }
  }
  return [...byId.values()];
}

/**
 * Emits P3-A's canonical agent key (`apps/web/src/agents/project.ts:56, 120`):
 * - `app_owned` with `childThreadId` -> `thread:<childThreadId>`
 * - `provider_native` with `threadId`, `driver`, `subagentId` -> `native:<threadId>:<driver>:<subagentId>`
 */
function canonicalAgentKey(item: SubagentTurnItem): string {
  const childThreadId = nonEmptyString(item.childThreadId);
  if (item.origin === "app_owned" && childThreadId) {
    return `thread:${childThreadId}`;
  }
  const threadId = nonEmptyString(item.threadId);
  const driver = nonEmptyString(item.driver);
  const subagentId = nonEmptyString(item.subagentId);
  if (item.origin === "provider_native" && threadId && driver && subagentId) {
    return `native:${threadId}:${driver}:${subagentId}`;
  }
  return subagentId ?? item.id;
}

function mergeProgressTexts(values: ReadonlyArray<string | null | undefined>): string | null {
  const seen = new Set<string>();
  const parts: string[] = [];
  for (const value of values) {
    const cleaned = nonEmptyString(value);
    if (!cleaned || seen.has(cleaned)) continue;
    seen.add(cleaned);
    parts.push(cleaned);
  }
  return parts.length > 0 ? parts.join("\n") : null;
}

function latestNonEmpty(values: ReadonlyArray<string | null | undefined>): string | null {
  for (let i = values.length - 1; i >= 0; i--) {
    const cleaned = nonEmptyString(values[i]);
    if (cleaned) return cleaned;
  }
  return null;
}

function toCandidateFromTurnItems(items: ReadonlyArray<SubagentTurnItem>): ConversationSubagentCandidate | null {
  const latest = items.at(-1);
  if (latest === undefined) return null;
  const childSessionId = latestNonEmpty(items.map((item) => readChildSessionId(item)));
  const childThreadId = latestNonEmpty(items.map((item) => item.childThreadId));
  const title = latestNonEmpty(items.map((item) => item.title));
  const task = latestNonEmpty(items.map((item) => item.prompt));
  const summary = latestNonEmpty(items.map((item) => item.result));
  const progress = mergeProgressTexts(items.map((item) => item.progress));
  return {
    key: canonicalAgentKey(latest),
    origin: latest.origin,
    parentThreadId: latest.threadId,
    driver: latest.driver,
    itemId: latest.id,
    childThreadId,
    ...(childSessionId ? { childSessionId } : {}),
    subagentId: latest.subagentId,
    title,
    task,
    summary,
    progress,
    canOpen: latest.origin === "app_owned" && Boolean(childThreadId),
    canOpenDetail: true,
  };
}

function pushGrouped(map: Map<string, SubagentTurnItem[]>, key: string, item: SubagentTurnItem): void {
  const existing = map.get(key);
  if (existing) existing.push(item);
  else map.set(key, [item]);
}

function nativeGroupKey(driver: string, subagentId: string): string {
  return `${driver.trim().toLowerCase()}\u0000${subagentId.trim().toLowerCase()}`;
}

/**
 * Merges thread-level subagent projections (e.g. ThreadMode's `agents.entries`) with raw `subagent` turn items
 * from the timeline's `lines` and `running` maps so `progress` and Phase 2 `childSessionId` fields are always
 * available for resolution without modifying `apps/web/src/agents/*`.
 * All raw items belonging to a subagent (by `itemId`, `driver+subagentId`, `subagentId`, or `childThreadId`)
 * are merged onto the canonical P3-A entry so no duplicate raw-id candidates leak out.
 */
export function extractConversationSubagents(
  lines: ReadonlyArray<LogLine>,
  running?: Readonly<Record<string, TurnItem>>,
  providedSubagents?: ReadonlyArray<ConversationSubagentCandidate>,
): ReadonlyArray<ConversationSubagentCandidate> {
  const rawItems = collectRawSubagentItems(lines, running);
  const rawByItemId = new Map<string, SubagentTurnItem>();
  const rawByNativeKey = new Map<string, SubagentTurnItem[]>();
  const rawBySubagentId = new Map<string, SubagentTurnItem[]>();
  const rawByChildThreadId = new Map<string, SubagentTurnItem[]>();

  for (const item of rawItems) {
    rawByItemId.set(item.id, item);
    const sid = nonEmptyString(item.subagentId);
    const drv = nonEmptyString(item.driver);
    if (sid) {
      pushGrouped(rawBySubagentId, sid.toLowerCase(), item);
      if (drv) pushGrouped(rawByNativeKey, nativeGroupKey(drv, sid), item);
    }
    const ctid = nonEmptyString(item.childThreadId);
    if (ctid) {
      pushGrouped(rawByChildThreadId, ctid.toLowerCase(), item);
    }
  }

  const consumedItemIds = new Set<string>();
  const merged: ConversationSubagentCandidate[] = [];

  if (providedSubagents && providedSubagents.length > 0) {
    for (const entry of providedSubagents) {
      const matchedItems: SubagentTurnItem[] = [];
      const seenItemIds = new Set<string>();
      const addItem = (item: SubagentTurnItem | undefined) => {
        if (!item || seenItemIds.has(item.id)) return;
        seenItemIds.add(item.id);
        matchedItems.push(item);
        consumedItemIds.add(item.id);
      };

      if (entry.itemId) addItem(rawByItemId.get(entry.itemId));

      const sid = nonEmptyString(entry.subagentId);
      const drv = nonEmptyString(entry.driver);
      if (sid) {
        const byNative = drv ? rawByNativeKey.get(nativeGroupKey(drv, sid)) : undefined;
        const group = byNative && byNative.length > 0 ? byNative : rawBySubagentId.get(sid.toLowerCase());
        if (group) {
          for (const item of group) addItem(item);
        }
      }

      const ctid = nonEmptyString(entry.childThreadId);
      if (ctid) {
        const group = rawByChildThreadId.get(ctid.toLowerCase());
        if (group) {
          for (const item of group) addItem(item);
        }
      }

      const childSessionId =
        readChildSessionId(entry) ?? latestNonEmpty(matchedItems.map((item) => readChildSessionId(item)));
      const progress = mergeProgressTexts([entry.progress, ...matchedItems.map((item) => item.progress)]);
      const title = nonEmptyString(entry.title) ?? latestNonEmpty(matchedItems.map((item) => item.title));
      const summary = nonEmptyString(entry.summary) ?? latestNonEmpty(matchedItems.map((item) => item.result));
      const task = nonEmptyString(entry.task) ?? latestNonEmpty(matchedItems.map((item) => item.prompt));

      merged.push({
        ...entry,
        ...(childSessionId ? { childSessionId } : {}),
        ...(progress !== null ? { progress } : {}),
        ...(title !== null ? { title } : {}),
        ...(summary !== null ? { summary } : {}),
        ...(task !== null ? { task } : {}),
      });
    }
  }

  // Group remaining unconsumed raw items by canonical P3-A agent key so multi-item runs collapse into one entry.
  const remainingGroups = new Map<string, SubagentTurnItem[]>();
  for (const item of rawItems) {
    if (consumedItemIds.has(item.id)) continue;
    pushGrouped(remainingGroups, canonicalAgentKey(item), item);
  }
  for (const group of remainingGroups.values()) {
    const candidate = toCandidateFromTurnItems(group);
    if (candidate !== null) merged.push(candidate);
  }

  return merged;
}
