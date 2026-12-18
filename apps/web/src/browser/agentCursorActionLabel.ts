// Live mirroring action-verb localization & per-run active model resolution for <AgentCursor />.
// Zero useEffect hooks: subscribes reactively to HostClient via useSyncExternalStore.
import type { AgentCursorAction } from "@goat2/contracts-rs";
import { useSyncExternalStore } from "react";
import type { HostClient } from "../host/client.ts";
import { findThreadCard } from "../host/threadIdentity.ts";
import type { LogLine } from "../host/wire.ts";
import type { WebTranslationKey } from "../i18n/index.ts";

const noopSubscribe = () => () => undefined;
const MAX_MODEL_LABEL_CHARS = 24;
const confirmedRunModelCache = new WeakMap<HostClient, Map<string, string>>();

const ACTION_KEYS: Readonly<Record<string, WebTranslationKey>> = {
  looking: "browser.cursorAction.looking",
  clicking: "browser.cursorAction.clicking",
  typing: "browser.cursorAction.typing",
  scrolling: "browser.cursorAction.scrolling",
  swiping: "browser.cursorAction.swiping",
  navigating: "browser.cursorAction.navigating",
};

/** Maps a host `AgentCursorAction` to its web translation key (forward-tolerant: unknown verbs return null). */
export function agentCursorActionKey(action: AgentCursorAction | string | null | undefined): WebTranslationKey | null {
  if (typeof action !== "string") return null;
  return ACTION_KEYS[action] ?? null;
}

/** Strips provider namespace prefixes (`anthropic/claude-opus-5-5` -> `claude-opus-5-5`) and bounds length. */
export function formatCursorModelLabel(rawModel: string | null | undefined): string | null {
  if (typeof rawModel !== "string") return null;
  const trimmed = rawModel.trim();
  if (trimmed.length === 0) return null;
  const slash = trimmed.lastIndexOf("/");
  const base = slash >= 0 && slash + 1 < trimmed.length ? trimmed.slice(slash + 1).trim() : trimmed;
  if (base.length === 0) return null;
  const chars = [...base];
  if (chars.length <= MAX_MODEL_LABEL_CHARS) return base;
  return `${chars.slice(0, MAX_MODEL_LABEL_CHARS - 1).join("")}…`;
}

/**
 * Resolves the active model for `(threadId, runId)` from live host state:
 *   1. `run.accepted` matching `runId`: confirmed `actualExecution.model.value`, else `actualExecution.requested.model`.
 *   2. `run.started` matching `runId` -> linked `input.accepted` `modelOverride.selection.model`.
 *   3. Fallback: `findThreadCard(cards, threadId)?.engine.modelSelection.model`.
 */
export function resolveActiveCursorModel(
  client: HostClient | null,
  threadId: string,
  runId: string | null | undefined,
): string | null {
  if (!client || !threadId || typeof client.getSnapshot !== "function") return null;
  const state = client.getSnapshot().state;
  const lines: ReadonlyArray<LogLine> = state.threads?.[threadId]?.lines ?? [];

  if (runId) {
    let clientCache = confirmedRunModelCache.get(client);
    const cacheKey = `${threadId}\0${runId}`;
    const cached = clientCache?.get(cacheKey);
    if (cached !== undefined) return cached;

    // 1. Authoritative `run.accepted` actualExecution for this exact runId.
    for (let i = lines.length - 1; i >= 0; i -= 1) {
      const line = lines[i];
      if (!line || line.type !== "run.accepted" || line.runId !== runId) continue;
      const exec = line.actualExecution;
      if (exec) {
        const confirmedModel =
          exec.model && exec.model.status === "confirmed" && typeof exec.model.value === "string"
            ? exec.model.value
            : null;
        const chosen = confirmedModel ?? exec.requested?.model ?? null;
        const formatted = formatCursorModelLabel(chosen);
        if (formatted) {
          if (confirmedModel) {
            if (!clientCache) {
              clientCache = new Map();
              confirmedRunModelCache.set(client, clientCache);
            }
            if (clientCache.size > 512) clientCache.clear();
            clientCache.set(cacheKey, formatted);
          }
          return formatted;
        }
      }
    }

    // 2. Pre-`run.accepted` fallback: join `run.started.inputIds` to `input.accepted.modelOverride`.
    let runInputIds: ReadonlySet<string> | null = null;
    for (let i = lines.length - 1; i >= 0; i -= 1) {
      const line = lines[i];
      if (line && line.type === "run.started" && line.runId === runId && Array.isArray(line.inputIds)) {
        runInputIds = new Set(line.inputIds);
        break;
      }
    }
    if (runInputIds && runInputIds.size > 0) {
      for (let i = lines.length - 1; i >= 0; i -= 1) {
        const line = lines[i];
        if (line && line.type === "input.accepted" && runInputIds.has(line.inputId)) {
          const formatted = formatCursorModelLabel(line.modelOverride?.selection?.model);
          if (formatted) return formatted;
        }
      }
    }
  }

  // 3. Thread card's configured modelSelection.
  const card = findThreadCard(state.cards ?? {}, threadId);
  return formatCursorModelLabel(card?.engine?.modelSelection?.model);
}

/** Reactively subscribes to the active model label for `(threadId, runId)` (0 useEffect hooks). */
export function useAgentCursorModelLabel(
  client: HostClient | null,
  threadId: string,
  runId: string | null | undefined,
): string | null {
  return useSyncExternalStore(
    client && typeof client.subscribe === "function" ? client.subscribe : noopSubscribe,
    () => resolveActiveCursorModel(client, threadId, runId),
    () => null,
  );
}
