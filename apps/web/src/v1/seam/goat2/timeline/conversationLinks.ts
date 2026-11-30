// GOAT 2 seam (G25-5): deterministic click-resolution for Antigravity `conversation://<uuid>` links.
// Pure helpers kept outside apps/web/src/agents/* so P3-A owns agents/* independently while both
// V1ThreadTimeline (lines/running) and ThreadMode (agents.entries + rightPanel.openAgents) plug in cleanly.
import { isKnownTurnItem, type LogLine, type ThreadCard, type TurnItem } from "@goat2/contracts-rs";

export const CONVERSATION_UNLINKED_TOAST_TITLE = "Subagent conversation isn't linked on this thread yet.";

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

function normalizedIncludes(value: string | null | undefined, target: string): boolean {
  const cleaned = nonEmptyString(value);
  return cleaned !== null && cleaned.toLowerCase().includes(target);
}

function findCardById(
  cards: Readonly<Record<string, ThreadCard>>,
  targetLower: string,
): ThreadCard | null {
  if (Object.hasOwn(cards, targetLower)) {
    const direct = cards[targetLower];
    if (direct) return direct;
  }
  for (const card of Object.values(cards)) {
    if (card && typeof card.id === "string" && card.id.toLowerCase() === targetLower) return card;
  }
  return null;
}

/**
 * Strips the `native:<parentThreadId>:` prefix from P3-A canonical keys (`native:<parentThreadId>:<driver>:<subagentId>`)
 * before substring matching so a parent thread's UUID never false-matches its native child entries.
 */
function matchableKeyForSubstring(entry: ConversationSubagentCandidate): string | null {
  const key = nonEmptyString(entry.key);
  if (!key) return null;
  if (key.startsWith("native:")) {
    const rest = key.slice("native:".length);
    const parentId = nonEmptyString(entry.parentThreadId);
    if (parentId && rest.toLowerCase().startsWith(`${parentId.toLowerCase()}:`)) {
      return nonEmptyString(rest.slice(parentId.length + 1));
    }
    const firstColon = rest.indexOf(":");
    if (firstColon !== -1) {
      return nonEmptyString(rest.slice(firstColon + 1));
    }
  }
  return key;
}

/**
 * Matches a normalized lowercase conversation UUID against the thread's subagent candidates.
 * Priority:
 * 1. Exact match on `childThreadId` -> `childSessionId` -> `subagentId` -> `key`.
 * 2. Case-insensitive substring match on identifier fields (`childThreadId`, `childSessionId`, `subagentId`, `key` minus `native:<parentThreadId>:` prefix).
 * 3. Case-insensitive substring match on descriptive fields (`progress`, `title`, `summary`, `task`).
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
  for (const entry of subagents) {
    if (normalizedEquals(entry.key, target)) return entry;
  }

  for (const entry of subagents) {
    if (
      normalizedIncludes(entry.childThreadId, target) ||
      normalizedIncludes(readChildSessionId(entry), target) ||
      normalizedIncludes(entry.subagentId, target) ||
      normalizedIncludes(matchableKeyForSubstring(entry), target)
    ) {
      return entry;
    }
  }

  for (const entry of subagents) {
    if (
      normalizedIncludes(entry.progress, target) ||
      normalizedIncludes(entry.title, target) ||
      normalizedIncludes(entry.summary, target) ||
      normalizedIncludes(entry.task, target)
    ) {
      return entry;
    }
  }

  return null;
}

/**
 * Resolves a clicked `conversation://<uuid>` link deterministically:
 * 1. Real thread card matching `uuid` -> open that thread directly.
 * 2. Matching subagent on the current thread -> open its child thread (when carded or app-owned & openable) or select it in the Agents panel.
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

  const directCard = findCardById(input.cards, target);
  if (directCard) {
    return { kind: "thread", threadId: directCard.id, title: directCard.title.trim() || null };
  }

  const matched = matchConversationSubagent(target, input.subagents);
  if (matched) {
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

function toCandidateFromTurnItems(items: ReadonlyArray<SubagentTurnItem>): ConversationSubagentCandidate {
  const latest = items[items.length - 1]!;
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
    merged.push(toCandidateFromTurnItems(group));
  }

  return merged;
}
